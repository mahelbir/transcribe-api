use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, State, multipart::MultipartRejection},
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

pub fn router() -> Router<Arc<Dictation>> {
    let routes = Router::new()
        .route("/models", get(list_models))
        .route("/audio/transcriptions", post(transcribe))
        .layer(DefaultBodyLimit::max(FILE_LIMIT + 64 * 1024));
    Router::new().nest(BASE_PATH, routes)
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
