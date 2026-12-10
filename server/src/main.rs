mod auth;
mod config;
mod imap;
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

    let index = cfg.web_dir.join("index.html");
    let state = AppState { cfg: cfg.clone(), store, pusher };
    let protected = Router::new()
        .route("/api/me", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/messages", get(list))
        .route("/api/messages/{uid}", get(message))
        .route("/api/push/key", get(push_key))
        .route("/api/push/subscribe", post(push_subscribe))
        .route("/api/push/unsubscribe", post(push_unsubscribe))
        .route("/api/push/test", post(push_test))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth::require));
    let app = Router::new()
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .merge(protected)
        .fallback_service(ServeDir::new(&cfg.web_dir).fallback(ServeFile::new(index)))
        .with_state(state);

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
