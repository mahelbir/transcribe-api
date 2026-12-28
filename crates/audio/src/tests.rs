use super::*;
use fixtures::silent_flac;

#[tokio::test]
async fn decodes_recordings_longer_than_thirty_minutes() {
    let decoded = decode_audio(RecordingAudio::Bytes(silent_flac(1801).await))
        .await
        .unwrap();
    assert_eq!(decoded.pcm_bytes(), 1801 * BYTES_PER_SECOND as u64);
}

#[tokio::test]
async fn preserves_samples_across_timestamp_gaps() {
    let encoded = create_ffmpeg_command()
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=3:sample_rate=16000",
            "-af",
            "asetpts=PTS+gte(T\\,1)*1810/TB",
            "-c:a",
            "libopus",
            "-f",
            "webm",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    let audio = decode_audio(RecordingAudio::Bytes(encoded.stdout.into()))
        .await
        .unwrap();
    assert!(audio.pcm_bytes().abs_diff(96_000) < 1024);
}

#[tokio::test]
async fn splits_near_a_pause_without_losing_or_repeating_samples() {
    let mut pcm = vec![55; 180 * BYTES_PER_SECOND + 2];
    let pause = 177 * BYTES_PER_SECOND..178 * BYTES_PER_SECOND;
    pcm[..175 * BYTES_PER_SECOND].fill(0);
    pcm[pause.clone()].fill(0);
    let mut file = temporary_file().await.unwrap();
    file.write_all(&pcm).await.unwrap();
    file.flush().await.unwrap();
    let mut decoded = DecodedAudio {
        file,
        bytes: pcm.len() as u64,
        offset: 0,
    };
    let mut samples = Vec::new();
    let mut first = decoded.next_pcm(180).await.unwrap().unwrap();
    first.read_to_end(&mut samples).await.unwrap();
    assert!(pause.contains(&samples.len()));
    let mut last = decoded.next_pcm(180).await.unwrap().unwrap();
    last.read_to_end(&mut samples).await.unwrap();
    assert!(decoded.next_pcm(180).await.unwrap().is_none());
    assert_eq!(samples, pcm);
}

#[tokio::test]
async fn rejects_zero_then_cuts_short_clips_exactly_and_returns_the_remainder() {
    let mut decoded = decode_audio(RecordingAudio::Bytes(silent_flac(8).await))
        .await
        .unwrap();
    assert_eq!(decoded.next_webm(0).await, Err(Failure::Unavailable));
    for (clip_seconds, pcm_bytes) in [(1, 32_000), (5, 160_000), (u64::MAX, 64_000)] {
        let (length, webm) = decoded.next_webm(clip_seconds).await.unwrap().unwrap();
        assert_eq!(length, pcm_bytes);
        assert!(!webm.is_empty());
    }
    assert!(decoded.next_webm(1).await.unwrap().is_none());
}

#[tokio::test]
async fn reads_exactly_three_minutes_as_one_clip() {
    let mut decoded = decode_audio(RecordingAudio::Bytes(silent_flac(180).await))
        .await
        .unwrap();
    let clip = decoded.next_pcm(180).await.unwrap().unwrap();
    assert_eq!(clip.limit(), 180 * BYTES_PER_SECOND as u64);
    assert!(decoded.next_pcm(180).await.unwrap().is_none());
}

#[tokio::test]
async fn reports_an_internal_pcm_encoding_failure_as_unavailable() {
    let incomplete_sample = [0u8].as_slice().take(1);
    assert_eq!(
        encode_webm(incomplete_sample).await,
        Err(Failure::Unavailable)
    );
}

#[tokio::test(start_paused = true)]
async fn converts_pcm_to_webm_opus_without_a_deadline() {
    let webm = encode_webm(tokio::io::repeat(0).take(32000)).await.unwrap();
    assert_eq!(&webm[..4], &[0x1a, 0x45, 0xdf, 0xa3]);
    assert!(webm.windows(8).any(|part| part == b"OpusHead"));
    let decoded = decode_audio(RecordingAudio::Bytes(webm)).await.unwrap();
    assert!(decoded.pcm_bytes().abs_diff(32000) < 1024);
}
