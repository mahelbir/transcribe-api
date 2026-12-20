use super::*;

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
    let audio = decode_audio(encoded.stdout.into()).await.unwrap();
    assert!(audio.len().abs_diff(96_000) < 1024);
}

#[test]
fn splits_near_a_pause_without_losing_or_repeating_samples() {
    let mut pcm = vec![55; 34 * 32000];
    pcm[27 * 32000..28 * 32000].fill(0);
    let parts = split_pcm(Bytes::from(pcm.clone()));
    assert_eq!(parts.len(), 2);
    assert!((27 * 32000..28 * 32000).contains(&parts[0].len()));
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

#[tokio::test]
async fn converts_pcm_to_a_webm_opus_recording() {
    let webm = encode_webm(Bytes::from(vec![0; 32000])).await.unwrap();
    assert_eq!(&webm[..4], &[0x1a, 0x45, 0xdf, 0xa3]);
    assert!(webm.windows(8).any(|part| part == b"OpusHead"));
    let decoded = decode_audio(webm).await.unwrap();
    assert!(decoded.len().abs_diff(32000) < 1024);
}
