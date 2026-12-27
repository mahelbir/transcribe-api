use std::{pin::Pin, sync::Arc};

use bytes::Bytes;
use tokio::sync::{Semaphore, SemaphorePermit};

pub const LANGUAGE_DEFAULT: &str = "en";

#[derive(Clone)]
pub struct Language(String);

impl Language {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn parse_language(language: &str) -> Result<Language, &'static str> {
    let mut tags = language.split('-');
    let primary = tags.next().unwrap_or_default();
    if !(2..=3).contains(&primary.len())
        || !primary.bytes().all(|b| b.is_ascii_alphabetic())
        || language.len() > 35
        || !tags.all(|tag| {
            (2..=8).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_alphanumeric())
        })
    {
        return Err("Use a language code such as en or en-US.");
    }
    Ok(Language(language.to_owned()))
}

pub struct Recording {
    pub audio: Bytes,
    pub language: String,
    pub model: &'static str,
}

#[derive(Default)]
pub struct Transcript {
    pub text: String,
    pub word_parts: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationError {
    MissingAudio,
    InvalidAudio,
    InvalidModelLanguage(&'static str),
    TooLong,
    UnsupportedModel,
    RateLimited,
    Timeout,
    Unavailable,
    Authentication,
    Upstream,
}

pub trait Provider: Send + Sync + 'static {
    const ID: &'static str;
    const MODEL_DEFAULT: &'static str;
    const MODELS_ADDITIONAL: &'static [&'static str] = &[];

    fn transcribe(
        &self,
        recording: Recording,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send;
}

type TranscriptionFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Transcript, DictationError>> + Send + 'a>>;

trait Transcriber: Send + Sync {
    fn transcribe_boxed(&self, recording: Recording) -> TranscriptionFuture<'_>;
}

impl<P: Provider> Transcriber for P {
    fn transcribe_boxed(&self, recording: Recording) -> TranscriptionFuture<'_> {
        Box::pin(self.transcribe(recording))
    }
}

pub struct Model {
    pub id: &'static str,
    pub provider: &'static str,
    transcriber: Arc<dyn Transcriber>,
}

fn language_suffix<'a>(model_id: &str, selection: &'a str) -> Option<&'a str> {
    selection.strip_prefix(model_id)?.strip_prefix('-')
}

fn matches_model_with_language(selection: &str, model_id: &str) -> bool {
    language_suffix(model_id, selection).is_some_and(|code| parse_language(code).is_ok())
}

pub struct Dictation {
    models: Vec<Model>,
    language_default: Language,
    slots: Semaphore,
}

pub struct DictationSlot<'a> {
    dictation: &'a Dictation,
    _permit: SemaphorePermit<'a>,
}

impl Dictation {
    pub fn new<P: Provider>(provider: P) -> Result<Self, &'static str> {
        Self {
            models: Vec::new(),
            language_default: Language(LANGUAGE_DEFAULT.to_owned()),
            slots: Semaphore::new(2),
        }
        .with_provider(provider)
    }

    pub fn with_provider<P: Provider>(mut self, provider: P) -> Result<Self, &'static str> {
        if P::ID.is_empty() {
            return Err("A provider needs an ID.");
        }
        if self.models.iter().any(|model| model.provider == P::ID) {
            return Err("Duplicate provider ID.");
        }
        let provider = Arc::new(provider);
        for id in std::iter::once(P::MODEL_DEFAULT).chain(P::MODELS_ADDITIONAL.iter().copied()) {
            if id.is_empty() || id.trim() != id {
                return Err("Model IDs must be nonempty with no surrounding whitespace.");
            }
            for model in &self.models {
                if model.id == id {
                    return Err("Duplicate model ID.");
                }
                if matches_model_with_language(id, model.id)
                    || matches_model_with_language(model.id, id)
                {
                    return Err("Model ID conflicts with a language-qualified model.");
                }
            }
            if matches_model_with_language(P::ID, id)
                || self.models.iter().any(|model| {
                    matches_model_with_language(P::ID, model.id)
                        || matches_model_with_language(model.provider, id)
                })
            {
                return Err("Provider ID conflicts with a language-qualified model.");
            }
            self.models.push(Model {
                id,
                provider: P::ID,
                transcriber: provider.clone(),
            });
        }
        Ok(self)
    }

    pub fn with_language(mut self, language: Language) -> Self {
        self.language_default = language;
        self
    }

    pub fn models(&self) -> &[Model] {
        &self.models
    }

    fn select_model(
        &self,
        model_id: Option<&str>,
    ) -> Result<(&Model, Option<Language>), DictationError> {
        let model_default = self
            .models
            .first()
            .ok_or(DictationError::UnsupportedModel)?;
        let Some(id) = model_id.map(str::trim).filter(|id| !id.is_empty()) else {
            return Ok((model_default, None));
        };
        let Some((model, suffix)) = self
            .models
            .iter()
            .filter_map(|model| {
                if id == model.id {
                    Some((model, None))
                } else {
                    language_suffix(model.id, id).map(|suffix| (model, Some(suffix)))
                }
            })
            .max_by_key(|(model, _)| model.id.len())
        else {
            let model_preview: String = id.chars().take(128).collect();
            eprintln!(
                "Warning: Unknown model {model_preview:?}. Using default model {:?}.",
                model_default.id
            );
            return Ok((model_default, None));
        };
        let language = suffix
            .map(parse_language)
            .transpose()
            .map_err(DictationError::InvalidModelLanguage)?;
        Ok((model, language))
    }

    pub fn reserve(&self) -> Result<DictationSlot<'_>, DictationError> {
        let permit = self
            .slots
            .try_acquire()
            .map_err(|_| DictationError::RateLimited)?;
        Ok(DictationSlot {
            dictation: self,
            _permit: permit,
        })
    }
}

impl DictationSlot<'_> {
    pub async fn transcribe(
        self,
        audio: Bytes,
        model_id: Option<&str>,
        language: Option<Language>,
    ) -> Result<Transcript, DictationError> {
        let (model, model_language) = self.dictation.select_model(model_id)?;
        let language = language
            .or(model_language)
            .unwrap_or_else(|| self.dictation.language_default.clone());
        if audio.is_empty() {
            return Err(DictationError::MissingAudio);
        }
        let recording = Recording {
            audio,
            language: language.0,
            model: model.id,
        };
        model.transcriber.transcribe_boxed(recording).await
    }
}
