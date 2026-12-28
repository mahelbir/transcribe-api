mod protocol;
mod session;
pub mod settings;

#[cfg(test)]
mod tests;

use std::{
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use bytes::Bytes;
use reqwest::{
    Client, Method, Response, StatusCode,
    header::{
        ACCEPT_ENCODING, ACCEPT_LANGUAGE, ACCESS_CONTROL_REQUEST_HEADERS,
        ACCESS_CONTROL_REQUEST_METHOD, CONTENT_TYPE, COOKIE, HeaderValue, ORIGIN, REFERER,
    },
    redirect::Policy,
};
use tokio::{
    runtime::Handle,
    sync::{Mutex, mpsc::Sender},
    time::{Instant, sleep_until, timeout_at},
};

use protocol::Frames;
use session::Session;
use transcribe_audio as audio;
use transcribe_core::{
    DictationError as Failure, Provider, Recording, RecordingAudio, Transcript, TranscriptTiming,
    TranscriptionMode, while_connected,
};

const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;
const MODEL_SMART: &str = "gemini-smart";
const MODEL_NATURAL: &str = "gemini-natural";
const MODEL_DETAILED: &str = "gemini-detailed";
const UPLOAD_RID_FIRST: usize = 10001;
const RECORDING_SHORT_BYTES: u64 = 60 * audio::BYTES_PER_SECOND as u64;
const CLIP_SECONDS: u64 = 180;
const CHANNEL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy)]
struct UploadSettings {
    chunk_bytes: usize,
    speed: Option<u32>,
}

impl UploadSettings {
    const SHORT: Self = Self {
        chunk_bytes: 128_000,
        speed: None,
    };
    const SMART: Self = Self {
        chunk_bytes: 24_000,
        speed: Some(6),
    };
    const NATURAL: Self = Self {
        chunk_bytes: 64_000,
        speed: Some(4),
    };
    const DETAILED: Self = Self {
        chunk_bytes: 64_000,
        speed: None,
    };

    fn for_recording(self, pcm_bytes: u64) -> Self {
        if pcm_bytes <= RECORDING_SHORT_BYTES {
            Self::SHORT
        } else {
            self
        }
    }

    fn upload_duration(&self, pcm_bytes: u64) -> Duration {
        match self.speed {
            Some(speed) => {
                Duration::from_secs_f64(pcm_bytes as f64 / audio::BYTES_PER_SECOND as f64) / speed
            }
            None => Duration::ZERO,
        }
    }
}

struct Clip<'a> {
    seconds: Range<f64>,
    updates: Option<&'a Sender<String>>,
    recognizer: &'a str,
    webm: &'a [u8],
    chunk_bytes: usize,
    upload_duration: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelRequest {
    Preflight,
    Open,
    Upload,
    Receive,
    Terminate,
}

impl ChannelRequest {
    fn method(self) -> Method {
        match self {
            Self::Preflight => Method::OPTIONS,
            Self::Receive => Method::GET,
            Self::Open | Self::Upload | Self::Terminate => Method::POST,
        }
    }
}

pub struct Gemini {
    web_client: Client,
    speech_client: Client,
    session: Session,
    endpoint: String,
    web_url: String,
    web_key: Mutex<Option<HeaderValue>>,
}

fn transport_error(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::Timeout
    } else {
        Failure::Upstream
    }
}

fn response_error(http_status: StatusCode) -> Failure {
    match http_status {
        StatusCode::TOO_MANY_REQUESTS => Failure::RateLimited,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Failure::Authentication,
        _ => Failure::Upstream,
    }
}

async fn send(request: reqwest::RequestBuilder) -> Result<Response, Failure> {
    let response = request.send().await.map_err(transport_error)?;
    check_response(response)
}

fn check_response(response: Response) -> Result<Response, Failure> {
    if response.status() != StatusCode::OK {
        return Err(response_error(response.status()));
    }
    Ok(response)
}

async fn read_chunk(
    response: &mut Response,
    bytes_left: &mut usize,
) -> Result<Option<Bytes>, Failure> {
    let chunk = response.chunk().await.map_err(transport_error)?;
    if let Some(chunk) = &chunk {
        *bytes_left = bytes_left
            .checked_sub(chunk.len())
            .ok_or(Failure::Upstream)?;
    }
    Ok(chunk)
}

async fn discard_response(mut response: Response) -> Result<(), Failure> {
    let mut bytes_left = RESPONSE_LIMIT;
    while read_chunk(&mut response, &mut bytes_left).await?.is_some() {}
    Ok(())
}

