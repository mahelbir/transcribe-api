use std::{
    io::{self, Seek, Write},
    process::Stdio,
    time::Duration,
};

use bytes::Bytes;
use tokio::{process::Command, task, time::timeout};

use crate::dictation::DictationError as Failure;

#[cfg(test)]
mod tests;

pub const SAMPLE_RATE: u32 = 16_000;
pub const BYTES_PER_SECOND: usize = SAMPLE_RATE as usize * 2;
const MAX_SECONDS: usize = 1800;
const CONFIG_ERROR: Failure = Failure::Unavailable;

fn create_ffmpeg_command() -> Command {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        ffmpeg.env("PATH", path);
    }
    ffmpeg
}

async fn convert(
    audio: Bytes,
    input: &[&str],
    output: &[&str],
    conversion_error: Failure,
) -> Result<Bytes, Failure> {
    let source = task::spawn_blocking(move || -> io::Result<_> {
        let mut temp = tempfile::tempfile()?;
        temp.write_all(&audio)?;
        temp.rewind()?;
        Ok(temp)
    })
    .await
    .map_err(|_| CONFIG_ERROR)?
    .map_err(|_| CONFIG_ERROR)?;
    let mut ffmpeg = create_ffmpeg_command();
    ffmpeg
        .kill_on_drop(true)
        .stdin(source)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-protocol_whitelist",
            "fd",
        ])
        .args(input)
        .args([
            "-fd",
            "0",
            "-i",
            "fd:",
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
        ])
        .args(["-ac", "1", "-ar", &SAMPLE_RATE.to_string()])
        .args(output)
        .arg("pipe:1");
    let process = ffmpeg.spawn().map_err(|_| CONFIG_ERROR)?;
    let converted = timeout(Duration::from_secs(60), process.wait_with_output())
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| CONFIG_ERROR)?;
    if !converted.status.success() || converted.stdout.is_empty() {
        return Err(conversion_error);
    }
    Ok(converted.stdout.into())
}

pub async fn decode_audio(audio: Bytes) -> Result<Bytes, Failure> {
    let pcm = convert(
        audio,
        &["-format_whitelist", "mov,mp3,wav,flac,ogg,matroska,aac"],
        &[
            "-fs",
            &(MAX_SECONDS * BYTES_PER_SECOND + 2).to_string(),
            "-f",
            "s16le",
        ],
        Failure::InvalidAudio,
    )
    .await?;
    if pcm.len() > MAX_SECONDS * BYTES_PER_SECOND {
        return Err(Failure::TooLong);
    }
    Ok(pcm)
}

pub fn split_pcm(mut pcm: Bytes, clip_seconds: usize) -> Vec<Bytes> {
    let mut parts = Vec::new();
    const WINDOW: usize = BYTES_PER_SECOND / 20;
    let clip_bytes = clip_seconds * BYTES_PER_SECOND;
    let search_start = clip_bytes - 5 * BYTES_PER_SECOND;
    while pcm.len() > clip_bytes {
        let (quietest, _) = pcm[search_start..clip_bytes]
            .as_chunks::<WINDOW>()
            .0
            .iter()
            .enumerate()
            .min_by_key(|(_, window)| {
                window
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| i16::from_le_bytes(*s).unsigned_abs() as u32)
                    .sum::<u32>()
            })
            .unwrap();
        parts.push(pcm.split_to(search_start + quietest * WINDOW + WINDOW / 2));
    }
    parts.push(pcm);
    parts
}

pub async fn encode_webm(pcm: Bytes) -> Result<Bytes, Failure> {
    convert(
        pcm,
        &["-f", "s16le", "-ar", &SAMPLE_RATE.to_string(), "-ac", "1"],
        &[
            "-c:a",
            "libopus",
            "-b:a",
            "32k",
            "-application",
            "voip",
            "-frame_duration",
            "20",
            "-f",
            "webm",
        ],
        CONFIG_ERROR,
    )
    .await
}
