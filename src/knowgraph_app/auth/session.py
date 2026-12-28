"""Thread-safe server-side session manager with HMAC-signed cookies, CSRF tokens, and PKCE state binding."""

from __future__ import annotations

import hashlib
import hmac
import logging
import secrets
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import Literal

from knowgraph_app.auth.oauth import GDriveOAuthClient, OAuthError, generate_pkce_pair

logger = logging.getLogger("knowgraph_app.session")

SESSION_COOKIE = "knowgraph_sid"
OAUTH_TX_COOKIE = "knowgraph_oauth_tx"
_OAUTH_STATE_TTL_S = 600  # 10 minutes
_MAX_SESSIONS = 512
_MAX_PENDING_STATES = 512


@dataclass(slots=True)
class PendingOAuthState:
    """Single-use OAuth2 PKCE + CSRF state bound to the initiating browser cookie."""

    state: str
    code_verifier: str
    browser_nonce: str
    created_at: float


@dataclass(slots=True)
class UserSession:
    """Server-side authenticated Google Drive user session (tokens never leave server memory)."""

    session_id: str
    csrf_token: str
    user_sub: str
    email: str
    name: str
    picture: str | None
    access_token: str
    refresh_token: str | None
    expires_at: float
    selected_folder_id: str | None = None
    selected_folder_name: str | None = None
    active_mode: Literal["local", "gdrive"] = "local"
    created_at: float = field(default_factory=time.time)
    last_seen_at: float = field(default_factory=time.time)
    _lock: threading.Lock = field(default_factory=threading.Lock, repr=False)


