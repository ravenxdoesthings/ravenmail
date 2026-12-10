mod auth;
mod config;
mod imap;
mod parse;
mod push;
mod store;
mod sync;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    middleware,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::broadcast;
use tower_http::services::{ServeDir, ServeFile};

#[derive(Clone)]
struct AppState {
    cfg: config::Config,
    store: Arc<store::Store>,
    pusher: Arc<push::Pusher>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let cfg = config::Config::from_env()?;
    let store = Arc::new(store::Store::open(&cfg.db_path)?);
    let (tx, mut rx) = broadcast::channel(64);

    tokio::spawn(sync::run(cfg.clone(), store.clone(), tx));
    let pusher = Arc::new(push::Pusher::new(store.clone(), cfg.vapid_subject.clone())?);
    let p = pusher.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(m) => {
                    tracing::info!("new mail: {} — {}", m.from, m.subject);
                    p.notify(&m.from, &m.subject, Some(m.uid)).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let app = router(AppState { cfg: cfg.clone(), store, pusher });

    let listener = tokio::net::TcpListener::bind(&cfg.listen).await?;
    tracing::info!("listening on http://{}", cfg.listen);
    axum::serve(listener, app).await?;
    Ok(())
}

#[derive(Deserialize)]
struct ListQuery {
    limit: Option<u32>,
}

type ApiResult<T> = Result<Json<T>, (StatusCode, String)>;

fn internal(e: impl std::fmt::Display) -> (StatusCode, String) {
    tracing::error!("{e}");
    (StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
}

async fn list(State(s): State<AppState>, Query(q): Query<ListQuery>) -> ApiResult<Vec<store::Summary>> {
    s.store.list(q.limit.unwrap_or(50).min(500)).map(Json).map_err(internal)
}

#[derive(Serialize)]
struct Full {
    #[serde(flatten)]
    summary: store::Summary,
    text: Option<String>,
    html: Option<String>,
}

async fn message(State(s): State<AppState>, Path(uid): Path<u32>) -> ApiResult<Full> {
    let summary = s.store.summary(uid).map_err(internal)?.ok_or((StatusCode::NOT_FOUND, "not found".into()))?;
    let (text, html) = match s.store.body(uid).map_err(internal)? {
        Some(b) => b,
        None => {
            let mut mb = imap::connect(&s.cfg).await.map_err(internal)?;
            let b = imap::fetch_body(&mut mb.session, uid).await.map_err(internal)?;
            let _ = mb.session.logout().await;
            s.store.put_body(uid, b.0.as_deref(), b.1.as_deref()).map_err(internal)?;
            b
        }
    };
    Ok(Json(Full { summary, text, html }))
}

async fn push_key(State(s): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "key": s.pusher.public_key }))
}

