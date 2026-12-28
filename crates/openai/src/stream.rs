use std::sync::Arc;

use axum::response::{IntoResponse, Response, Sse, sse::Event};
use futures_util::{StreamExt, stream};
use serde_json::json;
use tokio::sync::mpsc;

use super::{Failure, TranscriptionRequest};
use transcribe_core::{Dictation, DictationError, TranscriptionMode};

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
    let mut events = Box::pin(stream::unfold(
        (receiver, Some(task), None),
        |(mut receiver, mut task, mut completion)| async move {
            if let Some(pending) = task.as_mut() {
                tokio::select! {
                    biased;
                    outcome = pending => {
                        receiver.close();
                        task = None;
                        completion = Some(outcome);
                    }
                    Some(delta) = receiver.recv() => {
                        return Some((Ok(delta_event(delta)), (receiver, task, completion)));
                    }
                }
            }
            completion.as_ref()?;
            let event = match receiver.try_recv() {
                Ok(delta) => Ok(delta_event(delta)),
                Err(_) => completion
                    .take()?
                    .map_err(|_| DictationError::Upstream)
                    .and_then(|transcript| transcript)
                    .map(|transcript| json!({"type":"transcript.text.done","text":transcript.text}))
                    .map_err(|error| match error {
                        DictationError::UnsupportedMode => {
                            Failure::invalid("model", "Choose a model that supports streaming.")
                        }
                        _ => Failure::from(error),
                    }),
            };
            Some((event, (receiver, task, completion)))
        },
    ));
    let first = events.next().await.ok_or(DictationError::Upstream)??;
    let body = stream::iter([Ok(first)])
        .chain(events)
        .map(|event| Event::default().json_data(event.unwrap_or_else(Failure::body)));
    Ok(Sse::new(body).into_response())
}

fn delta_event(delta: String) -> serde_json::Value {
    json!({"type":"transcript.text.delta","delta":delta})
}
