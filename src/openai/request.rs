use std::collections::HashSet;

use axum::extract::Multipart;
use bytes::Bytes;
use tokio::io::AsyncWriteExt;

use super::error::Failure;
use crate::{
    audio,
    dictation::{DictationError, Language, RecordingAudio, parse_language},
};

const IGNORED_FIELDS: [&str; 3] = ["prompt", "temperature", "keywords"];
const FORM_FIELDS: [&str; 7] = [
    "file",
    "model",
    "language",
    "languages",
    "response_format",
    "stream",
    "timestamp_granularities",
];

#[derive(PartialEq)]
pub enum ResponseFormat {
    Json,
    Text,
    VerboseJson,
}

pub struct TranscriptionRequest {
    pub audio: RecordingAudio,
    pub model: Option<String>,
    pub language: Option<Language>,
    pub format: ResponseFormat,
    pub stream: bool,
    pub ignored: Vec<&'static str>,
}

impl TranscriptionRequest {
    pub async fn parse(mut form: Multipart) -> Result<Self, Failure> {
        let mut model = None;
        let mut audio = RecordingAudio::Bytes(Bytes::new());
        let mut language = None;
        let mut format = ResponseFormat::Json;
        let mut stream = false;
        let mut fields = HashSet::new();
        while let Some(mut field) = form.next_field().await? {
            let field_name = match field.name() {
                Some("languages[]") => "languages",
                Some("keywords[]") => "keywords",
                Some("timestamp_granularities[]") => "timestamp_granularities",
                Some(name) => name,
                None => "",
            };
            let name = FORM_FIELDS
                .into_iter()
                .chain(IGNORED_FIELDS)
                .find(|name| *name == field_name)
                .ok_or(Failure::invalid("form", "Unsupported multipart field."))?;
            if name == "languages" && fields.contains("language")
                || name == "language" && fields.contains("languages")
            {
                return Err(Failure::invalid("languages", "Provide one language hint."));
            }
            if !fields.insert(name) && name != "keywords" {
                return Err(Failure::invalid(name, "Only one value is supported."));
            }
            if IGNORED_FIELDS.contains(&name) {
                continue;
            }
            if name == "file" {
                let mut file = audio::temporary_file().await?;
                let mut empty = true;
                while let Some(chunk) = field.chunk().await? {
                    file.write_all(&chunk)
                        .await
                        .map_err(|_| DictationError::Unavailable)?;
                    empty &= chunk.is_empty();
                }
                if !empty {
                    audio = RecordingAudio::File(audio::finish_file(file).await?);
                }
                continue;
            }
            let content = field.bytes().await?;
            let option = std::str::from_utf8(&content)
                .map_err(|_| Failure::invalid(name, "Expected UTF-8."))?
                .trim();
            match (name, option) {
                ("model", id) => model = Some(id.to_owned()),
                ("language" | "languages", code) => {
                    language = Some(
                        parse_language(code).map_err(|message| Failure::invalid(name, message))?,
                    )
                }
                ("response_format", "text") => format = ResponseFormat::Text,
                ("response_format", "verbose_json") => format = ResponseFormat::VerboseJson,
                ("timestamp_granularities", "segment") => {}
                ("stream", "true" | "1") => stream = true,
                ("response_format", "json") | ("stream", "false" | "0") => {}
                ("timestamp_granularities", _) => {
                    return Err(Failure::invalid(
                        name,
                        "Use segment with response_format=verbose_json.",
                    ));
                }
                ("response_format", _) => {
                    return Err(Failure::invalid(name, "Use json, text, or verbose_json."));
                }
                _ => return Err(Failure::invalid(name, "Use true, false, 1, or 0.")),
            }
        }
        if stream && format != ResponseFormat::Json {
            return Err(Failure::invalid(
                "stream",
                "Streaming requires response_format=json.",
            ));
        }
        if fields.contains("timestamp_granularities") && format != ResponseFormat::VerboseJson {
            return Err(Failure::invalid(
                "timestamp_granularities",
                "Segment timestamps require response_format=verbose_json.",
            ));
        }
        Ok(Self {
            audio,
            model,
            language,
            format,
            stream,
            ignored: IGNORED_FIELDS
                .into_iter()
                .filter(|name| fields.contains(name))
                .collect(),
        })
    }
}
