use super::*;
use std::sync::Mutex;

struct TimingProvider(Option<(f64, Vec<(f64, f64)>)>);

impl Provider for TimingProvider {
    const ID: &'static str = "test";
    const MODEL_DEFAULT: &'static str = "timed";

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        Ok(Transcript {
            text: "sample".into(),
            timing: self
                .0
                .as_ref()
                .map(|(duration, intervals)| TranscriptTiming {
                    language: recording.language.unwrap(),
                    duration: *duration,
                    segments: intervals
                        .iter()
                        .map(|&(start, end)| TranscriptSegment {
                            start,
                            end,
                            text: "sample".into(),
                        })
                        .collect(),
                }),
            ..Default::default()
        })
    }

    async fn transcribe_with(
        &self,
        recording: Recording,
        _: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        self.transcribe(recording).await
    }
}

#[tokio::test]
async fn rejects_missing_and_invalid_segment_times_from_any_provider() {
    for timing in [
        None,
        Some((1.0, vec![])),
        Some((f64::INFINITY, vec![(0.0, 1.0)])),
        Some((f64::NAN, vec![(0.0, 1.0)])),
        Some((1.0, vec![(f64::NAN, 1.0)])),
        Some((1.0, vec![(0.0, f64::NAN)])),
        Some((1.0, vec![(-0.1, 1.0)])),
        Some((1.0, vec![(0.0, 1.1)])),
        Some((1.0, vec![(0.5, 0.5)])),
        Some((1.0, vec![(0.6, 0.5)])),
        Some((1.0, vec![(0.0, 0.6), (0.5, 1.0)])),
    ] {
        let dictation = Dictation::new(TimingProvider(timing)).unwrap();
        let transcript = dictation
            .transcribe_with(
                "sample".into(),
                Some("timed"),
                None,
                TranscriptionMode::Segments,
            )
            .await;
        assert_eq!(transcript.err(), Some(DictationError::Upstream));
    }
}

#[tokio::test]
async fn keeps_a_ready_provider_response_when_the_reader_closes() {
    let dictation = Dictation::new(TimingProvider(Some((1.0, vec![(0.0, 1.0)])))).unwrap();
    let (updates, reader) = mpsc::channel(1);
    drop(reader);
    let transcript = dictation
        .transcribe_with(
            "sample".into(),
            Some("timed"),
            None,
            TranscriptionMode::StreamingSegments(updates),
        )
        .await
        .unwrap();
    assert_eq!(transcript.text, "sample");
}

#[tokio::test]
async fn cancels_direct_calls_to_default_bytes_and_file_handlers() {
    struct DefaultProvider;

    impl Provider for DefaultProvider {
        const ID: &'static str = "default";
        const MODEL_DEFAULT: &'static str = "waiting";

        async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
            std::future::pending().await
        }
    }

    fn recording<T>(audio: T) -> Recording<T> {
        Recording {
            audio,
            model: DefaultProvider::MODEL_DEFAULT.into(),
            language: Some("en".into()),
        }
    }

    for file in [false, true] {
        let (updates, reader) = mpsc::channel(1);
        let mode = TranscriptionMode::Streaming(updates);
        let work = async {
            if file {
                DefaultProvider
                    .transcribe_file(recording(tempfile::tempfile().unwrap()), mode)
                    .await
            } else {
                DefaultProvider
                    .transcribe_with(recording("sample".into()), mode)
                    .await
            }
        };
        assert_cancels_on_disconnect(work, reader).await;
    }
}

struct PendingProvider;

impl Provider for PendingProvider {
    const ID: &'static str = "pending";
    const MODEL_DEFAULT: &'static str = "waiting";

    async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
        unreachable!()
    }

    async fn transcribe_with(
        &self,
        _: Recording,
        _: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        std::future::pending().await
    }

    async fn transcribe_file(
        &self,
        _: Recording<File>,
        _: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn cancels_custom_bytes_and_file_handlers_even_if_they_ignore_disconnects() {
    let dictation = Dictation::new(PendingProvider).unwrap();
    for audio in [
        RecordingAudio::Bytes("sample".into()),
        RecordingAudio::File(tempfile::tempfile().unwrap()),
    ] {
        let (updates, reader) = mpsc::channel(1);
        let work =
            dictation.transcribe_audio(audio, None, None, TranscriptionMode::Streaming(updates));
        assert_cancels_on_disconnect(work, reader).await;
    }
}

async fn assert_cancels_on_disconnect(
    work: impl Future<Output = Result<Transcript, DictationError>>,
    reader: mpsc::Receiver<String>,
) {
    tokio::pin!(work);
    tokio::select! {
        biased;
        _ = &mut work => panic!("Expected pending transcription"),
        _ = std::future::ready(()) => drop(reader),
    }
    tokio::select! {
        biased;
        transcript = work => assert_eq!(transcript.err(), Some(DictationError::Unavailable)),
        _ = std::future::ready(()) => panic!("Provider kept running"),
    }
}

#[test]
fn rejects_a_slow_refresh_after_a_newer_catalog_was_published() {
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    struct PausedProvider(Arc<Barrier>, AtomicUsize);

    impl Provider for PausedProvider {
        const ID: &'static str = "paused";

        fn model_ids(&self) -> Vec<String> {
            let generation = self.1.fetch_add(1, Ordering::SeqCst);
            if generation == 1 {
                self.0.wait();
                self.0.wait();
            }
            vec![format!("version-{generation}")]
        }

        async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
            unreachable!()
        }
    }

    let barrier = Arc::new(Barrier::new(2));
    let dictation = Dictation::new(PausedProvider(barrier.clone(), AtomicUsize::new(0))).unwrap();
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| dictation.refresh_models());
        barrier.wait();
        let fast = dictation.refresh_models();
        barrier.wait();
        fast.unwrap();
        assert!(slow.join().unwrap().is_err());
        assert_eq!(dictation.models()[0].id, "version-2");
    });
}

struct LocalProvider(Arc<Mutex<Vec<String>>>);

impl Provider for LocalProvider {
    const ID: &'static str = "local";

    fn model_ids(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        Ok(Transcript {
            text: format!("{} {}", recording.model, recording.language.unwrap()),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn refreshes_owned_models_and_the_default_only_after_validation() {
    let ids = Arc::new(Mutex::new(vec!["alpha".into(), "beta".into()]));
    let dictation = Dictation::new(LocalProvider(ids.clone()))
        .unwrap()
        .with_provider(PendingProvider)
        .unwrap();
    for invalid in [
        vec![],
        vec![" ".into()],
        vec!["waiting".into()],
        vec!["first".into(), "first".into()],
        vec!["first".into(), "first-tr".into()],
    ] {
        *ids.lock().unwrap() = invalid;
        assert!(dictation.refresh_models().is_err());
        assert_eq!(dictation.models()[0].id, "alpha");
    }
    *ids.lock().unwrap() = vec!["gamma".into(), "delta".into()];
    assert_eq!(dictation.models()[1].id, "beta");
    dictation.refresh_models().unwrap();
    assert_eq!(dictation.models().len(), 3);
    assert_eq!(dictation.models()[1].id, "delta");
    assert_eq!(dictation.models()[2].id, "waiting");
    for (selection, expected) in [(None, "gamma en"), (Some("delta-tr"), "delta tr")] {
        let transcript = dictation
            .transcribe("sample".into(), selection, None)
            .await
            .unwrap();
        assert_eq!(transcript.text, expected);
    }
}
