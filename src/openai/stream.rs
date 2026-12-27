use std::sync::Arc;

use axum::response::{IntoResponse, Response, Sse, sse::Event};
use futures_util::{StreamExt, stream};
use serde_json::json;
use tokio::sync::mpsc;

use super::{Failure, TranscriptionRequest};
use crate::dictation::{Dictation, DictationError, TranscriptionMode};

pub(super) async fn transcribe(
    dictation: Arc<Dictation>,
    request: TranscriptionRequest,
) -> Result<Response, Failure> {
    let (updates, receiver) = mpsc::channel(8);
    let task = tokio::spawn(async move {
        dictation
            .transcribe_audio(
                request.audio,
                request.model.as_deref(),
                request.language,
                TranscriptionMode::Streaming(updates),
            )
            .await
    });
    let deltas = stream::unfold(receiver, |mut receiver| async move {
        let delta = receiver.recv().await?;
        Some((
            Ok(json!({"type":"transcript.text.delta","delta":delta})),
            receiver,
        ))
    });
    let completion = stream::once(async move {
        let transcript = task.await.map_err(|_| DictationError::Upstream)??;
        Ok::<_, Failure>(json!({"type":"transcript.text.done","text":transcript.text}))
    });
    let mut events = Box::pin(deltas.chain(completion));
    let first = events.next().await.ok_or(DictationError::Upstream)??;
    let body = stream::iter([Ok(first)])
        .chain(events)
        .map(|event| Event::default().json_data(event.unwrap_or_else(Failure::body)));
    Ok(Sse::new(body).into_response())
}
