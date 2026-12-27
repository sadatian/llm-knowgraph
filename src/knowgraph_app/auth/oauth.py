"""Google OAuth2 Authorization Code + PKCE (S256) client for read-only Drive access."""

from __future__ import annotations

import base64
import hashlib
import secrets
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from knowgraph_app._json import loads
from knowgraph_app.config import AppConfig

GOOGLE_AUTH_URI = "https://accounts.google.com/o/oauth2/v2/auth"
GOOGLE_TOKEN_URI = "https://oauth2.googleapis.com/token"
GOOGLE_USERINFO_URI = "https://openidconnect.googleapis.com/v1/userinfo"
GOOGLE_REVOKE_URI = "https://oauth2.googleapis.com/revoke"
GOOGLE_DRIVE_ABOUT_URI = "https://www.googleapis.com/drive/v3/about?fields=user(emailAddress,displayName,permissionId,photoLink)"

OAUTH_SCOPES: tuple[str, ...] = (
    "https://www.googleapis.com/auth/drive.readonly",
    "openid",
    "email",
    "profile",
)

_ALLOWED_GOOGLE_HOSTS = frozenset({
    "accounts.google.com",
    "oauth2.googleapis.com",
    "openidconnect.googleapis.com",
    "www.googleapis.com",
})

_HTTP_TIMEOUT_S = 15


class OAuthError(RuntimeError):
    """Raised when Google OAuth2 configuration, exchange, or profile fetch fails."""


@dataclass(slots=True)
class GDriveOAuthConfig:
    """Resolved Google OAuth2 client credentials."""

    client_id: str
    client_secret: str
    redirect_uri: str | None = None
    auth_uri: str = GOOGLE_AUTH_URI
    token_uri: str = GOOGLE_TOKEN_URI

    @classmethod
    def resolve(cls, config: AppConfig) -> GDriveOAuthConfig | None:
        """Resolve OAuth client config from AppConfig env vars or credentials.json."""
        if config.gdrive_client_id:
            return cls(
                client_id=config.gdrive_client_id.strip(),
                client_secret=(config.gdrive_client_secret or "").strip(),
                redirect_uri=config.gdrive_redirect_uri,
            )

        cred_path: Path = config.gdrive_credentials.expanduser()
        if not cred_path.is_file():
            return None
        try:
            raw = loads(cred_path.read_bytes())
        except Exception:
            return None
        if not isinstance(raw, dict):
            return None
        section = raw.get("web") or raw.get("installed")
        if not isinstance(section, dict) or not section.get("client_id"):
            return None

        auth_uri = str(section.get("auth_uri") or GOOGLE_AUTH_URI)
        token_uri = str(section.get("token_uri") or GOOGLE_TOKEN_URI)
        # Pin endpoints to verified Google hosts to prevent credential exfiltration via tampered JSON
        if urllib.parse.urlparse(auth_uri).hostname not in _ALLOWED_GOOGLE_HOSTS:
            auth_uri = GOOGLE_AUTH_URI
        if urllib.parse.urlparse(token_uri).hostname not in _ALLOWED_GOOGLE_HOSTS:
            token_uri = GOOGLE_TOKEN_URI

        redirect_uri = config.gdrive_redirect_uri
        if not redirect_uri:
            uris = section.get("redirect_uris")
            if isinstance(uris, list):
                for u in uris:
                    if isinstance(u, str) and "/api/v1/auth/gdrive/callback" in u:
                        redirect_uri = u
                        break

        return cls(
            client_id=str(section["client_id"]).strip(),
            client_secret=str(section.get("client_secret") or "").strip(),
            redirect_uri=redirect_uri,
            auth_uri=auth_uri,
            token_uri=token_uri,
        )


def generate_pkce_pair() -> tuple[str, str]:
    """Generate a RFC 7636 PKCE (code_verifier, S256 code_challenge) pair."""
    verifier = secrets.token_urlsafe(64)
    digest = hashlib.sha256(verifier.encode("ascii")).digest()
    challenge = base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii")
    return verifier, challenge


def _validate_google_url(url: str) -> None:
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme != "https" or parsed.hostname not in _ALLOWED_GOOGLE_HOSTS:
        raise OAuthError("Blocked non-Google OAuth endpoint URL")


def _default_http_request(
    method: str,
    url: str,
    *,
    headers: dict[str, str] | None = None,
    body: bytes | None = None,
) -> tuple[int, bytes]:
    _validate_google_url(url)
    req = urllib.request.Request(url, data=body, method=method, headers=headers or {})
    try:
        with urllib.request.urlopen(req, timeout=_HTTP_TIMEOUT_S) as resp:
            return int(resp.status), resp.read()
    except urllib.error.HTTPError as exc:
        return int(exc.code), exc.read()
    except urllib.error.URLError as exc:
        raise OAuthError("Network error communicating with Google OAuth") from exc


