pub use transcribe_core as dictation;
pub use transcribe_gemini as gemini;
pub use transcribe_openai as openai;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use dictation::Dictation;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tower_http::cors::{Any, CorsLayer};

pub const HEALTH_PATH: &str = "/";
pub const HEALTH_BODY: &str = r#"{"status":"ok"}"#;

fn has_api_key(headers: &HeaderMap, transcribe_api_key: &str) -> bool {
    let mut credentials = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(authorization), None) = (credentials.next(), credentials.next()) else {
        return false;
    };
    let Some((scheme, token)) = authorization
        .to_str()
        .ok()
        .and_then(|auth| auth.split_once(' '))
    else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Bearer")
        && bool::from(token.as_bytes().ct_eq(transcribe_api_key.as_bytes()))
}

async fn check_api_key(
    State(transcribe_api_key): State<Arc<str>>,
    request: Request,
    next: Next,
) -> Response {
    if !has_api_key(request.headers(), &transcribe_api_key) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            Json(json!({"error": {
                "message": "Set your app's API key to match TRANSCRIBE_API_KEY on the server.",
                "type": "authentication_error",
                "code": "invalid_api_key"
            }})),
        )
            .into_response();
    }
    next.run(request).await
}

pub fn router(dictation: Arc<Dictation>, apis: Router<Arc<Dictation>>) -> Router {
    router_with_api_key(dictation, apis, None)
}

pub fn router_with_api_key(
    dictation: Arc<Dictation>,
    apis: Router<Arc<Dictation>>,
    transcribe_api_key: Option<&str>,
) -> Router {
    let apis = match transcribe_api_key.filter(|api_key| !api_key.trim().is_empty()) {
        Some(api_key) => apis.layer(middleware::from_fn_with_state(
            Arc::<str>::from(api_key),
            check_api_key,
        )),
        None => apis,
    };
    apis.route(
        HEALTH_PATH,
        get(async || ([(header::CONTENT_TYPE, "application/json")], HEALTH_BODY)),
    )
    .layer(
        CorsLayer::new()
            .allow_origin(Any)
            .expose_headers([openai::IGNORED_PARAMETERS])
            .allow_methods([Method::GET, Method::HEAD, Method::POST])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]),
    )
    .with_state(dictation)
}
