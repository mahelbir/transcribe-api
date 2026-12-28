pub mod recording;

#[cfg(test)]
mod tests;

use std::{
    fs::File,
    pin::Pin,
    sync::{Arc, RwLock},
};

use bytes::Bytes;
use tokio::{io::AsyncReadExt, sync::mpsc};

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

pub enum RecordingAudio {
    Bytes(Bytes),
    File(File),
}

pub struct Recording<Audio = Bytes> {
    pub audio: Audio,
    pub language: Option<String>,
    pub model: String,
}

#[derive(Default)]
pub struct Transcript {
    pub text: String,
    pub word_parts: Option<Vec<String>>,
    pub timing: Option<TranscriptTiming>,
}

pub struct TranscriptTiming {
    pub duration: f64,
    pub language: String,
    pub segments: Vec<TranscriptSegment>,
}

pub struct TranscriptSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

impl Transcript {
    fn validate_timing(&self, required: bool) -> Result<(), DictationError> {
        if required
            && !self.text.is_empty()
            && self
                .timing
                .as_ref()
                .is_none_or(|timing| timing.segments.is_empty())
        {
            return Err(DictationError::Upstream);
        }
        let Some(timing) = &self.timing else {
            return Ok(());
        };
        if !timing.duration.is_finite() || timing.duration < 0.0 {
            return Err(DictationError::Upstream);
        }
        let mut previous_end = 0.0;
        for segment in &timing.segments {
            if !(previous_end <= segment.start
                && segment.start < segment.end
                && segment.end <= timing.duration)
            {
                return Err(DictationError::Upstream);
            }
            previous_end = segment.end;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationError {
    MissingAudio,
    InvalidAudio,
    InvalidModelLanguage(&'static str),
    UnsupportedModel,
    UnsupportedMode,
    RateLimited,
    Timeout,
    Unavailable,
    Authentication,
    Upstream,
}

pub enum TranscriptionMode {
    Standard,
    Streaming(mpsc::Sender<String>),
    Segments,
    StreamingSegments(mpsc::Sender<String>),
}

impl TranscriptionMode {
    pub fn updates(&self) -> Option<&mpsc::Sender<String>> {
        match self {
            Self::Streaming(updates) | Self::StreamingSegments(updates) => Some(updates),
            Self::Standard | Self::Segments => None,
        }
    }

    pub fn requires_segments(&self) -> bool {
        matches!(self, Self::Segments | Self::StreamingSegments(_))
    }
}

pub async fn while_connected<T>(
    updates: Option<&mpsc::Sender<String>>,
    work: impl Future<Output = Result<T, DictationError>>,
) -> Result<T, DictationError> {
    let Some(updates) = updates else {
        return work.await;
    };
    tokio::select! {
        biased;
        outcome = work => outcome,
        _ = updates.closed() => Err(DictationError::Unavailable),
    }
}

pub trait Provider: Send + Sync + 'static {
    const ID: &'static str;
    const MODEL_DEFAULT: &'static str = "";
    const MODELS_ADDITIONAL: &'static [&'static str] = &[];
    const MODELS_LANGUAGE_AUTOMATIC: &'static [&'static str] = &[];

    fn model_ids(&self) -> Vec<String> {
        std::iter::once(Self::MODEL_DEFAULT)
            .chain(Self::MODELS_ADDITIONAL.iter().copied())
            .map(str::to_owned)
            .collect()
    }

    fn transcribe(
        &self,
        recording: Recording,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send;

    fn transcribe_file(
        &self,
        recording: Recording<File>,
        mode: TranscriptionMode,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send {
        let updates = mode.updates().cloned();
        let work = async move {
            let mut file = tokio::fs::File::from_std(recording.audio);
            let mut audio = Vec::new();
            file.read_to_end(&mut audio)
                .await
                .map_err(|_| DictationError::Unavailable)?;
            drop(file);
            self.transcribe_with(
                Recording {
                    audio: audio.into(),
                    language: recording.language,
                    model: recording.model,
                },
                mode,
            )
            .await
        };
        async move { while_connected(updates.as_ref(), work).await }
    }

    fn transcribe_with(
        &self,
        recording: Recording,
        mode: TranscriptionMode,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send {
        async move {
            if mode.requires_segments() {
                return Err(DictationError::UnsupportedMode);
            }
            let transcript = while_connected(mode.updates(), self.transcribe(recording)).await?;
            if let Some(updates) = mode.updates()
                && !transcript.text.is_empty()
            {
                updates
                    .send(transcript.text.clone())
                    .await
                    .map_err(|_| DictationError::Unavailable)?;
            }
            Ok(transcript)
        }
    }
}

type TranscriptionFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Transcript, DictationError>> + Send + 'a>>;

trait Transcriber: Send + Sync {
    fn model_ids(&self) -> Vec<String>;
    fn detects_language(&self, model: &str) -> bool;

    fn transcribe_boxed(
        &self,
        recording: Recording<RecordingAudio>,
        mode: TranscriptionMode,
    ) -> TranscriptionFuture<'_>;
}

impl<P: Provider> Transcriber for P {
    fn model_ids(&self) -> Vec<String> {
        Provider::model_ids(self)
    }

    fn detects_language(&self, model: &str) -> bool {
        P::MODELS_LANGUAGE_AUTOMATIC.contains(&model)
    }

    fn transcribe_boxed(
        &self,
        recording: Recording<RecordingAudio>,
        mode: TranscriptionMode,
    ) -> TranscriptionFuture<'_> {
        let Recording {
            audio,
            language,
            model,
        } = recording;
        match audio {
            RecordingAudio::Bytes(audio) => Box::pin(self.transcribe_with(
                Recording {
                    audio,
                    language,
                    model,
                },
                mode,
            )),
            RecordingAudio::File(audio) => Box::pin(self.transcribe_file(
                Recording {
                    audio,
                    language,
                    model,
                },
                mode,
            )),
        }
    }
}

#[derive(Clone)]
pub struct Model {
    pub id: String,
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
    models: RwLock<Arc<[Model]>>,
    language_default: Language,
}

impl Dictation {
    pub fn new<P: Provider>(provider: P) -> Result<Self, &'static str> {
        Self {
            models: RwLock::default(),
            language_default: Language(LANGUAGE_DEFAULT.to_owned()),
        }
        .with_provider(provider)
    }

    pub fn with_provider<P: Provider>(self, provider: P) -> Result<Self, &'static str> {
        let mut models = self.models().to_vec();
        Self::register_models(&mut models, P::ID, Arc::new(provider))?;
        Ok(Self {
            models: RwLock::new(models.into()),
            ..self
        })
    }

    pub fn refresh_models(&self) -> Result<(), &'static str> {
        let snapshot = self.models();
        let mut models = Vec::new();
        for group in snapshot.chunk_by(|a, b| a.provider == b.provider) {
            let first = &group[0];
            Self::register_models(&mut models, first.provider, first.transcriber.clone())?;
        }
        let mut current = self.models.write().unwrap();
        if !Arc::ptr_eq(&current, &snapshot) {
            return Err("Another refresh already updated the model list.");
        }
        *current = models.into();
        Ok(())
    }

