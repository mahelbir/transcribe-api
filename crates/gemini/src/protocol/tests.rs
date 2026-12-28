use super::*;

#[test]
fn keeps_the_finals_in_order_with_their_word_parts() {
    let mut transcript = Transcript {
        word_parts: Some(Vec::new()),
        ..Transcript::default()
    };
    for payload in [
        "yo/kBCUKIxohGh8KC0ZpcnN0IHBhcnQuYhDiloFmaXJzdCDiloFwYXJ0",
        "yo/kBCMKIRofGh0KCkxhc3QgcGFydC5iD+KWgWxhc3Qg4paBcGFydA==",
    ] {
        append_reply(&mut transcript, payload, &(0.0..4.0)).unwrap();
    }
    assert_eq!(transcript.text, "First part. Last part.");
    assert_eq!(
        transcript.word_parts.unwrap(),
        ["▁first", "▁part", "▁last", "▁part"]
    );
}

fn timed_transcript(duration: f64) -> Transcript {
    Transcript {
        timing: Some(transcribe_core::TranscriptTiming {
            language: "tr".to_owned(),
            duration,
            segments: Vec::new(),
        }),
        ..Transcript::default()
    }
}

#[test]
fn bounds_opus_rounding_at_the_recording_end() {
    for payload in [
        "yo/kBBAKDhoMCAAQv8r2ARoDCgF4",
        "yo/kBBAKDhoMCAAQwMr2ARoDCgF4",
    ] {
        let mut timed = timed_transcript(4.02);
        append_reply(&mut timed, payload, &(0.0..4.02)).unwrap();
        assert_eq!(timed.timing.unwrap().segments[0].end, 4.02);
    }
    let mut timed = timed_transcript(4.02);
    let outside = "yo/kBBAKDhoMCAAQwcr2ARoDCgF4";
    assert_eq!(
        append_reply(&mut timed, outside, &(0.0..4.02)),
        Err(Failure::Upstream)
    );
}

#[test]
fn preserves_exact_segment_end_after_a_pcm_split() {
    let mut timed = timed_transcript(181.0);
    let payload = "yo/kBBAKDhoMCAAQoK71ARoDCgF4";
    append_reply(&mut timed, payload, &(175.025..181.0)).unwrap();
    assert_eq!(timed.timing.unwrap().segments[0].end, 179.045);
}

#[test]
fn rejects_overlapping_segments() {
    let mut timed = timed_transcript(1.0);
    let payload = "yo/kBBQKEhoQCAAQsK4VGggKBkJ1Z8O8bg==";
    append_reply(&mut timed, payload, &(0.0..1.0)).unwrap();
    assert_eq!(
        append_reply(&mut timed, payload, &(0.0..1.0)),
        Err(Failure::Upstream)
    );
}

#[test]
fn rejects_missing_reversed_or_out_of_clip_times_only_for_segments() {
    for payload in [
        "yo/kBA0KCxoJELDjLRoDCgF4",
        "yo/kBA0KCxoJCIC1GBoDCgF4",
        "yo/kBBEKDxoNCIDqMBCgwh4aAwoBeA==",
        "yo/kBA0KCxoJCAAQABoDCgF4",
        "yo/kBA8KDRoLCAAQgIl6GgMKAXg=",
    ] {
        let mut standard = Transcript::default();
        append_reply(&mut standard, payload, &(0.0..1.0)).unwrap();
        assert!(!standard.text.is_empty());
        let mut timed = timed_transcript(1.0);
        assert_eq!(
            append_reply(&mut timed, payload, &(0.0..1.0)),
            Err(Failure::Upstream),
            "{payload}"
        );
    }
}

#[test]
fn omits_both_language_fields_when_no_hint_is_given() {
    assert_eq!(
        settings("beyond-a2a-recognizer", None),
        "ChViZXlvbmQtYTJhLXJlY29nbml6ZXIQAOKOjwEJFQAAekYYCyABgsePARgSEWJhcmQtd2ViLWZyb250ZW5kQgNXZWKi5o8BCygBwAIByAIBoAMB"
    );
}

#[test]
fn matches_the_english_request_and_audio_envelope() {
    assert_eq!(
        settings("beyond-a2a-recognizer", Some("en")),
        "ChViZXlvbmQtYTJhLXJlY29nbml6ZXIQAMKIjwEGEgQKAmVu4o6PAQkVAAB6RhgLIAGCx48BGBIRYmFyZC13ZWItZnJvbnRlbmRCA1dlYqLmjwERCgRSAmVuKAHAAgHIAgGgAwE="
    );
    assert_eq!(audio_chunk(b"audio"), "6o6PAQcKBWF1ZGlv");
}

#[test]
fn extracts_only_final_text_and_rejects_broken_messages() {
    let reply = "KALKj+QEdgp0CAEaNwgAEODe0AEaLgosVGhlIHF1aWNrIGJyb3duIGZveCBqdW1wcyBvdmVyIHRoZSBsYXp5IGRvZy4qNwgAEODe0AEaLgosVGhlIHF1aWNrIGJyb3duIGZveCBqdW1wcyBvdmVyIHRoZSBsYXp5IGRvZy4=";
    let mut transcript = Transcript::default();
    append_reply(&mut transcript, "KAHKj+QEDhIMCAMQ4N7QARjg3tAB", &(0.0..4.0)).unwrap();
    assert_eq!(transcript.text, "");
    append_reply(&mut transcript, reply, &(0.0..4.0)).unwrap();
    assert_eq!(
        transcript.text,
        "The quick brown fox jumps over the lazy dog."
    );
    assert!(append_reply(&mut transcript, "CAI=", &(0.0..4.0)).is_err());
    assert!(append_reply(&mut transcript, "not a message", &(0.0..4.0)).is_err());
}

#[test]
fn frames_can_be_split_or_combined_in_transport() {
    let mut stream = Frames::default();
    stream.feed(b"14\n[[1,[\"no");
    assert!(stream.read().unwrap().is_none());
    stream.feed(b"op\"]]]15\n[[2,[\"close\"]]]");
    assert_eq!(stream.read().unwrap().unwrap()[0][1][0], "noop");
    assert_eq!(stream.read().unwrap().unwrap()[0][1][0], "close");
    stream.feed(b"9999999999999999\n");
    assert!(stream.read().is_err());
}