impl Gemini {
    fn client_builder() -> reqwest::ClientBuilder {
        Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(80))
            .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36")
    }

    pub fn new(cookie_file: Option<&Path>) -> Result<Self, &'static str> {
        Self::with_session(Session::load(cookie_file)?, Self::client_builder)
    }

    pub fn with_cookie(cookie: &str) -> Result<Self, &'static str> {
        Self::with_session(Session::parse(cookie)?, Self::client_builder)
    }

    fn with_session(
        session: Session,
        client_builder: impl Fn() -> reqwest::ClientBuilder,
    ) -> Result<Self, &'static str> {
        let build_client = |builder: reqwest::ClientBuilder| {
            builder.build().map_err(|_| "Could not initialize HTTPS")
        };
        Ok(Self {
            endpoint: session.endpoint().to_owned(),
            web_url: format!("{}/app", session::ORIGIN),
            web_client: build_client(client_builder().http1_only())?,
            speech_client: build_client(
                client_builder().pool_idle_timeout(Duration::from_secs(300)),
            )?,
            session,
            web_key: Mutex::new(None),
        })
    }

    async fn load_web_key(&self) -> Result<HeaderValue, Failure> {
        let mut cached_key = self.web_key.lock().await;
        if let Some(web_key) = cached_key.as_ref() {
            return Ok(web_key.clone());
        }
        let mut response = send(self.web_client.get(&self.web_url)).await?;
        let mut page = Vec::new();
        let mut bytes_left = RESPONSE_LIMIT;
        while let Some(chunk) = read_chunk(&mut response, &mut bytes_left).await? {
            page.extend_from_slice(&chunk);
        }
        let web_key = session::web_key(std::str::from_utf8(&page).map_err(|_| Failure::Upstream)?)?;
        let web_key = HeaderValue::from_str(&web_key).map_err(|_| Failure::Upstream)?;
        Ok(cached_key.insert(web_key).clone())
    }

    fn request(&self, kind: ChannelRequest, language: Option<&str>) -> reqwest::RequestBuilder {
        let terminate = kind == ChannelRequest::Terminate;
        let mut request = self
            .speech_client
            .request(kind.method(), &self.endpoint)
            .header(ACCEPT_ENCODING, "gzip, deflate, br, zstd")
            .header("priority", if terminate { "u=4, i" } else { "u=1, i" })
            .header(ORIGIN, session::ORIGIN)
            .header(REFERER, format!("{}/", session::ORIGIN))
            .header("sec-fetch-dest", "empty")
            .header("sec-fetch-mode", if terminate { "no-cors" } else { "cors" })
            .header("sec-fetch-site", self.session.fetch_site())
            .query(&[("VER", "8")]);
        if let Some(language) = language {
            request = request.header(ACCEPT_LANGUAGE, language);
        }
        if !terminate {
            request = request.query(&[("t", "1")]);
        }
        if kind == ChannelRequest::Preflight {
            return request;
        }
        request
            .header("x-browser-channel", "stable")
            .header("x-browser-copyright", "Copyright 2026 Google LLC. All Rights Reserved.")
            .header("x-browser-year", "2026")
            .header(
                "sec-ch-ua",
                r#""Google Chrome";v="159", "Not/A)Brand";v="8", "Chromium";v="159""#,
            )
            .header("sec-ch-ua-arch", r#""arm""#)
            .header("sec-ch-ua-bitness", r#""64""#)
            .header("sec-ch-ua-form-factors", r#""Desktop""#)
            .header("sec-ch-ua-full-version", r#""159.0.8154.59""#)
            .header(
                "sec-ch-ua-full-version-list",
                r#""Google Chrome";v="159.0.8154.59", "Not/A)Brand";v="8.0.0.0", "Chromium";v="159.0.8154.59""#,
            )
            .header("sec-ch-ua-mobile", "?0")
            .header("sec-ch-ua-model", r#""""#)
            .header("sec-ch-ua-platform", r#""macOS""#)
            .header("sec-ch-ua-platform-version", r#""27.3.0""#)
            .header("sec-ch-ua-wow64", "?0")
    }

    async fn open_channel<'a>(
        &'a self,
        language: Option<&'a str>,
        opening_started: Option<&AtomicBool>,
    ) -> Result<Channel<'a>, Failure> {
        let web_key = self.load_web_key().await?;
        let opening = |kind| {
            self.request(kind, language).query(&[
                ("RID", "10000"),
                ("CVER", "22"),
                ("X-HTTP-Session-Id", "gsessionid"),
            ])
        };
        let mut headers = self.session.opening_headers()?;
        headers.insert("x-goog-api-key", web_key.clone());
        headers.insert(
            "x-webchannel-content-type",
            HeaderValue::from_static("application/x-protobuf"),
        );
        let mut names: Vec<_> = headers
            .keys()
            .filter(|name| *name != COOKIE)
            .map(|name| name.as_str())
            .collect();
        names.sort_unstable();
        let preflight = opening(ChannelRequest::Preflight)
            .header(
                ACCESS_CONTROL_REQUEST_METHOD,
                ChannelRequest::Open.method().as_str(),
            )
            .header(ACCESS_CONTROL_REQUEST_HEADERS, names.join(","))
            .send()
            .await
            .map_err(transport_error)?;
        if !preflight.status().is_success() {
            return Err(response_error(preflight.status()));
        }
        discard_response(preflight).await?;
        if let Some(started) = opening_started {
            started.store(true, Ordering::Relaxed);
        }
        let response = opening(ChannelRequest::Open)
            .headers(headers)
            .form(&[("count", "0")])
            .send()
            .await
            .map_err(transport_error)?;
        if matches!(
            response.status(),
            StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            let mut cached_key = self.web_key.lock().await;
            if cached_key.as_ref() == Some(&web_key) {
                *cached_key = None;
            }
        }
        let mut response = check_response(response)?;
        let session = response
            .headers()
            .get("x-http-session-id")
            .and_then(|h| h.to_str().ok())
            .filter(|s| !s.is_empty())
            .ok_or(Failure::Upstream)?
            .to_owned();
        let mut frames = Frames::default();
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            frames.feed(&chunk);
            if let Some(frame) = frames.read()? {
                let opening = &frame[0][1];
                if opening[0] != "c" {
                    return Err(Failure::Upstream);
                }
                let id = opening[1]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Failure::Upstream)?
                    .to_owned();
                return Ok(Channel {
                    provider: self,
                    language,
                    session,
                    id,
                });
            }
        }
        Err(Failure::Upstream)
    }

    async fn start_channel<'a>(
        &'a self,
        language: Option<&'a str>,
        opening_started: Option<&AtomicBool>,
    ) -> Result<ActiveChannel<'a>, Failure> {
        let deadline = Instant::now() + CHANNEL_TIMEOUT;
        let channel = timeout_at(deadline, self.open_channel(language, opening_started))
            .await
            .map_err(|_| Failure::Timeout)??;
        #[cfg(test)]
        tests::notify_channel_ready();
        Ok(ActiveChannel {
            channel,
            deadline,
            next_rid: UPLOAD_RID_FIRST,
            termination_runtime: Some(Handle::current()),
            wait_for_termination: opening_started.is_none(),
        })
    }
}

