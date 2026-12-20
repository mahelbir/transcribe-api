mod audio;
pub mod dictation;
pub mod gemini;
pub mod openai;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use dictation::Dictation;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;

fn single_header(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut entries = headers.get_all(name).iter();
    match (entries.next(), entries.next()) {
        (Some(entry), None) => entry.to_str().ok(),
        _ => None,
    }
}

fn has_api_key(headers: &HeaderMap, transcribe_api_key: &str) -> bool {
    let Some((scheme, token)) =
        single_header(headers, header::AUTHORIZATION).and_then(|auth| auth.split_once(' '))
    else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Bearer")
        && bool::from(token.as_bytes().ct_eq(transcribe_api_key.as_bytes()))
}

async fn local_only(
    State(transcribe_api_key): State<Option<Arc<str>>>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let headers = request.headers();
    let host = single_header(headers, header::HOST).and_then(|host| host.parse::<Authority>().ok());
    if headers.contains_key(header::ORIGIN)
        || !matches!(
            host.as_ref().map(Authority::host),
            Some("127.0.0.1" | "localhost")
        )
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(api_key) = transcribe_api_key
        && !has_api_key(headers, &api_key)
    {
        return Ok((
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            Json(json!({"error": {
                "message": "Set your app's API key to match TRANSCRIBE_API_KEY on the server.",
                "type": "authentication_error",
                "code": "invalid_api_key"
            }})),
        )
            .into_response());
    }
    Ok(next.run(request).await)
}

pub fn router(dictation: Arc<Dictation>, apis: Router<Arc<Dictation>>) -> Router {
    router_with_api_key(dictation, apis, None)
}

pub fn router_with_api_key(
    dictation: Arc<Dictation>,
    apis: Router<Arc<Dictation>>,
    transcribe_api_key: Option<&str>,
) -> Router {
    let transcribe_api_key = transcribe_api_key
        .filter(|api_key| !api_key.trim().is_empty())
        .map(Arc::<str>::from);
    apis.route("/health", get(async || Json(json!({"status": "ok"}))))
        .layer(middleware::from_fn_with_state(
            transcribe_api_key,
            local_only,
        ))
        .with_state(dictation)
}
