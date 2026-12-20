mod audio;
pub mod dictation;
pub mod gemini;
pub mod openai;

use axum::{
    Json, Router,
    extract::Request,
    http::{StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use dictation::Dictation;
use serde_json::json;
use std::sync::Arc;

async fn local_only(request: Request, next: Next) -> Result<Response, StatusCode> {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<Authority>().ok());
    if headers.contains_key(header::ORIGIN)
        || !matches!(
            host.as_ref().map(Authority::host),
            Some("127.0.0.1" | "localhost")
        )
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(next.run(request).await)
}

pub fn router(dictation: Arc<Dictation>, apis: Router<Arc<Dictation>>) -> Router {
    apis.route("/health", get(async || Json(json!({"status": "ok"}))))
        .layer(middleware::from_fn(local_only))
        .with_state(dictation)
}
