use super::*;
use futures_util::StreamExt;
use tokio::sync::mpsc;
use transcribe_core::{Provider, Recording, RecordingAudio, Transcript};

struct LateProvider(mpsc::Sender<mpsc::OwnedPermit<String>>);

impl Provider for LateProvider {
    const ID: &'static str = "late";
    const MODEL_DEFAULT: &'static str = "late-test";

    async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
        unreachable!()
    }

    async fn transcribe_with(
        &self,
        _: Recording,
        mode: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        let TranscriptionMode::Streaming(updates) = mode else {
            unreachable!()
        };
        let permit = updates.reserve_owned().await.unwrap();
        self.0.send(permit).await.unwrap();
        Ok(Transcript::default())
    }
}

#[tokio::test]
async fn ends_the_body_even_if_a_reserved_delta_arrives_after_done() {
    let (permits, mut reserved) = mpsc::channel(1);
    let dictation = Dictation::new(LateProvider(permits)).unwrap();
    let request = TranscriptionRequest {
        audio: RecordingAudio::Bytes("sample".into()),
        model: None,
        language: None,
        format: ResponseFormat::Json,
        stream: true,
        ignored: vec![],
    };
    let response = transcription_response(Arc::new(dictation), request)
        .await
        .unwrap();
    let mut body = response.into_body().into_data_stream();
    let done = body.next().await.unwrap().unwrap();
    assert_eq!(
        done,
        "data: {\"text\":\"\",\"type\":\"transcript.text.done\"}\n\n"
    );
    reserved.recv().await.unwrap().send("late".into());
    assert!(body.next().await.is_none());
}
