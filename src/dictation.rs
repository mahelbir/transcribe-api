use std::{fs::File, pin::Pin, sync::Arc};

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

pub(crate) enum RecordingAudio {
    Bytes(Bytes),
    File(File),
}

pub struct Recording<Audio = Bytes> {
    pub audio: Audio,
    pub language: String,
    pub model: &'static str,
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
}

pub(crate) async fn while_connected<T>(
    updates: Option<&mpsc::Sender<String>>,
    work: impl Future<Output = Result<T, DictationError>>,
) -> Result<T, DictationError> {
    let Some(updates) = updates else {
        return work.await;
    };
    tokio::select! {
        biased;
        _ = updates.closed() => Err(DictationError::Unavailable),
        outcome = work => outcome,
    }
}

pub trait Provider: Send + Sync + 'static {
    const ID: &'static str;
    const MODEL_DEFAULT: &'static str;
    const MODELS_ADDITIONAL: &'static [&'static str] = &[];

    fn transcribe(
        &self,
        recording: Recording,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send;

    fn transcribe_file(
        &self,
        recording: Recording<File>,
        mode: TranscriptionMode,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send {
        async move {
            let updates = match &mode {
                TranscriptionMode::Streaming(updates) => Some(updates),
                _ => None,
            };
            let mut file = tokio::fs::File::from_std(recording.audio);
            let mut audio = Vec::new();
            while_connected(updates, async {
                file.read_to_end(&mut audio)
                    .await
                    .map_err(|_| DictationError::Unavailable)
            })
            .await?;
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
        }
    }

    fn transcribe_with(
        &self,
        recording: Recording,
        mode: TranscriptionMode,
    ) -> impl Future<Output = Result<Transcript, DictationError>> + Send {
        async move {
            let updates = match &mode {
                TranscriptionMode::Standard => None,
                TranscriptionMode::Segments => return Err(DictationError::UnsupportedMode),
                TranscriptionMode::Streaming(updates) => Some(updates),
            };
            let transcript =
                while_connected(updates, async { self.transcribe(recording).await }).await?;
            if let Some(updates) = updates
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
    fn transcribe_boxed(
        &self,
        recording: Recording<RecordingAudio>,
        mode: TranscriptionMode,
    ) -> TranscriptionFuture<'_>;
}

impl<P: Provider> Transcriber for P {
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
}

impl Dictation {
    pub fn new<P: Provider>(provider: P) -> Result<Self, &'static str> {
        Self {
            models: Vec::new(),
            language_default: Language(LANGUAGE_DEFAULT.to_owned()),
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
        mode: &TranscriptionMode,
    ) -> Result<(&Model, Option<Language>), DictationError> {
        let id = model_id.unwrap_or_default().trim();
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
            if matches!(mode, TranscriptionMode::Segments) {
                return Err(DictationError::UnsupportedMode);
            }
            let model_default = self
                .models
                .first()
                .ok_or(DictationError::UnsupportedModel)?;
            if !id.is_empty() {
                let model_preview: String = id.chars().take(128).collect();
                eprintln!(
                    "Warning: Unknown model {model_preview:?}. Using default model {:?}.",
                    model_default.id
                );
            }
            return Ok((model_default, None));
        };
        let language = suffix
            .map(parse_language)
            .transpose()
            .map_err(DictationError::InvalidModelLanguage)?;
        Ok((model, language))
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

    pub(crate) async fn transcribe_audio(
        &self,
        audio: RecordingAudio,
        model_id: Option<&str>,
        language: Option<Language>,
        mode: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        let (model, model_language) = self.select_model(model_id, &mode)?;
        let language = language
            .or(model_language)
            .unwrap_or_else(|| self.language_default.clone());
        if matches!(&audio, RecordingAudio::Bytes(bytes) if bytes.is_empty()) {
            return Err(DictationError::MissingAudio);
        }
        let recording = Recording {
            audio,
            language: language.0,
            model: model.id,
        };
        model.transcriber.transcribe_boxed(recording, mode).await
    }
}
