use std::{fs::File, io::SeekFrom, process::Stdio, time::Duration};

use bytes::Bytes;
use tokio::{
    io::{self, AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter, Take},
    process::{Child, Command},
};

use transcribe_core::{
    DictationError as Failure, RecordingAudio,
    recording::{finish_file, temporary_file},
};

#[cfg(any(test, feature = "test-fixtures"))]
pub mod fixtures;
#[cfg(test)]
mod tests;

pub const SAMPLE_RATE: u32 = 16_000;
pub const OPUS_FRAME_DURATION: Duration = Duration::from_millis(20);
pub const BYTES_PER_SECOND: usize = SAMPLE_RATE as usize * 2;
const CONFIG_ERROR: Failure = Failure::Unavailable;

async fn recording_file(audio: RecordingAudio) -> Result<File, Failure> {
    match audio {
        RecordingAudio::File(file) => Ok(file),
        RecordingAudio::Bytes(bytes) => {
            let mut file = temporary_file().await?;
            file.write_all(&bytes).await.map_err(|_| CONFIG_ERROR)?;
            finish_file(file).await
        }
    }
}

fn create_ffmpeg_command() -> Command {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        ffmpeg.env("PATH", path);
    }
    ffmpeg
}

pub async fn check_ffmpeg() -> Result<(), &'static str> {
    for (listing, column, required) in [("-protocols", 0, "fd"), ("-encoders", 1, "libopus")] {
        let supported = create_ffmpeg_command()
            .args(["-hide_banner", listing])
            .kill_on_drop(true)
            .output()
            .await
            .is_ok_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .any(|line| line.split_ascii_whitespace().nth(column) == Some(required))
            });
        if !supported {
            return Err("Install FFmpeg with fd and libopus from https://ffmpeg.org/download.html");
        }
    }
    Ok(())
}

fn start_conversion(source: Stdio, input: &[&str], output: &[&str]) -> Result<Child, Failure> {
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
    ffmpeg.spawn().map_err(|_| CONFIG_ERROR)
}

pub struct DecodedAudio {
    file: tokio::fs::File,
    bytes: u64,
    offset: u64,
}

pub async fn decode_audio(audio: RecordingAudio) -> Result<DecodedAudio, Failure> {
    let source = recording_file(audio).await?;
    let mut file = BufWriter::with_capacity(256 * 1024, temporary_file().await?);
    let mut decoder = start_conversion(
        source.into(),
        &["-format_whitelist", "mov,mp3,wav,flac,ogg,matroska,aac"],
        &["-f", "s16le"],
    )?;
    let mut pcm = decoder.stdout.take().ok_or(CONFIG_ERROR)?;
    let bytes = io::copy(&mut pcm, &mut file)
        .await
        .map_err(|_| CONFIG_ERROR)?;
    file.flush().await.map_err(|_| CONFIG_ERROR)?;
    let exit = decoder.wait().await.map_err(|_| CONFIG_ERROR)?;
    if !exit.success() || bytes == 0 || !bytes.is_multiple_of(2) {
        return Err(Failure::InvalidAudio);
    }
    Ok(DecodedAudio {
        file: file.into_inner(),
        bytes,
        offset: 0,
    })
}

impl DecodedAudio {
    pub fn pcm_bytes(&self) -> u64 {
        self.bytes
    }

    pub async fn next_webm(&mut self, clip_seconds: u64) -> Result<Option<(u64, Bytes)>, Failure> {
        let Some(pcm) = self.next_pcm(clip_seconds).await? else {
            return Ok(None);
        };
        let length = pcm.limit();
        Ok(Some((length, encode_webm(pcm).await?)))
    }

    async fn next_pcm(
        &mut self,
        clip_seconds: u64,
    ) -> Result<Option<Take<&mut tokio::fs::File>>, Failure> {
        const SEARCH_BYTES: usize = 5 * BYTES_PER_SECOND;
        if clip_seconds == 0 {
            return Err(CONFIG_ERROR);
        }
        if self.offset == self.bytes {
            return Ok(None);
        }
        let clip_bytes = clip_seconds.saturating_mul(BYTES_PER_SECOND as u64);
        let remaining = self.bytes - self.offset;
        let length = if remaining <= clip_bytes || clip_bytes <= SEARCH_BYTES as u64 {
            remaining.min(clip_bytes)
        } else {
            let search_start = clip_bytes - SEARCH_BYTES as u64;
            let mut samples = vec![0; SEARCH_BYTES];
            self.file
                .seek(SeekFrom::Start(self.offset + search_start))
                .await
                .map_err(|_| CONFIG_ERROR)?;
            self.file
                .read_exact(&mut samples)
                .await
                .map_err(|_| CONFIG_ERROR)?;
            search_start + find_quietest_cut(&samples) as u64
        };
        self.file
            .seek(SeekFrom::Start(self.offset))
            .await
            .map_err(|_| CONFIG_ERROR)?;
        self.offset += length;
        Ok(Some((&mut self.file).take(length)))
    }
}

fn find_quietest_cut(samples: &[u8]) -> usize {
    const WINDOW: usize = BYTES_PER_SECOND / 20;
    let (quietest, _) = samples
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
    quietest * WINDOW + WINDOW / 2
}

async fn encode_webm(mut pcm: Take<impl AsyncRead + Unpin>) -> Result<Bytes, Failure> {
    let mut encoder = start_conversion(
        Stdio::piped(),
        &["-f", "s16le", "-ar", &SAMPLE_RATE.to_string(), "-ac", "1"],
        &[
            "-c:a",
            "libopus",
            "-b:a",
            "32k",
            "-application",
            "voip",
            "-frame_duration",
            &OPUS_FRAME_DURATION.as_millis().to_string(),
            "-f",
            "webm",
        ],
    )?;
    let mut input = encoder.stdin.take().ok_or(CONFIG_ERROR)?;
    let feed = async move {
        io::copy(&mut pcm, &mut input).await?;
        Ok::<_, io::Error>(pcm.limit())
    };
    let (remaining, encoded) =
        tokio::try_join!(feed, encoder.wait_with_output()).map_err(|_| CONFIG_ERROR)?;
    if remaining != 0 || !encoded.status.success() || encoded.stdout.is_empty() {
        return Err(CONFIG_ERROR);
    }
    Ok(encoded.stdout.into())
}
