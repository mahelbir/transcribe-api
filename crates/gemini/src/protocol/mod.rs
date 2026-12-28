use std::time::Duration;

use base64::prelude::*;
use prost::{
    Message,
    bytes::{Buf, BytesMut},
    encoding::{bytes, float, uint32},
};
use serde_json::Value;

use transcribe_audio::{OPUS_FRAME_DURATION, SAMPLE_RATE};
use transcribe_core::{DictationError as Failure, Transcript, TranscriptSegment};

#[cfg(test)]
mod tests;

pub const FINISH: &str = "GAE=";

fn field(tag: u32, payload: &[u8]) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(payload.len() + 10);
    bytes::encode(tag, &payload.to_vec(), &mut encoded);
    encoded
}

pub fn settings(recognizer: &str, language: Option<&str>) -> String {
    let mut request = field(1, recognizer.as_bytes());
    uint32::encode(2, &0, &mut request);
    let mut speech = Vec::new();
    if let Some(language) = language {
        let locale = field(2, &field(1, language.as_bytes()));
        bytes::encode(293000, &locale, &mut request);
        speech = field(1, &field(10, language.as_bytes()));
    }

    let mut audio = Vec::new();
    float::encode(2, &(SAMPLE_RATE as f32), &mut audio);
    uint32::encode(3, &11, &mut audio);
    uint32::encode(4, &1, &mut audio);
    bytes::encode(293100, &audio, &mut request);

    let mut client = field(2, b"bard-web-frontend");
    client.extend(field(8, b"Web"));
    bytes::encode(294000, &client, &mut request);

    for tag in [5, 40, 41, 52] {
        uint32::encode(tag, &1, &mut speech);
    }
    bytes::encode(294500, &speech, &mut request);
    BASE64_STANDARD.encode(request)
}

pub fn audio_chunk(audio: &[u8]) -> String {
    BASE64_STANDARD.encode(field(293101, &field(1, audio)))
}

#[derive(Message)]
struct SpeechReply {
    #[prost(uint32, tag = "1")]
    state: u32,
    #[prost(message, repeated, tag = "1253625")]
    events: Vec<SpeechEvent>,
}

#[derive(Message)]
struct SpeechEvent {
    #[prost(message, repeated, tag = "1")]
    utterances: Vec<Utterance>,
}

#[derive(Message)]
struct Utterance {
    #[prost(message, repeated, tag = "3")]
    segments: Vec<Segment>,
}

#[derive(Message)]
struct Segment {
    #[prost(uint64, optional, tag = "1")]
    start_micros: Option<u64>,
    #[prost(uint64, optional, tag = "2")]
    end_micros: Option<u64>,
    #[prost(message, repeated, tag = "3")]
    spans: Vec<Span>,
}

#[derive(Message)]
struct Span {
    #[prost(string, tag = "1")]
    text: String,
    #[prost(string, tag = "12")]
    word_parts: String,
}

pub fn append_reply(
    transcript: &mut Transcript,
    payload: &str,
    clip: &std::ops::Range<f64>,
) -> Result<(), Failure> {
    let message = BASE64_STANDARD
        .decode(payload)
        .map_err(|_| Failure::Upstream)?;
    let reply = SpeechReply::decode(&*message).map_err(|_| Failure::Upstream)?;
    if reply.state >= 2 {
        return Err(Failure::Upstream);
    }
    let segments = reply
        .events
        .into_iter()
        .flat_map(|event| event.utterances)
        .flat_map(|utterance| utterance.segments);
    let mut phrase = String::new();
    for segment in segments {
        let offset = phrase.len();
        for span in segment.spans {
            phrase.push_str(&span.text);
            if let Some(word_parts) = &mut transcript.word_parts {
                word_parts.extend(span.word_parts.split_whitespace().map(str::to_owned));
            }
        }
        let text = phrase[offset..].trim();
        if let Some(timing) = &mut transcript.timing
            && !text.is_empty()
        {
            let clip_start = Duration::from_secs_f64(clip.start);
            let clip_end = Duration::from_secs_f64(clip.end);
            let start =
                clip_start + Duration::from_micros(segment.start_micros.ok_or(Failure::Upstream)?);
            let end =
                clip_start + Duration::from_micros(segment.end_micros.ok_or(Failure::Upstream)?);
            if start >= end.min(clip_end)
                || end > clip_end + OPUS_FRAME_DURATION
                || timing
                    .segments
                    .last()
                    .is_some_and(|last| start < Duration::from_secs_f64(last.end))
            {
                return Err(Failure::Upstream);
            }
            timing.segments.push(TranscriptSegment {
                start: start.as_secs_f64(),
                end: end.as_secs_f64().min(clip.end),
                text: text.to_owned(),
            });
        }
    }
    let phrase = phrase.trim();
    if !phrase.is_empty() {
        if !transcript.text.is_empty() {
            transcript.text.push(' ');
        }
        transcript.text.push_str(phrase);
    }
    Ok(())
}

#[derive(Default)]
pub struct Frames(BytesMut);

impl Frames {
    pub fn feed(&mut self, chunk: &[u8]) {
        self.0.extend_from_slice(chunk);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn read(&mut self) -> Result<Option<Value>, Failure> {
        let Some(end) = self.0.iter().take(32).position(|&b| b == b'\n') else {
            return if self.0.len() >= 32 {
                Err(Failure::Upstream)
            } else {
                Ok(None)
            };
        };
        let size = std::str::from_utf8(&self.0[..end])
            .ok()
            .and_then(|line| line.trim().parse::<usize>().ok())
            .filter(|size| (1..=4_194_304).contains(size))
            .ok_or(Failure::Upstream)?;
        if self.0.len() < end + 1 + size {
            return Ok(None);
        }
        self.0.advance(end + 1);
        let frame =
            serde_json::from_slice(&self.0.split_to(size)).map_err(|_| Failure::Upstream)?;
        Ok(Some(frame))
    }
}
