use crate::{AppState, store::now};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::time::Duration;
use subtle::ConstantTimeEq;

const COOKIE: &str = "rm_session";
const TTL_SECS: i64 = 30 * 24 * 3600;

fn token_from(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(&format!("{COOKIE}=")).map(str::to_string))
}

fn cookie(value: &str, max_age: i64, secure: bool) -> String {
    format!(
        "{COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    )
}

/// Middleware: reject requests without a valid session cookie.
pub async fn require(State(s): State<AppState>, req: Request, next: Next) -> Response {
    match token_from(req.headers()) {
        Some(t) if s.store.session_valid(&t).unwrap_or(false) => next.run(req).await,
        _ => StatusCode::UNAUTHORIZED.into_response(),
    }
}

#[derive(Deserialize)]
pub struct LoginBody {
    password: String,
}

pub async fn login(State(s): State<AppState>, Json(b): Json<LoginBody>) -> Response {
    let ok: bool = b.password.as_bytes().ct_eq(s.cfg.ui_password.as_bytes()).into();
    if !ok {
        // Crude brute-force brake: every failed attempt costs a second.
        tokio::time::sleep(Duration::from_secs(1)).await;
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let bytes: [u8; 32] = rand::random();
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if s.store.create_session(&token, now() + TTL_SECS).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie(&token, TTL_SECS, s.cfg.cookie_secure))]).into_response()
}

pub async fn logout(State(s): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(t) = token_from(&headers) {
        let _ = s.store.delete_session(&t);
    }
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie("", 0, s.cfg.cookie_secure))]).into_response()
}
