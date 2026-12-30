//! Shared constant-time Bearer token verification (non-empty guard).

use axum::http::HeaderMap;
use subtle::ConstantTimeEq;

/// Verify `Authorization: Bearer <token>` against `expected` in constant time.
pub fn verify_bearer_header(headers: &HeaderMap, expected: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    let auth_hdr = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut parts = auth_hdr.split_whitespace();
    let Some(scheme) = parts.next() else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return false;
    }
    let Some(provided) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    verify_token_str(provided, expected)
}

/// Constant-time comparison of non-empty secret strings.
#[inline]
pub fn verify_token_str(provided: &str, expected: &str) -> bool {
    !provided.is_empty()
        && !expected.is_empty()
        && bool::from(provided.as_bytes().ct_eq(expected.as_bytes()))
}
