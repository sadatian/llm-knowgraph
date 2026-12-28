"""Google Drive OAuth2 PKCE authentication and directory picker REST routes."""

from __future__ import annotations

from typing import Any

from fastapi import APIRouter, HTTPException, Query, Request, Response
from fastapi.responses import RedirectResponse
from pydantic import BaseModel, Field

from knowgraph_app._json import dumps_bytes
from knowgraph_app.auth.oauth import OAuthError
from knowgraph_app.auth.session import OAUTH_TX_COOKIE, SESSION_COOKIE, UserSession
from knowgraph_app.storage.base import StorageError
from knowgraph_app.storage.gdrive import inspect_drive_folder, list_drive_folders, validate_drive_id

auth_router = APIRouter(prefix="/api/v1", tags=["gdrive-auth"])

_PRIVATE_NO_STORE_HEADERS = {
    "Cache-Control": "private, no-store, max-age=0",
    "Pragma": "no-cache",
    "Vary": "Cookie",
}


class SelectFolderRequest(BaseModel):
    folder_id: str = Field(..., min_length=1, max_length=128)
    folder_name: str | None = Field(default=None, max_length=256)
    force_rebuild: bool = False


def _cookie_secure_flag(request: Request) -> bool:
    cfg = request.app.state.config
    if cfg.cookie_secure is not None:
        return bool(cfg.cookie_secure)
    return request.url.scheme == "https"


def _private_json(obj: Any, *, status_code: int = 200) -> Response:
    return Response(
        content=dumps_bytes(obj),
        status_code=status_code,
        media_type="application/json",
        headers=dict(_PRIVATE_NO_STORE_HEADERS),
    )


def _require_session(request: Request) -> UserSession:
    session_manager = request.app.state.session_manager
    sess = session_manager.get_session(request.cookies.get(SESSION_COOKIE))
    if sess is None:
        raise HTTPException(status_code=401, detail="Not authenticated with Google Drive")
    return sess


def _reject_cross_site(request: Request) -> None:
    fetch_site = (request.headers.get("sec-fetch-site") or "").strip().lower()
    if fetch_site == "cross-site":
        raise HTTPException(status_code=403, detail="Cross-site POST request blocked")


def _require_csrf(request: Request, session: UserSession) -> None:
    _reject_cross_site(request)
    session_manager = request.app.state.session_manager
    provided = request.headers.get("x-csrf-token")
    if not session_manager.verify_csrf(session, provided):
        raise HTTPException(status_code=403, detail="Invalid or missing CSRF token")


@auth_router.get("/auth/gdrive/status")
def get_gdrive_auth_status(request: Request) -> Response:
    """Return current caller's Google Drive authentication & directory selection state."""
    oauth_client = request.app.state.oauth_client
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager
    sess = session_manager.get_session(request.cookies.get(SESSION_COOKIE))
    local_available = tenant_manager.default_context is not None

    if sess is None:
        return _private_json(
            {
                "oauth_configured": oauth_client.is_configured,
                "authenticated": False,
                "active_mode": "local" if local_available else "unauthenticated",
                "local_available": local_available,
                "user": None,
                "selected_folder": None,
                "csrf_token": None,
            }
        )

    return _private_json(
        {
            "oauth_configured": oauth_client.is_configured,
            "authenticated": True,
            "active_mode": sess.active_mode,
            "local_available": local_available,
            "user": {
                "email": sess.email,
                "name": sess.name,
                "picture": sess.picture,
            },
            "selected_folder": (
                {"id": sess.selected_folder_id, "name": sess.selected_folder_name}
                if sess.selected_folder_id
                else None
            ),
            "csrf_token": sess.csrf_token,
        }
    )