class GDriveOAuthClient:
    """Stateless Google OAuth2 PKCE helper (supports injectable HTTP transport for testing)."""

    def __init__(
        self,
        oauth_config: GDriveOAuthConfig | None,
        *,
        http_request: Callable[..., tuple[int, bytes]] | None = None,
    ) -> None:
        self.oauth_config = oauth_config
        self._http_request = http_request or _default_http_request

    @property
    def is_configured(self) -> bool:
        return self.oauth_config is not None and bool(self.oauth_config.client_id)

    def resolve_redirect_uri(self, app_config: AppConfig) -> str:
        """Return a trusted redirect URI without trusting arbitrary Host headers."""
        if self.oauth_config and self.oauth_config.redirect_uri:
            return self.oauth_config.redirect_uri
        host = app_config.host
        if host in ("0.0.0.0", "::", ""):
            host = "127.0.0.1"
        scheme = "https" if app_config.cookie_secure is True else "http"
        return f"{scheme}://{host}:{app_config.port}/api/v1/auth/gdrive/callback"

    def build_authorization_url(
        self,
        *,
        redirect_uri: str,
        state: str,
        code_challenge: str,
    ) -> str:
        if not self.oauth_config:
            raise OAuthError("Google Drive OAuth is not configured")
        params = {
            "client_id": self.oauth_config.client_id,
            "redirect_uri": redirect_uri,
            "response_type": "code",
            "scope": " ".join(OAUTH_SCOPES),
            "access_type": "offline",
            "prompt": "consent select_account",
            "include_granted_scopes": "false",
            "state": state,
            "code_challenge": code_challenge,
            "code_challenge_method": "S256",
        }
        return f"{self.oauth_config.auth_uri}?{urllib.parse.urlencode(params)}"

    def exchange_code(
        self,
        *,
        code: str,
        code_verifier: str,
        redirect_uri: str,
    ) -> dict[str, Any]:
        if not self.oauth_config:
            raise OAuthError("Google Drive OAuth is not configured")
        form: dict[str, str] = {
            "grant_type": "authorization_code",
            "code": code,
            "code_verifier": code_verifier,
            "redirect_uri": redirect_uri,
            "client_id": self.oauth_config.client_id,
        }
        if self.oauth_config.client_secret:
            form["client_secret"] = self.oauth_config.client_secret
        status, raw = self._http_request(
            "POST",
            self.oauth_config.token_uri,
            headers={"Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json"},
            body=urllib.parse.urlencode(form).encode("utf-8"),
        )
        if status != 200:
            raise OAuthError(f"Google OAuth token exchange failed (HTTP {status})")
        data = loads(raw)
        if not isinstance(data, dict) or not data.get("access_token"):
            raise OAuthError("Google OAuth token response missing access_token")
        return data

    def refresh_token(self, refresh_token: str) -> dict[str, Any]:
        if not self.oauth_config:
            raise OAuthError("Google Drive OAuth is not configured")
        form: dict[str, str] = {
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "client_id": self.oauth_config.client_id,
        }
        if self.oauth_config.client_secret:
            form["client_secret"] = self.oauth_config.client_secret
        status, raw = self._http_request(
            "POST",
            self.oauth_config.token_uri,
            headers={"Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json"},
            body=urllib.parse.urlencode(form).encode("utf-8"),
        )
        if status != 200:
            raise OAuthError(f"Google OAuth token refresh failed (HTTP {status})")
        data = loads(raw)
        if not isinstance(data, dict) or not data.get("access_token"):
            raise OAuthError("Google OAuth refresh response missing access_token")
        return data

    def fetch_user_profile(self, access_token: str) -> dict[str, str | None]:
        """Fetch immutable user subject ID (`sub`) and display info for tenant isolation."""
        status, raw = self._http_request(
            "GET",
            GOOGLE_USERINFO_URI,
            headers={"Authorization": f"Bearer {access_token}", "Accept": "application/json"},
        )
        if status == 200:
            data = loads(raw)
            if isinstance(data, dict) and data.get("sub"):
                return {
                    "sub": str(data["sub"]),
                    "email": str(data.get("email") or ""),
                    "name": str(data.get("name") or data.get("email") or "Google User"),
                    "picture": str(data["picture"]) if data.get("picture") else None,
                }

        # Fallback to Drive about.get if userinfo scope wasn't granted
        status2, raw2 = self._http_request(
            "GET",
            GOOGLE_DRIVE_ABOUT_URI,
            headers={"Authorization": f"Bearer {access_token}", "Accept": "application/json"},
        )
        if status2 == 200:
            data2 = loads(raw2)
            user = data2.get("user") if isinstance(data2, dict) else None
            if isinstance(user, dict) and (user.get("permissionId") or user.get("emailAddress")):
                sub = str(user.get("permissionId") or user.get("emailAddress"))
                return {
                    "sub": sub,
                    "email": str(user.get("emailAddress") or ""),
                    "name": str(user.get("displayName") or user.get("emailAddress") or "Google User"),
                    "picture": str(user["photoLink"]) if user.get("photoLink") else None,
                }
        raise OAuthError("Failed to retrieve authenticated Google user identity")

    def revoke_token(self, token: str) -> None:
        """Best-effort token revocation on logout (never raises)."""
        if not token:
            return
        try:
            self._http_request(
                "POST",
                GOOGLE_REVOKE_URI,
                headers={"Content-Type": "application/x-www-form-urlencoded"},
                body=urllib.parse.urlencode({"token": token}).encode("utf-8"),
            )
        except Exception:
            pass
