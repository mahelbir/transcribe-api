mod audio;
pub mod dictation;
pub mod gemini;
pub mod openai;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use dictation::Dictation;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;

const HEALTH_PATH: &str = "/health";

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

fn desktop_preflight(headers: &HeaderMap, method: &Method) -> Result<Response, StatusCode> {
    if single_header(headers, header::ACCESS_CONTROL_REQUEST_METHOD) != Some(method.as_str()) {
        return Err(StatusCode::FORBIDDEN);
    }
    let names = single_header(headers, header::ACCESS_CONTROL_REQUEST_HEADERS)
        .ok_or(StatusCode::FORBIDDEN)?;
    let mut authorization = false;
    for name in names.split(',').map(str::trim) {
        if name.eq_ignore_ascii_case("authorization") {
            authorization = true;
        } else if !name.eq_ignore_ascii_case("content-type") {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if !authorization {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok((
        StatusCode::NO_CONTENT,
        [
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "null"),
            (header::ACCESS_CONTROL_ALLOW_METHODS, method.as_str()),
            (
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "authorization, content-type",
            ),
            (
                header::VARY,
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
            ),
        ],
    )
        .into_response())
}

async fn local_only(
    State(transcribe_api_key): State<Option<Arc<str>>>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let headers = request.headers();
    let host = single_header(headers, header::HOST).and_then(|host| host.parse::<Authority>().ok());
    if !matches!(
        host.as_ref().map(Authority::host),
        Some("127.0.0.1" | "localhost")
    ) {
        return Err(StatusCode::FORBIDDEN);
    }
    let has_origin = headers.contains_key(header::ORIGIN);
    if has_origin {
        if single_header(headers, header::ORIGIN) != Some("null") {
            return Err(StatusCode::FORBIDDEN);
        }
        let method = openai::desktop_method(request.uri().path()).ok_or(StatusCode::FORBIDDEN)?;
        if transcribe_api_key.is_none() {
            return Ok(openai::api_key_required());
        }
        if request.method() == Method::OPTIONS {
            return desktop_preflight(headers, &method);
        }
        if request.method() != method {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let mut response = if let Some(api_key) = transcribe_api_key
        && request.uri().path() != HEALTH_PATH
        && !has_api_key(headers, &api_key)
    {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            Json(json!({"error": {
                "message": "Set your app's API key to match TRANSCRIBE_API_KEY on the server.",
                "type": "authentication_error",
                "code": "invalid_api_key"
            }})),
        )
            .into_response()
    } else {
        next.run(request).await
    };
    if has_origin {
        let headers = response.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("null"),
        );
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    Ok(response)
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
    apis.route(HEALTH_PATH, get(async || Json(json!({"status": "ok"}))))
        .layer(middleware::from_fn_with_state(
            transcribe_api_key,
            local_only,
        ))
        .with_state(dictation)
}