@auth_router.get("/auth/gdrive/login")
def gdrive_oauth_login(request: Request) -> Response:
    """Initiate Google OAuth2 Authorization Code + PKCE (S256) flow."""
    oauth_client = request.app.state.oauth_client
    session_manager = request.app.state.session_manager
    cfg = request.app.state.config

    if not oauth_client.is_configured:
        raise HTTPException(
            status_code=503,
            detail=(
                "Google Drive OAuth is not configured on this server. "
                "Set KNOWGRAPH_GDRIVE_CLIENT_ID / KNOWGRAPH_GDRIVE_CLIENT_SECRET or provide credentials.json."
            ),
        )

    state, code_challenge, signed_tx = session_manager.create_oauth_transaction()
    redirect_uri = oauth_client.resolve_redirect_uri(cfg)
    auth_url = oauth_client.build_authorization_url(
        redirect_uri=redirect_uri,
        state=state,
        code_challenge=code_challenge,
    )
    resp = RedirectResponse(url=auth_url, status_code=302, headers=dict(_PRIVATE_NO_STORE_HEADERS))
    resp.set_cookie(
        key=OAUTH_TX_COOKIE,
        value=signed_tx,
        max_age=600,
        httponly=True,
        samesite="lax",
        secure=_cookie_secure_flag(request),
        path="/api/v1/auth/gdrive",
    )
    return resp


@auth_router.get("/auth/gdrive/callback")
def gdrive_oauth_callback(
    request: Request,
    code: str | None = Query(None),
    state: str | None = Query(None),
    error: str | None = Query(None),
) -> Response:
    """Complete OAuth2 PKCE callback, rotate session cookie, and open Drive folder picker."""
    oauth_client = request.app.state.oauth_client
    session_manager = request.app.state.session_manager
    cfg = request.app.state.config

    def _error_redirect(reason: str) -> RedirectResponse:
        r = RedirectResponse(url=f"/#gdrive-error={reason}", status_code=302, headers=dict(_PRIVATE_NO_STORE_HEADERS))
        r.delete_cookie(key=OAUTH_TX_COOKIE, path="/api/v1/auth/gdrive")
        return r

    if error:
        return _error_redirect("access_denied")
    if not code or not state:
        return _error_redirect("missing_params")

    try:
        tx = session_manager.consume_oauth_transaction(state, request.cookies.get(OAUTH_TX_COOKIE))
        redirect_uri = oauth_client.resolve_redirect_uri(cfg)
        token_data = oauth_client.exchange_code(
            code=code,
            code_verifier=tx.code_verifier,
            redirect_uri=redirect_uri,
        )
        access_token = str(token_data["access_token"])
        refresh_token = str(token_data["refresh_token"]) if token_data.get("refresh_token") else None
        expires_in = int(token_data.get("expires_in") or 3600)
        profile = oauth_client.fetch_user_profile(access_token)
    except OAuthError:
        return _error_redirect("oauth_failed")

    # Revoke any previous session cookie on this browser before minting rotated session
    old_cookie = request.cookies.get(SESSION_COOKIE)
    if old_cookie:
        session_manager.delete_session(old_cookie)

    _, signed_sid = session_manager.create_session(
        user_sub=str(profile["sub"]),
        email=str(profile.get("email") or ""),
        name=str(profile.get("name") or "Google User"),
        picture=profile.get("picture"),
        access_token=access_token,
        refresh_token=refresh_token,
        expires_in=expires_in,
    )

    resp = RedirectResponse(url="/#gdrive-picker", status_code=302, headers=dict(_PRIVATE_NO_STORE_HEADERS))
    resp.delete_cookie(key=OAUTH_TX_COOKIE, path="/api/v1/auth/gdrive")
    resp.set_cookie(
        key=SESSION_COOKIE,
        value=signed_sid,
        max_age=session_manager.ttl_seconds,
        httponly=True,
        samesite="lax",
        secure=_cookie_secure_flag(request),
        path="/",
    )
    return resp


@auth_router.post("/auth/gdrive/logout")
def gdrive_oauth_logout(
    request: Request,
    clear_cache: bool = Query(True),
) -> Response:
    """Sign out of Google Drive, revoke token, clear session cookie, and optionally purge user's disk cache."""
    _reject_cross_site(request)
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager
    raw_cookie = request.cookies.get(SESSION_COOKIE)
    sess = session_manager.get_session(raw_cookie)
    if sess is not None:
        _require_csrf(request, sess)
        deleted = session_manager.delete_session(raw_cookie)
        if deleted is not None and clear_cache and not session_manager.has_active_sessions_for_user(deleted.user_sub):
            tenant_manager.purge_user_caches(deleted.user_sub)

    resp = _private_json({"status": "ok", "authenticated": False})
    resp.delete_cookie(key=SESSION_COOKIE, path="/")
    resp.delete_cookie(key=OAUTH_TX_COOKIE, path="/api/v1/auth/gdrive")
    return resp


