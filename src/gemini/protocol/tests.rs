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
        append_reply(&mut transcript, payload).unwrap();
    }
    assert_eq!(transcript.text, "First part. Last part.");
    assert_eq!(
        transcript.word_parts.unwrap(),
        ["▁first", "▁part", "▁last", "▁part"]
    );
}

#[test]
fn matches_the_english_request_and_audio_envelope() {
    assert_eq!(
        settings("beyond-a2a-recognizer", "en"),
        "ChViZXlvbmQtYTJhLXJlY29nbml6ZXIQAMKIjwEGEgQKAmVu4o6PAQkVAAB6RhgLIAGCx48BGBIRYmFyZC13ZWItZnJvbnRlbmRCA1dlYqLmjwERCgRSAmVuKAHAAgHIAgGgAwE="
    );
    assert_eq!(audio_chunk(b"audio"), "6o6PAQcKBWF1ZGlv");
}

#[test]
fn extracts_only_final_text_and_rejects_broken_messages() {
    let reply = "KALKj+QEdgp0CAEaNwgAEODe0AEaLgosVGhlIHF1aWNrIGJyb3duIGZveCBqdW1wcyBvdmVyIHRoZSBsYXp5IGRvZy4qNwgAEODe0AEaLgosVGhlIHF1aWNrIGJyb3duIGZveCBqdW1wcyBvdmVyIHRoZSBsYXp5IGRvZy4=";
    let mut transcript = Transcript::default();
    append_reply(&mut transcript, "KAHKj+QEDhIMCAMQ4N7QARjg3tAB").unwrap();
    assert_eq!(transcript.text, "");
    append_reply(&mut transcript, reply).unwrap();
    assert_eq!(
        transcript.text,
        "The quick brown fox jumps over the lazy dog."
    );
    assert!(append_reply(&mut transcript, "CAI=").is_err());
    assert!(append_reply(&mut transcript, "not a message").is_err());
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
