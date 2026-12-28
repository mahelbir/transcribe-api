use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Multipart, State, multipart::MultipartRejection},
    http::{HeaderName, Method, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower_http::cors::{Any, CorsLayer};

mod error;
mod request;
mod stream;
#[cfg(test)]
mod tests;

use error::Failure;
use request::{ResponseFormat, TranscriptionRequest};
use transcribe_core::{Dictation, DictationError, TranscriptionMode};

pub const BASE_PATH: &str = "/openai/v1";
const IGNORED_PARAMETERS: HeaderName = HeaderName::from_static("x-ignored-parameters");
const MODELS_PATH: &str = "/models";
const TRANSCRIPTIONS_PATH: &str = "/audio/transcriptions";

pub fn cors() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(Any)
        .expose_headers([IGNORED_PARAMETERS])
        .allow_methods([Method::GET, Method::HEAD, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
}

pub fn unauthorized() -> Response {
    Json(json!({"error": {
        "message": "Set your app's API key to match TRANSCRIBE_API_KEY on the server.",
        "type": "authentication_error",
        "code": "invalid_api_key"
    }}))
    .into_response()
}

pub fn routes(shutdown: CancellationToken) -> Router<Arc<Dictation>> {
    Router::new()
        .route(MODELS_PATH, get(list_models))
        .route(
            TRANSCRIPTIONS_PATH,
            post(transcribe).layer(Extension(shutdown)),
        )
        .layer(DefaultBodyLimit::disable())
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
    Extension(shutdown): Extension<CancellationToken>,
    form: Result<Multipart, MultipartRejection>,
) -> Result<Response, Failure> {
    let form = form.map_err(|_| Failure::invalid("file", "Expected multipart/form-data."))?;
    let request = shutdown
        .run_until_cancelled(TranscriptionRequest::parse(form))
        .await
        .ok_or(DictationError::Unavailable)??;
    let ignored = request.ignored.join(", ");
    let response = transcription_response(dictation, request).await?;
    if ignored.is_empty() {
        return Ok(response);
    }
    Ok(([(IGNORED_PARAMETERS, ignored)], response).into_response())
}

async fn transcription_response(
    dictation: Arc<Dictation>,
    request: TranscriptionRequest,
) -> Result<Response, Failure> {
    if request.stream {
        return stream::transcribe(dictation, request).await;
    }
    let mode = match request.format {
        ResponseFormat::VerboseJson => TranscriptionMode::Segments,
        ResponseFormat::Text | ResponseFormat::Json => TranscriptionMode::Standard,
    };
    let transcript = dictation
        .transcribe_audio(
            request.audio,
            request.model.as_deref(),
            request.language,
            mode,
        )
        .await
        .map_err(|error| match (error, &request.format) {
            (DictationError::UnsupportedMode, ResponseFormat::VerboseJson) => {
                Failure::invalid("model", "Choose a model that supports segment timestamps.")
            }
            _ => Failure::from(error),
        })?;
    if request.format == ResponseFormat::Text {
        return Ok(transcript.text.into_response());
    }
    let mut body = json!({"text":transcript.text});
    if request.format == ResponseFormat::VerboseJson {
        let timing = transcript.timing.ok_or(DictationError::Upstream)?;
        body["duration"] = json!(timing.duration);
        body["language"] = json!(timing.language);
        body["segments"] = timing.segments.into_iter().enumerate().map(|(id, segment)| {
            json!({"id":id, "start":segment.start, "end":segment.end, "text":segment.text})
        }).collect();
    } else if let Some(word_parts) = transcript.word_parts {
        body["word_parts"] = json!(word_parts);
    }
    Ok(Json(body).into_response())
}
