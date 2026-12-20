use std::collections::HashSet;

use axum::extract::Multipart;
use bytes::Bytes;

use super::error::Failure;
use crate::dictation::{Language, Model, parse_language};

pub const FILE_LIMIT: usize = 25 * 1024 * 1024;
const FORM_FIELDS: [&str; 8] = [
    "file",
    "model",
    "language",
    "languages",
    "response_format",
    "stream",
    "prompt",
    "temperature",
];

pub struct TranscriptionRequest {
    pub audio: Bytes,
    pub model: Option<String>,
    pub language: Option<Language>,
    pub plain_text: bool,
}

fn is_zero_temperature(temperature: &str) -> bool {
    let mantissa = temperature
        .split_once(['e', 'E'])
        .map_or(temperature, |(mantissa, _)| mantissa);
    temperature.parse::<f32>() == Ok(0.0) && !mantissa.contains(|digit| matches!(digit, '1'..='9'))
}

impl TranscriptionRequest {
    pub async fn parse(mut form: Multipart, models: &[Model]) -> Result<Self, Failure> {
        let mut model = None;
        let mut audio = Bytes::new();
        let mut language = None;
        let mut plain_text = false;
        let mut fields = HashSet::new();
        while let Some(field) = form.next_field().await? {
            let field_name = match field.name() {
                Some("languages[]") => "languages",
                Some(name) => name,
                None => "",
            };
            let name = FORM_FIELDS
                .into_iter()
                .find(|name| *name == field_name)
                .ok_or(Failure::invalid("form", "Unsupported multipart field."))?;
            if name == "languages" && fields.contains("language")
                || name == "language" && fields.contains("languages")
            {
                return Err(Failure::invalid("languages", "Provide one language hint."));
            }
            if !fields.insert(name) {
                return Err(Failure::invalid(name, "Only one value is supported."));
            }
            let content = field.bytes().await?;
            if name == "file" {
                if content.len() > FILE_LIMIT {
                    return Err(Failure::TOO_LARGE);
                }
                audio = content;
                continue;
            }
            let option = std::str::from_utf8(&content)
                .map_err(|_| Failure::invalid(name, "Expected UTF-8."))?
                .trim();
            match (name, option) {
                (
                    "model",
                    "whisper-1" | "gpt-transcribe" | "gpt-4o-transcribe" | "gpt-4o-mini-transcribe",
                ) if !models.iter().any(|model| model.id == option) => {}
                ("model", id) => model = Some(id.to_owned()),
                ("language" | "languages", code) => {
                    language = Some(
                        parse_language(code).map_err(|message| Failure::invalid(name, message))?,
                    )
                }
                ("response_format", "text") => plain_text = true,
                ("response_format", "json") | ("stream", "false" | "0") | ("prompt", "") => {}
                ("temperature", temperature) if is_zero_temperature(temperature) => {}
                _ => return Err(Failure::invalid(name, "Unsupported transcription option.")),
            }
        }
        Ok(Self {
            audio,
            model,
            language,
            plain_text,
        })
    }
}
