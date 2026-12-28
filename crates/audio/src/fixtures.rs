use super::{BYTES_PER_SECOND, Bytes, create_ffmpeg_command, encode_webm};
use tokio::io::AsyncReadExt;

pub async fn silent_webm(seconds: usize) -> Bytes {
    encode_webm(tokio::io::repeat(0).take((seconds * BYTES_PER_SECOND) as u64))
        .await
        .unwrap()
}

pub async fn silent_flac(seconds: usize) -> Bytes {
    let encoded = create_ffmpeg_command()
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("anullsrc=r=16000:cl=mono:d={seconds}"),
            "-f",
            "flac",
            "pipe:1",
        ])
        .output()
        .await
        .unwrap();
    assert!(encoded.status.success());
    encoded.stdout.into()
}