struct ActiveChannel<'a> {
    channel: Channel<'a>,
    deadline: Instant,
    next_rid: usize,
    termination_runtime: Option<Handle>,
    wait_for_termination: bool,
}

impl Drop for ActiveChannel<'_> {
    fn drop(&mut self) {
        if let Some(runtime) = &self.termination_runtime {
            runtime.spawn(self.channel.terminate(self.next_rid));
        }
    }
}

impl ActiveChannel<'_> {
    async fn transcribe_clip<T>(
        mut self,
        clip: Clip<'_>,
        transcript: &mut Transcript,
        prepare_next: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        let channel = &self.channel;
        let mut prepare_next = Box::pin(prepare_next);
        let exchange = async {
            let transfer = async {
                tokio::try_join!(
                    biased;
                    channel.receive(transcript, &clip),
                    channel.upload(&clip, &mut self.next_rid)
                )
            };
            tokio::pin!(transfer);
            tokio::select! {
                response = &mut transfer => {
                    response?;
                    Ok(None)
                }
                prepared = &mut prepare_next => {
                    let prepared = prepared?;
                    transfer.await?;
                    Ok(Some(prepared))
                }
            }
        };
        let transfer = timeout_at(self.deadline, exchange).await;
        let termination = self
            .termination_runtime
            .take()
            .unwrap()
            .spawn(channel.terminate(self.next_rid));
        let finish_preparation = async move {
            match transfer.map_err(|_| Failure::Timeout)?? {
                Some(prepared) => Ok(prepared),
                None => prepare_next.await,
            }
        };
        if !self.wait_for_termination {
            return finish_preparation.await;
        }
        let (prepared, _) = tokio::join!(biased; finish_preparation, termination);
        prepared
    }
}

