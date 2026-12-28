use super::{Bytes, create_ffmpeg_command};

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
