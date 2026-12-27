use super::*;

#[tokio::test]
async fn decodes_recordings_longer_than_thirty_minutes() {
    let encoded = create_ffmpeg_command()
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=16000:cl=mono:d=1801",
            "-f",
            "flac",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    let decoded = decode_audio(RecordingAudio::Bytes(encoded.stdout.into()))
        .await
        .unwrap();
    let recording_bytes = 1801 * BYTES_PER_SECOND;
    assert_eq!(decoded.len(), recording_bytes);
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
    assert!(audio.len().abs_diff(96_000) < 1024);
}

#[test]
fn splits_near_a_pause_without_losing_or_repeating_samples() {
    let mut pcm = vec![55; 180 * BYTES_PER_SECOND + 2];
    let pause = 177 * BYTES_PER_SECOND..178 * BYTES_PER_SECOND;
    pcm[..175 * BYTES_PER_SECOND].fill(0);
    pcm[pause.clone()].fill(0);
    let parts = split_pcm(Bytes::from(pcm.clone()), 180);
    assert_eq!(parts.len(), 2);
    assert!(pause.contains(&parts[0].len()));
    assert_eq!(parts.concat(), pcm);
}

#[tokio::test]
async fn reports_an_internal_pcm_encoding_failure_as_unavailable() {
    let incomplete_sample = Bytes::from_static(&[0]);
    assert_eq!(
        encode_webm(incomplete_sample).await,
        Err(Failure::Unavailable)
    );
}

#[tokio::test(start_paused = true)]
async fn converts_pcm_to_webm_opus_without_a_deadline() {
    let webm = encode_webm(Bytes::from(vec![0; 32000])).await.unwrap();
    assert_eq!(&webm[..4], &[0x1a, 0x45, 0xdf, 0xa3]);
    assert!(webm.windows(8).any(|part| part == b"OpusHead"));
    let decoded = decode_audio(RecordingAudio::Bytes(webm)).await.unwrap();
    assert!(decoded.len().abs_diff(32000) < 1024);
}