struct Channel<'a> {
    provider: &'a Gemini,
    language: Option<&'a str>,
    session: String,
    id: String,
}

impl Channel<'_> {
    fn request(&self, kind: ChannelRequest, rid: &str) -> reqwest::RequestBuilder {
        self.provider
            .request(kind, self.language)
            .headers(self.provider.session.speech_headers())
            .query(&[
                ("gsessionid", &*self.session),
                ("SID", &*self.id),
                ("RID", rid),
            ])
    }

    fn terminate(&self, rid: usize) -> impl Future<Output = ()> + 'static {
        let request = self
            .request(ChannelRequest::Terminate, &rid.to_string())
            .query(&[("TYPE", "terminate")])
            .header(CONTENT_TYPE, "text/plain;charset=UTF-8")
            .body("")
            .timeout(Duration::from_secs(2));
        async move {
            let _ = request.send().await;
        }
    }

    async fn send_upload(&self, message: &str, next_rid: &mut usize) -> Result<(), Failure> {
        let rid = *next_rid;
        *next_rid += 1;
        let offset = rid - UPLOAD_RID_FIRST;
        let response = send(
            self.request(ChannelRequest::Upload, &rid.to_string())
                .query(&[("AID", "0")])
                .form(&[
                    ("count", "1"),
                    ("ofs", &offset.to_string()),
                    ("req0___data__", message),
                ]),
        )
        .await?;
        discard_response(response).await
    }

    async fn upload(&self, clip: &Clip<'_>, next_rid: &mut usize) -> Result<(), Failure> {
        let config = protocol::settings(clip.recognizer, self.language);
        let upload_start = Instant::now();
        self.send_upload(&config, next_rid).await?;
        let mut webm_sent = 0;
        for chunk in clip.webm.chunks(clip.chunk_bytes) {
            webm_sent += chunk.len();
            if !clip.upload_duration.is_zero() {
                let progress = webm_sent as f64 / clip.webm.len() as f64;
                sleep_until(upload_start + clip.upload_duration.mul_f64(progress)).await;
            }
            self.send_upload(&protocol::audio_chunk(chunk), next_rid)
                .await?;
        }
        self.send_upload(protocol::FINISH, next_rid).await
    }

    async fn receive(&self, transcript: &mut Transcript, clip: &Clip<'_>) -> Result<(), Failure> {
        let mut ack = 0;
        let mut bytes_left = RESPONSE_LIMIT;
        loop {
            let previous = ack;
            let mut response = send(
                self.request(ChannelRequest::Receive, "rpc")
                    .query(&[("AID", ack)])
                    .query(&[("CI", "0"), ("TYPE", "xmlhttp")]),
            )
            .await?;
            let mut frames = Frames::default();
            while let Some(chunk) = read_chunk(&mut response, &mut bytes_left).await? {
                frames.feed(&chunk);
                while let Some(frame) = frames.read()? {
                    for entry in frame.as_array().ok_or(Failure::Upstream)? {
                        let sequence = entry[0].as_u64().ok_or(Failure::Upstream)?;
                        if sequence <= ack {
                            continue;
                        }
                        if sequence != ack + 1 {
                            return Err(Failure::Upstream);
                        }
                        ack = sequence;
                        match entry[1][0].as_str().ok_or(Failure::Upstream)? {
                            "noop" => (),
                            "close" => return Ok(()),
                            payload => {
                                let previous_len = transcript.text.len();
                                protocol::append_reply(transcript, payload, &clip.seconds)?;
                                if let Some(updates) = clip.updates
                                    && transcript.text.len() > previous_len
                                {
                                    updates
                                        .send(transcript.text[previous_len..].to_owned())
                                        .await
                                        .map_err(|_| Failure::Unavailable)?;
                                }
                            }
                        }
                    }
                }
            }
            if !frames.is_empty() || ack == previous {
                return Err(Failure::Upstream);
            }
        }
    }
}