async fn push_subscribe(
    State(s): State<AppState>,
    Json(sub): Json<web_push::SubscriptionInfo>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Only accept https endpoints; the endpoint is where we will POST later.
    if !sub.endpoint.starts_with("https://") {
        return Err((StatusCode::BAD_REQUEST, "endpoint must be https".into()));
    }
    let json = serde_json::to_string(&sub).map_err(internal)?;
    s.store.add_subscription(&sub.endpoint, &json).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Unsub {
    endpoint: String,
}

async fn push_unsubscribe(State(s): State<AppState>, Json(b): Json<Unsub>) -> Result<StatusCode, (StatusCode, String)> {
    s.store.remove_subscription(&b.endpoint).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn push_test(State(s): State<AppState>) -> Json<serde_json::Value> {
    let (sent, errors) = s.pusher.notify("Ravenmail", "Test notification", None).await;
    Json(serde_json::json!({ "sent": sent, "errors": errors }))
}

fn router(state: AppState) -> Router {
    let index = state.cfg.web_dir.join("index.html");
    let web_dir = state.cfg.web_dir.clone();
    let protected = Router::new()
        .route("/api/me", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/messages", get(list))
        .route("/api/messages/{uid}", get(message))
        .route("/api/push/key", get(push_key))
        .route("/api/push/subscribe", post(push_subscribe))
        .route("/api/push/unsubscribe", post(push_unsubscribe))
        .route("/api/push/test", post(push_test))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth::require));
    Router::new()
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .merge(protected)
        .fallback_service(ServeDir::new(web_dir).fallback(ServeFile::new(index)))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use std::path::Path as FsPath;
    use tower::ServiceExt;

    fn state() -> AppState {
        let store = Arc::new(store::Store::open(FsPath::new(":memory:")).unwrap());
        let cfg = config::Config {
            imap_host: "localhost".into(),
            imap_user: "u".into(),
            imap_password: "p".into(),
            listen: "127.0.0.1:0".into(),
            db_path: ":memory:".into(),
            web_dir: "/nonexistent".into(),
            poll_secs: 60,
            ui_password: "correct horse".into(),
            cookie_secure: false,
            vapid_subject: "mailto:t@example.com".into(),
        };
        let pusher = Arc::new(push::Pusher::new(store.clone(), cfg.vapid_subject.clone()).unwrap());
        AppState { cfg, store, pusher }
    }

    async fn call(app: &Router, req: Request<Body>) -> axum::response::Response {
        app.clone().oneshot(req).await.unwrap()
    }

    fn login_req(password: &str) -> Request<Body> {
        Request::post("/api/login")
            .header("content-type", "application/json")
            .body(Body::from(format!(r#"{{"password":"{password}"}}"#)))
            .unwrap()
    }

    fn get(uri: &str, cookie: Option<&str>) -> Request<Body> {
        let mut r = Request::get(uri);
        if let Some(c) = cookie {
            r = r.header("cookie", format!("rm_session={c}"));
        }
        r.body(Body::empty()).unwrap()
    }

    /// Log in and return the session token from Set-Cookie.
    async fn session(app: &Router) -> String {
        let resp = call(app, login_req("correct horse")).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let sc = resp.headers()[axum::http::header::SET_COOKIE].to_str().unwrap().to_string();
        sc.strip_prefix("rm_session=").unwrap().split(';').next().unwrap().to_string()
    }

    #[tokio::test]
    async fn api_requires_a_session() {
        let app = router(state());
        for uri in ["/api/me", "/api/messages", "/api/messages/1", "/api/push/key"] {
            assert_eq!(call(&app, get(uri, None)).await.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
        assert_eq!(call(&app, get("/api/me", Some("forged"))).await.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn wrong_password_is_rejected_without_a_cookie() {
        let app = router(state());
        let resp = call(&app, login_req("wrong")).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(resp.headers().get(axum::http::header::SET_COOKIE).is_none());
    }

    #[tokio::test]
    async fn login_grants_access_and_logout_revokes_it() {
        let app = router(state());
        let tok = session(&app).await;
        assert_eq!(call(&app, get("/api/me", Some(&tok))).await.status(), StatusCode::NO_CONTENT);

        let out = Request::post("/api/logout").header("cookie", format!("rm_session={tok}")).body(Body::empty()).unwrap();
        assert_eq!(call(&app, out).await.status(), StatusCode::NO_CONTENT);
        assert_eq!(call(&app, get("/api/me", Some(&tok))).await.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn expired_session_is_rejected() {
        let st = state();
        st.store.create_session("old", store::now() - 1).unwrap();
        let app = router(st);
        assert_eq!(call(&app, get("/api/me", Some("old"))).await.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn messages_list_returns_cached_mail_newest_first() {
        let st = state();
        for uid in 1..=3 {
            st.store
                .insert(&store::Summary { uid, subject: format!("s{uid}"), from: "f".into(), date: 0, seen: false })
                .unwrap();
        }
        let app = router(st);
        let tok = session(&app).await;
        let resp = call(&app, get("/api/messages?limit=2", Some(&tok))).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let uids: Vec<u64> = v.as_array().unwrap().iter().map(|m| m["uid"].as_u64().unwrap()).collect();
        assert_eq!(uids, vec![3, 2]);
    }

    #[tokio::test]
    async fn unknown_message_is_404() {
        let app = router(state());
        let tok = session(&app).await;
        assert_eq!(call(&app, get("/api/messages/42", Some(&tok))).await.status(), StatusCode::NOT_FOUND);
    }

    fn post_json(uri: &str, tok: &str, body: &str) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/json")
            .header("cookie", format!("rm_session={tok}"))
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn subscribe_rejects_non_https_endpoints() {
        let st = state();
        let app = router(st.clone());
        let tok = session(&app).await;
        let bad = r#"{"endpoint":"http://push.example/x","keys":{"p256dh":"a","auth":"b"}}"#;
        assert_eq!(call(&app, post_json("/api/push/subscribe", &tok, bad)).await.status(), StatusCode::BAD_REQUEST);
        assert!(st.store.subscriptions().unwrap().is_empty());
    }

    #[tokio::test]
    async fn subscribe_then_unsubscribe() {
        let st = state();
        let app = router(st.clone());
        let tok = session(&app).await;
        let ok = r#"{"endpoint":"https://push.example/x","keys":{"p256dh":"a","auth":"b"}}"#;
        assert_eq!(call(&app, post_json("/api/push/subscribe", &tok, ok)).await.status(), StatusCode::NO_CONTENT);
        assert_eq!(st.store.subscriptions().unwrap().len(), 1);

        let un = r#"{"endpoint":"https://push.example/x"}"#;
        assert_eq!(call(&app, post_json("/api/push/unsubscribe", &tok, un)).await.status(), StatusCode::NO_CONTENT);
        assert!(st.store.subscriptions().unwrap().is_empty());
    }

    #[tokio::test]
    async fn push_key_is_exposed_to_logged_in_users() {
        let st = state();
        let expected = st.pusher.public_key.clone();
        let app = router(st);
        let tok = session(&app).await;
        let resp = call(&app, get("/api/push/key", Some(&tok))).await;
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["key"], expected);
    }
}
