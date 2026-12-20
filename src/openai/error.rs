use crate::dictation::DictationError;
use axum::{
    Json,
    extract::multipart::MultipartError,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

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

    pub const TOO_LARGE: Self = Self {
        param: Some("file"),
        ..Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file_too_large",
            "Maximum file size is 25 MiB.",
        )
    };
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
            DictationError::TooLong => {
                Self::invalid("file", "Audio exceeds the provider's duration limit.")
            }
            DictationError::UnsupportedModel => {
                Self::invalid("model", "This model is not available.")
            }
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
                "Check the speech provider session.",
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
    fn from(error: MultipartError) -> Self {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Self::TOO_LARGE
        } else {
            Self::invalid("file", "Invalid multipart body.")
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let category = match self.status {
            StatusCode::TOO_MANY_REQUESTS => "rate_limit_error",
            http_status if http_status.is_client_error() => "invalid_request_error",
            _ => "server_error",
        };
        (
            self.status,
            Json(json!({"error": {
                "message": self.message, "code": self.code, "type": category, "param": self.param,
            }})),
        )
            .into_response()
    }
}