impl Provider for Gemini {
    const ID: &'static str = "gemini";
    const MODEL_DEFAULT: &'static str = MODEL_SMART;
    const MODELS_ADDITIONAL: &'static [&'static str] = &[MODEL_NATURAL, MODEL_DETAILED];
    const MODELS_LANGUAGE_AUTOMATIC: &'static [&'static str] = &[MODEL_SMART];

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, Failure> {
        self.transcribe_with(recording, TranscriptionMode::Standard)
            .await
    }

    async fn transcribe_with(
        &self,
        recording: Recording,
        mode: TranscriptionMode,
    ) -> Result<Transcript, Failure> {
        self.transcribe_audio(
            RecordingAudio::Bytes(recording.audio),
            &recording.model,
            recording.language,
            mode,
        )
        .await
    }

    async fn transcribe_file(
        &self,
        recording: Recording<std::fs::File>,
        mode: TranscriptionMode,
    ) -> Result<Transcript, Failure> {
        self.transcribe_audio(
            RecordingAudio::File(recording.audio),
            &recording.model,
            recording.language,
            mode,
        )
        .await
    }
}

impl Gemini {
    async fn transcribe_audio(
        &self,
        audio: RecordingAudio,
        model: &str,
        language: Option<String>,
        mode: TranscriptionMode,
    ) -> Result<Transcript, Failure> {
        let work = self.transcribe_connected(audio, model, language.as_deref(), &mode);
        while_connected(mode.updates(), work).await
    }

    async fn transcribe_connected(
        &self,
        audio: RecordingAudio,
        model: &str,
        language: Option<&str>,
        mode: &TranscriptionMode,
    ) -> Result<Transcript, Failure> {
        if mode.requires_segments() && model != MODEL_DETAILED {
            return Err(Failure::UnsupportedMode);
        }
        let updates = mode.updates();
        let (recognizer, word_parts, upload) = match model {
            MODEL_SMART => ("beyond-a2a-recognizer", None, UploadSettings::SMART),
            MODEL_NATURAL => ("intelligent-dictation", None, UploadSettings::NATURAL),
            MODEL_DETAILED => ("recognizer", Some(Vec::new()), UploadSettings::DETAILED),
            _ => return Err(Failure::UnsupportedModel),
        };
        let mut pcm = audio::decode_audio(audio).await?;
        let seconds = |bytes: u64| bytes as f64 / audio::BYTES_PER_SECOND as f64;
        let mut transcript = Transcript {
            word_parts: word_parts.filter(|_| matches!(mode, TranscriptionMode::Standard)),
            timing: if mode.requires_segments() {
                Some(TranscriptTiming {
                    duration: seconds(pcm.pcm_bytes()),
                    language: language.ok_or(Failure::UnsupportedMode)?.to_owned(),
                    segments: Vec::new(),
                })
            } else {
                None
            },
            ..Transcript::default()
        };
        let upload = upload.for_recording(pcm.pcm_bytes());
        let mut offset = 0;
        let short_smart = model == MODEL_SMART && pcm.pcm_bytes() <= RECORDING_SHORT_BYTES;
        let prepare_first = async {
            #[cfg(test)]
            tests::pause_encoding().await?;
            pcm.next_webm(CLIP_SECONDS).await
        };
        let (mut next, mut first_channel) = if short_smart {
            let preparation = async {
                let opening_started = AtomicBool::new(false);
                let opening = self.start_channel(language, Some(&opening_started));
                tokio::pin!(opening, prepare_first);
                tokio::select! {
                    biased;
                    first = &mut prepare_first => match first {
                        Ok(first) => Ok((first, opening.await?)),
                        Err(error) => {
                            if opening_started.load(Ordering::Relaxed) {
                                let _ = opening.await;
                            }
                            Err(error)
                        }
                    },
                    channel = &mut opening => {
                        let channel = channel?;
                        Ok((prepare_first.await?, channel))
                    }
                }
            };
            let (first, channel) = timeout_at(Instant::now() + CHANNEL_TIMEOUT, preparation)
                .await
                .map_err(|_| Failure::Timeout)??;
            (first, Some(channel))
        } else {
            (prepare_first.await?, None)
        };
        while let Some((pcm_bytes, webm)) = next {
            let start = seconds(offset);
            offset += pcm_bytes;
            let clip = Clip {
                seconds: start..seconds(offset),
                updates,
                recognizer,
                webm: &webm,
                chunk_bytes: upload.chunk_bytes,
                upload_duration: upload.upload_duration(pcm_bytes),
            };
            let channel = match first_channel.take() {
                Some(channel) => channel,
                None => self.start_channel(language, None).await?,
            };
            next = channel
                .transcribe_clip(clip, &mut transcript, pcm.next_webm(CLIP_SECONDS))
                .await?;
        }
        Ok(transcript)
    }
}