    fn register_models(
        models: &mut Vec<Model>,
        provider: &'static str,
        transcriber: Arc<dyn Transcriber>,
    ) -> Result<(), &'static str> {
        if provider.is_empty() {
            return Err("A provider needs an ID.");
        }
        if models.iter().any(|model| model.provider == provider) {
            return Err("Duplicate provider ID.");
        }
        let ids = transcriber.model_ids();
        if ids.is_empty() {
            return Err("A provider needs a default model.");
        }
        for id in ids {
            if id.is_empty() || id.trim() != id {
                return Err("Model IDs must be nonempty with no surrounding whitespace.");
            }
            for model in models.iter() {
                if model.id == id {
                    return Err("Duplicate model ID.");
                }
                if matches_model_with_language(&id, &model.id)
                    || matches_model_with_language(&model.id, &id)
                {
                    return Err("Model ID conflicts with a language-qualified model.");
                }
            }
            if matches_model_with_language(provider, &id)
                || models.iter().any(|model| {
                    matches_model_with_language(provider, &model.id)
                        || matches_model_with_language(model.provider, &id)
                })
            {
                return Err("Provider ID conflicts with a language-qualified model.");
            }
            models.push(Model {
                id,
                provider,
                transcriber: transcriber.clone(),
            });
        }
        Ok(())
    }

    pub fn with_language(mut self, language: Language) -> Self {
        self.language_default = language;
        self
    }

    pub fn models(&self) -> Arc<[Model]> {
        self.models.read().unwrap().clone()
    }

    fn select_model(
        &self,
        model_id: Option<&str>,
        mode: &TranscriptionMode,
    ) -> Result<(Model, Option<Language>), DictationError> {
        let id = model_id.unwrap_or_default().trim();
        let models = self.models();
        let Some((model, suffix)) = models
            .iter()
            .filter_map(|model| {
                if id == model.id {
                    Some((model, None))
                } else {
                    language_suffix(&model.id, id).map(|suffix| (model, Some(suffix)))
                }
            })
            .max_by_key(|(model, _)| model.id.len())
        else {
            if mode.requires_segments() {
                return Err(DictationError::UnsupportedMode);
            }
            let model_default = models.first().ok_or(DictationError::UnsupportedModel)?;
            if !id.is_empty() {
                let model_preview: String = id.chars().take(128).collect();
                eprintln!(
                    "Warning: Unknown model {model_preview:?}. Using default model {:?}.",
                    model_default.id
                );
            }
            return Ok((model_default.clone(), None));
        };
        let language = suffix
            .map(parse_language)
            .transpose()
            .map_err(DictationError::InvalidModelLanguage)?;
        Ok((model.clone(), language))
    }

    pub async fn transcribe(
        &self,
        audio: Bytes,
        model_id: Option<&str>,
        language: Option<Language>,
    ) -> Result<Transcript, DictationError> {
        self.transcribe_with(audio, model_id, language, TranscriptionMode::Standard)
            .await
    }

    pub async fn transcribe_with(
        &self,
        audio: Bytes,
        model_id: Option<&str>,
        language: Option<Language>,
        mode: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        self.transcribe_audio(RecordingAudio::Bytes(audio), model_id, language, mode)
            .await
    }

    pub async fn transcribe_audio(
        &self,
        audio: RecordingAudio,
        model_id: Option<&str>,
        language: Option<Language>,
        mode: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        let (model, model_language) = self.select_model(model_id, &mode)?;
        let language = language.or(model_language).or_else(|| {
            (!model.transcriber.detects_language(&model.id)).then(|| self.language_default.clone())
        });
        if matches!(&audio, RecordingAudio::Bytes(bytes) if bytes.is_empty()) {
            return Err(DictationError::MissingAudio);
        }
        let recording = Recording {
            audio,
            language: language.map(|language| language.0),
            model: model.id,
        };
        let updates = mode.updates().cloned();
        let required = mode.requires_segments();
        let work = model.transcriber.transcribe_boxed(recording, mode);
        let transcript = while_connected(updates.as_ref(), work).await?;
        transcript.validate_timing(required)?;
        Ok(transcript)
    }
}