class SessionManager:
    """In-memory multi-user session store with HMAC-SHA256 signed opaque cookie IDs."""

    def __init__(
        self,
        *,
        secret: str | None = None,
        ttl_seconds: int = 8 * 3600,
        oauth_client: GDriveOAuthClient | None = None,
        on_user_expired: Callable[[str], None] | None = None,
    ) -> None:
        self._secret_bytes = (
            hashlib.sha256(secret.encode("utf-8")).digest()
            if secret
            else secrets.token_bytes(32)
        )
        self.ttl_seconds = max(300, ttl_seconds)
        self.oauth_client = oauth_client
        self._on_user_expired = on_user_expired
        self._lock = threading.RLock()
        self._sessions: dict[str, UserSession] = {}
        self._pending: dict[str, PendingOAuthState] = {}

    def set_on_user_expired(self, callback: Callable[[str], None] | None) -> None:
        with self._lock:
            self._on_user_expired = callback

    def _notify_expired_users(self, user_subs: list[str]) -> None:
        if not user_subs:
            return
        with self._lock:
            cb = self._on_user_expired
        if cb is None:
            return
        for sub in user_subs:
            try:
                cb(sub)
            except Exception:
                logger.exception("Failed purging caches for expired user")

    def _sign(self, value: str) -> str:
        mac = hmac.new(self._secret_bytes, value.encode("ascii"), hashlib.sha256).hexdigest()
        return f"{value}.{mac}"

    def _unsign(self, signed: str | None) -> str | None:
        if not signed or "." not in signed:
            return None
        val, _, mac = signed.rpartition(".")
        if not val or not mac:
            return None
        expected = hmac.new(self._secret_bytes, val.encode("ascii"), hashlib.sha256).hexdigest()
        if not hmac.compare_digest(mac, expected):
            return None
        return val

    def unsign(self, signed: str | None) -> str | None:
        """Verify HMAC-SHA256 cookie signature and return the unsigned payload, or None."""
        return self._unsign(signed)

    def prune_expired(self) -> list[str]:
        """Prune expired sessions and OAuth states, notifying tenant cache callbacks."""
        with self._lock:
            orphaned = self._prune_locked(time.time())
        self._notify_expired(orphaned)
        return orphaned

    def _prune_locked(self, now: float) -> list[str]:
        expired_states = [
            st for st, obj in self._pending.items() if now - obj.created_at > _OAUTH_STATE_TTL_S
        ]
        for st in expired_states:
            self._pending.pop(st, None)

        expired_sids = [
            sid for sid, sess in self._sessions.items() if now - sess.last_seen_at > self.ttl_seconds
        ]
        expired_subs: set[str] = set()
        for sid in expired_sids:
            removed = self._sessions.pop(sid, None)
            if removed is not None:
                expired_subs.add(removed.user_sub)
        if not expired_subs:
            return []
        remaining_subs = {s.user_sub for s in self._sessions.values()}
        return sorted(expired_subs - remaining_subs)

    def create_oauth_transaction(self) -> tuple[str, str, str]:
        """Create a single-use PKCE + state transaction bound to a signed browser nonce cookie.

        Returns (state, code_challenge, signed_tx_cookie_value).
        """
        now = time.time()
        state = secrets.token_urlsafe(32)
        browser_nonce = secrets.token_urlsafe(32)
        code_verifier, code_challenge = generate_pkce_pair()
        with self._lock:
            orphaned = self._prune_locked(now)
            if len(self._pending) >= _MAX_PENDING_STATES:
                oldest = min(self._pending.values(), key=lambda p: p.created_at)
                self._pending.pop(oldest.state, None)
            self._pending[state] = PendingOAuthState(
                state=state,
                code_verifier=code_verifier,
                browser_nonce=browser_nonce,
                created_at=now,
            )
        self._notify_expired_users(orphaned)
        return state, code_challenge, self._sign(browser_nonce)

    def consume_oauth_transaction(self, state: str, signed_tx_cookie: str | None) -> PendingOAuthState:
        """Atomically validate and consume an OAuth state + browser nonce binding (prevents login CSRF)."""
        now = time.time()
        cookie_nonce = self._unsign(signed_tx_cookie)
        if not state or not cookie_nonce:
            raise OAuthError("Missing or invalid OAuth state/transaction cookie")
        with self._lock:
            orphaned = self._prune_locked(now)
            tx = self._pending.pop(state, None)
        self._notify_expired_users(orphaned)
        if tx is None:
            raise OAuthError("OAuth state expired or already used")
        if not hmac.compare_digest(tx.browser_nonce, cookie_nonce):
            raise OAuthError("OAuth transaction cookie mismatch")
        return tx

    def create_session(
        self,
        *,
        user_sub: str,
        email: str,
        name: str,
        picture: str | None,
        access_token: str,
        refresh_token: str | None,
        expires_in: int,
    ) -> tuple[UserSession, str]:
        """Mint a brand-new rotated session ID + CSRF token and return (session, signed_cookie)."""
        now = time.time()
        session_id = secrets.token_urlsafe(32)
        csrf_token = secrets.token_urlsafe(32)
        sess = UserSession(
            session_id=session_id,
            csrf_token=csrf_token,
            user_sub=user_sub,
            email=email,
            name=name,
            picture=picture,
            access_token=access_token,
            refresh_token=refresh_token,
            expires_at=now + max(60, int(expires_in)) - 30,
            created_at=now,
            last_seen_at=now,
        )
        with self._lock:
            orphaned = self._prune_locked(now)
            if len(self._sessions) >= _MAX_SESSIONS:
                oldest = min(self._sessions.values(), key=lambda s: s.last_seen_at)
                removed = self._sessions.pop(oldest.session_id, None)
                if removed is not None and not any(
                    s.user_sub == removed.user_sub for s in self._sessions.values()
                ) and removed.user_sub not in orphaned:
                    orphaned.append(removed.user_sub)
            self._sessions[session_id] = sess
        self._notify_expired_users(orphaned)
        return sess, self._sign(session_id)

    def get_session(self, signed_cookie: str | None) -> UserSession | None:
        """Verify signed session cookie and return the active UserSession or None."""
        sid = self._unsign(signed_cookie)
        if not sid:
            return None
        now = time.time()
        orphaned: list[str] = []
        with self._lock:
            sess = self._sessions.get(sid)
            if sess is None:
                return None
            if now - sess.last_seen_at > self.ttl_seconds:
                self._sessions.pop(sid, None)
                orphaned = self._prune_locked(now)
                if not any(s.user_sub == sess.user_sub for s in self._sessions.values()):
                    if sess.user_sub not in orphaned:
                        orphaned.append(sess.user_sub)
                sess = None
            else:
                sess.last_seen_at = now
        if orphaned:
            self._notify_expired_users(orphaned)
        return sess

    def verify_csrf(self, session: UserSession, provided_token: str | None) -> bool:
        if not provided_token:
            return False
        return hmac.compare_digest(session.csrf_token, provided_token)

    def get_valid_access_token(self, session: UserSession) -> str:
        """Return a valid OAuth access token for this session, refreshing if near expiry."""
        with session._lock:
            now = time.time()
            if now < session.expires_at and session.access_token:
                return session.access_token
            if not session.refresh_token or self.oauth_client is None:
                raise OAuthError("Google Drive session expired; please sign in again")
            refreshed = self.oauth_client.refresh_token(session.refresh_token)
            session.access_token = str(refreshed["access_token"])
            if refreshed.get("refresh_token"):
                session.refresh_token = str(refreshed["refresh_token"])
            expires_in = int(refreshed.get("expires_in") or 3600)
            session.expires_at = now + max(60, expires_in) - 30
            return session.access_token

    def delete_session(self, signed_cookie: str | None) -> UserSession | None:
        """Remove a session and best-effort revoke its OAuth token."""
        sid = self._unsign(signed_cookie)
        if not sid:
            return None
        with self._lock:
            sess = self._sessions.pop(sid, None)
        if sess is not None and self.oauth_client is not None:
            token_to_revoke = sess.refresh_token or sess.access_token
            if token_to_revoke:
                self.oauth_client.revoke_token(token_to_revoke)
        return sess

    def has_active_sessions_for_user(self, user_sub: str) -> bool:
        now = time.time()
        with self._lock:
            orphaned = self._prune_locked(now)
            has_active = any(s.user_sub == user_sub for s in self._sessions.values())
        self._notify_expired_users(orphaned)
        return has_active