@auth_router.get("/gdrive/folders")
def get_gdrive_folders(
    request: Request,
    parent_id: str = Query("root"),
    q: str | None = Query(None, max_length=120),
    shared: bool = Query(False),
    page_token: str | None = Query(None, max_length=512),
) -> Response:
    """List Google Drive directories visible to the authenticated user's token."""
    sess = _require_session(request)
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager

    def _token_provider() -> str:
        return session_manager.get_valid_access_token(sess)

    try:
        data = list_drive_folders(
            _token_provider,
            parent_id=parent_id,
            query_text=q,
            shared_with_me=shared,
            page_token=page_token,
            http_get=tenant_manager._drive_http_get,
        )
    except (StorageError, OAuthError) as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
    return _private_json(data)


@auth_router.get("/gdrive/folders/{folder_id}/inspect")
def get_gdrive_folder_inspect(
    request: Request,
    folder_id: str,
) -> Response:
    """Check whether a Drive directory contains knowledge-graphs artifacts (schema.json, graphs/, etc.)."""
    sess = _require_session(request)
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager

    def _token_provider() -> str:
        return session_manager.get_valid_access_token(sess)

    try:
        info = inspect_drive_folder(
            _token_provider,
            folder_id,
            http_get=tenant_manager._drive_http_get,
        )
    except (StorageError, OAuthError) as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
    return _private_json(info)


@auth_router.post("/gdrive/select")
def post_gdrive_select_folder(
    request: Request,
    body: SelectFolderRequest,
) -> Response:
    """Bind a Drive directory to the caller's isolated session and compile its AOT cache."""
    _reject_cross_site(request)
    sess = _require_session(request)
    _require_csrf(request, sess)
    session_manager = request.app.state.session_manager
    tenant_manager = request.app.state.tenant_manager

    try:
        safe_folder_id = validate_drive_id(body.folder_id)
    except StorageError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc

    folder_name = body.folder_name or safe_folder_id
    # When not using an injected test service factory, verify folder readability via caller's token
    if tenant_manager._drive_service_factory is None:
        def _token_provider() -> str:
            return session_manager.get_valid_access_token(sess)

        try:
            info = inspect_drive_folder(
                _token_provider,
                safe_folder_id,
                http_get=tenant_manager._drive_http_get,
            )
            folder_name = info.get("name") or folder_name
        except (StorageError, OAuthError) as exc:
            raise HTTPException(status_code=403, detail=str(exc)) from exc

    try:
        ctx = tenant_manager.get_or_build_gdrive_context(
            sess,
            session_manager,
            safe_folder_id,
            folder_name,
            force_rebuild=body.force_rebuild,
        )
    except (StorageError, OAuthError) as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc

    with sess._lock:
        sess.selected_folder_id = safe_folder_id
        sess.selected_folder_name = folder_name
        sess.active_mode = "gdrive"

    rep = ctx.last_build_report
    return _private_json(
        {
            "status": "ok",
            "active_mode": "gdrive",
            "selected_folder": {"id": safe_folder_id, "name": folder_name},
            "cache_hit": rep.cache_hit if rep else False,
            "total_slugs": rep.total_slugs if rep else 0,
            "elapsed_ms": rep.elapsed_ms if rep else 0.0,
        }
    )


@auth_router.post("/gdrive/use-local")
def post_gdrive_use_local(request: Request) -> Response:
    """Switch the caller's session back to local backend (when available) without signing out."""
    _reject_cross_site(request)
    sess = _require_session(request)
    _require_csrf(request, sess)
    tenant_manager = request.app.state.tenant_manager
    if tenant_manager.default_context is None:
        raise HTTPException(status_code=400, detail="No local knowledge-graphs backend is configured")
    with sess._lock:
        sess.active_mode = "local"
    return _private_json({"status": "ok", "active_mode": "local"})
