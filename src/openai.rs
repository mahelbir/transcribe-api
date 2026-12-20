use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, State, multipart::MultipartRejection},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};

mod error;
mod request;

use crate::dictation::Dictation;
use error::Failure;
use request::{FILE_LIMIT, TranscriptionRequest};

pub const BASE_PATH: &str = "/openai/v1";
const MODELS_PATH: &str = "/models";
const TRANSCRIPTIONS_PATH: &str = "/audio/transcriptions";

pub fn router() -> Router<Arc<Dictation>> {
    let routes = Router::new()
        .route(MODELS_PATH, get(list_models))
        .route(TRANSCRIPTIONS_PATH, post(transcribe))
        .layer(DefaultBodyLimit::max(FILE_LIMIT + 64 * 1024));
    Router::new().nest(BASE_PATH, routes)
}

pub(crate) fn desktop_method(path: &str) -> Option<Method> {
    match path.strip_prefix(BASE_PATH)? {
        MODELS_PATH => Some(Method::GET),
        TRANSCRIPTIONS_PATH => Some(Method::POST),
        _ => None,
    }
}

pub(crate) fn api_key_required() -> Response {
    Failure::new(
        StatusCode::FORBIDDEN,
        "api_key_required",
        "Origin: null requires an API key. Set TRANSCRIBE_API_KEY in .env, restart the server, and enter the same key in your app's API Key field.",
    )
    .into_response()
}

async fn list_models(State(dictation): State<Arc<Dictation>>) -> Json<Value> {
    let models: Vec<_> = dictation
        .models()
        .iter()
        .map(|model| json!({"id": model.id, "object": "model", "created": 0, "owned_by": model.provider}))
        .collect();
    Json(json!({"object": "list", "data": models}))
}

async fn transcribe(
    State(dictation): State<Arc<Dictation>>,
    form: Result<Multipart, MultipartRejection>,
) -> Result<Response, Failure> {
    let form = form.map_err(|_| Failure::invalid("file", "Expected multipart/form-data."))?;
    let slot = dictation.reserve()?;
    let request = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        TranscriptionRequest::parse(form, dictation.models()),
    )
    .await
    .map_err(|_| {
        Failure::new(
            axum::http::StatusCode::REQUEST_TIMEOUT,
            "upload_timeout",
            "Upload timed out.",
        )
    })??;
    let transcript = slot
        .transcribe(request.audio, request.model.as_deref(), request.language)
        .await?;
    if request.plain_text {
        return Ok(transcript.text.into_response());
    }
    let mut body = json!({"text":transcript.text});
    if let Some(word_parts) = transcript.word_parts {
        body["word_parts"] = json!(word_parts);
    }
    Ok(Json(body).into_response())
}
