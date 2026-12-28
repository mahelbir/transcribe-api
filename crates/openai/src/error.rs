use axum::{
    Json,
    extract::multipart::MultipartError,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use transcribe_core::DictationError;

#[derive(Debug)]
pub(crate) struct Failure {
    pub status: StatusCode,
    pub code: &'static str,
    message: &'static str,
    param: Option<&'static str>,
}

impl Failure {
    pub const fn new(http_status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status: http_status,
            code,
            message,
            param: None,
        }
    }

    pub const fn invalid(param: &'static str, message: &'static str) -> Self {
        Self {
            param: Some(param),
            ..Self::new(StatusCode::BAD_REQUEST, "invalid_parameter", message)
        }
    }

    pub const TIMEOUT: Self = Self::new(
        StatusCode::GATEWAY_TIMEOUT,
        "timeout",
        "Transcription timed out.",
    );
    pub const RATE_LIMIT: Self = Self::new(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limit_exceeded",
        "Too many requests. Try again later.",
    );
}

impl From<DictationError> for Failure {
    fn from(error: DictationError) -> Self {
        match error {
            DictationError::MissingAudio => Self::invalid("file", "Audio file is required."),
            DictationError::InvalidModelLanguage(message) => Self::invalid("model", message),
            DictationError::InvalidAudio => {
                Self::invalid("file", "Invalid or unsupported audio file.")
            }
            DictationError::UnsupportedModel => {
                Self::invalid("model", "This model is not available.")
            }
            DictationError::UnsupportedMode => Self::invalid(
                "model",
                "Choose a model that supports the requested transcription mode.",
            ),
            DictationError::RateLimited => Self::RATE_LIMIT,
            DictationError::Timeout => Self::TIMEOUT,
            DictationError::Unavailable => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "service_unavailable",
                "Transcription service unavailable.",
            ),
            DictationError::Authentication => Self::new(
                StatusCode::BAD_GATEWAY,
                "provider_authentication_error",
                "Check the speech provider credentials.",
            ),
            DictationError::Upstream => Self::new(
                StatusCode::BAD_GATEWAY,
                "upstream_error",
                "The speech service did not return a valid response.",
            ),
        }
    }
}

impl From<MultipartError> for Failure {
    fn from(_: MultipartError) -> Self {
        Self::invalid("file", "Invalid multipart body.")
    }
}

impl Failure {
    pub(super) fn body(self) -> Value {
        let category = match self.status {
            StatusCode::TOO_MANY_REQUESTS => "rate_limit_error",
            http_status if http_status.is_client_error() => "invalid_request_error",
            _ => "server_error",
        };
        json!({"error": {
            "message": self.message, "code": self.code, "type": category, "param": self.param,
        }})
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}
