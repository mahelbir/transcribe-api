use super::*;
use axum::{
    Router,
    extract::{Form, Query, Request},
    http::header::{ACCEPT_ENCODING, ACCEPT_LANGUAGE, COOKIE, USER_AGENT},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{get, post},
};
use flate2::{Compression, write::GzEncoder};
use std::{
    collections::HashMap,
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{net::TcpListener, sync::Notify};
use transcribe_audio::fixtures::silent_webm;
use transcribe_core::{Dictation, parse_language};

const RECOGNIZER_SMART: &str = "beyond-a2a-recognizer";
const RECOGNIZER_NATURAL: &str = "intelligent-dictation";
const CLIP_NATURAL: Clip<'_> = Clip {
    seconds: 0.0..1.0,
    updates: None,
    recognizer: RECOGNIZER_NATURAL,
    webm: b"audio",
    chunk_bytes: UploadSettings::SHORT.chunk_bytes,
    upload_duration: Duration::ZERO,
};

#[derive(Clone, Copy)]
enum Reply {
    Plain,
    PreflightPaused,
    OpeningPaused,
    OpeningReplyPaused,
    UploadPaused,
    Finals(&'static str, Option<&'static str>),
    Recording(&'static str, Duration),
    Gzip,
    Gap,
    Oversized,
    Denied,
    KeyRejected,
    TerminationFailed,
    TerminationDelayed,
}

#[derive(Default)]
struct ChannelRequests {
    key_fetches: AtomicUsize,
    preflights: AtomicUsize,
    openings: AtomicUsize,
    encoding_started: Notify,
    encoding_release: Notify,
    upload_times: std::sync::Mutex<Vec<Vec<Instant>>>,
    upload_started: Notify,
    upload_finished: Notify,
    release_reply: Notify,
    terminations: AtomicUsize,
    termination_started: Notify,
}

impl ChannelRequests {
    async fn wait_for_termination(&self) {
        tokio::time::timeout(Duration::from_secs(5), self.termination_started.notified())
            .await
            .unwrap();
    }

    fn assert_complete(&self) {
        assert_eq!(self.preflights.load(Ordering::SeqCst), 1);
        assert_eq!(self.openings.load(Ordering::SeqCst), 1);
        assert_eq!(self.upload_times.lock().unwrap()[0].len(), 3);
        assert_eq!(self.terminations.load(Ordering::SeqCst), 1);
    }
}

fn assert_channel_headers(request: &Request, signed_in: bool, terminate: bool) {
    let headers = request.headers();
    let preflight = request.method() == reqwest::Method::OPTIONS;
    assert_eq!(headers["sec-fetch-dest"], "empty");
    assert_eq!(
        headers["sec-fetch-mode"],
        if terminate { "no-cors" } else { "cors" }
    );
    assert_eq!(
        headers["sec-fetch-site"],
        if signed_in { "same-site" } else { "cross-site" }
    );
    assert_eq!(headers["origin"], "https://gemini.google.com");
    for name in [
        "x-browser-validation",
        "x-client-data",
        "x-sec-ch-ua-not-a-border",
    ] {
        assert!(!headers.contains_key(name));
    }
    assert_eq!(headers.contains_key(COOKIE), signed_in && !preflight);
    if preflight {
        assert_eq!(headers["access-control-request-method"], "POST");
        let expected = if signed_in {
            "authorization,x-goog-api-key,x-goog-authuser,x-goog-encode-response-if-executable,x-webchannel-content-type"
        } else {
            "x-goog-api-key,x-webchannel-content-type"
        };
        assert_eq!(headers["access-control-request-headers"], expected);
        for name in expected.split(',') {
            assert!(!headers.contains_key(name));
        }
        assert!(
            !headers
                .keys()
                .any(|name| name.as_str().starts_with("sec-ch-ua")
                    || name.as_str().starts_with("x-browser-"))
        );
    } else {
        assert_client_hints(request);
        assert!(!headers.contains_key("access-control-request-method"));
        assert!(!headers.contains_key("access-control-request-headers"));
        assert_eq!(headers["x-browser-channel"], "stable");
        assert_eq!(headers["x-browser-year"], "2026");
        assert_eq!(
            headers["x-browser-copyright"],
            "Copyright 2026 Google LLC. All Rights Reserved."
        );
    }
}

fn assert_client_hints(request: &Request) {
    let expected = [
        (
            "sec-ch-ua",
            r#""Google Chrome";v="159", "Not/A)Brand";v="8", "Chromium";v="159""#,
        ),
        ("sec-ch-ua-arch", r#""arm""#),
        ("sec-ch-ua-bitness", r#""64""#),
        ("sec-ch-ua-form-factors", r#""Desktop""#),
        ("sec-ch-ua-full-version", r#""159.0.8154.59""#),
        (
            "sec-ch-ua-full-version-list",
            r#""Google Chrome";v="159.0.8154.59", "Not/A)Brand";v="8.0.0.0", "Chromium";v="159.0.8154.59""#,
        ),
        ("sec-ch-ua-mobile", r#"?0"#),
        ("sec-ch-ua-model", r#""""#),
        ("sec-ch-ua-platform", r#""macOS""#),
        ("sec-ch-ua-platform-version", r#""27.3.0""#),
        ("sec-ch-ua-wow64", r#"?0"#),
    ];
    for (name, hint) in expected {
        let mut sent = request.headers().get_all(name).iter();
        assert_eq!(
            sent.next().and_then(|header| header.to_str().ok()),
            Some(hint),
            "{name}"
        );
        assert!(sent.next().is_none(), "duplicate {name}");
    }
}

async fn fixture(
    response: Reply,
    cookie_file: Option<&Path>,
    language: impl Into<Option<&'static str>>,
) -> (Gemini, Arc<ChannelRequests>) {
    let language = language.into();
    let received = Arc::new(ChannelRequests::default());
    let uploads = received.clone();
    let replies = received.clone();
    let route = post(async move |Form(fields): Form<HashMap<String,String>>| {
        if fields["count"] == "0" {
            uploads.upload_times.lock().unwrap().push(Vec::new());
            if matches!(response, Reply::OpeningReplyPaused) {
                uploads.encoding_release.notify_one();
                uploads.release_reply.notified().await;
            }
            let body = r#"[[0,["c","session","",8,15,30000]]]"#;
            return ([("x-http-session-id","sample")],format!("{}\n{body}",body.len()));
        }
        let index = {
            let mut sessions = uploads.upload_times.lock().unwrap();
            let upload_times = sessions.last_mut().unwrap();
            upload_times.push(Instant::now());
            upload_times.len() - 1
        };
        assert_eq!(fields["ofs"],index.to_string());
        let payload = &fields["req0___data__"];
        if index == 1 && matches!(response, Reply::UploadPaused) {
            uploads.upload_started.notify_one();
            uploads.release_reply.notified().await;
        }
        match (index, response) {
            (_, Reply::Finals(..)) => assert!(!payload.is_empty()),
            (_, Reply::TerminationDelayed) if language == Some("tr") => assert!(!payload.is_empty()),
            (0, Reply::Recording(recognizer, delay)) => {
                assert_eq!(payload, &protocol::settings(recognizer, language));
                if !delay.is_zero() && uploads.openings.load(Ordering::SeqCst) == 1 {
                    tokio::time::pause();
                    tokio::time::advance(delay).await;
                    tokio::time::resume();
                }
            }
            (0, _) if language == Some("en-US") => assert_eq!(payload, "ChVpbnRlbGxpZ2VudC1kaWN0YXRpb24QAMKIjwEJEgcKBWVuLVVT4o6PAQkVAAB6RhgLIAGCx48BGBIRYmFyZC13ZWItZnJvbnRlbmRCA1dlYqLmjwEUCgdSBWVuLVVTKAHAAgHIAgGgAwE="),
            (0, _) => assert_eq!(payload, "ChVpbnRlbGxpZ2VudC1kaWN0YXRpb24QAMKIjwEGEgQKAmVu4o6PAQkVAAB6RhgLIAGCx48BGBIRYmFyZC13ZWItZnJvbnRlbmRCA1dlYqLmjwERCgRSAmVuKAHAAgHIAgGgAwE="),
            (_, Reply::Recording(..)) => assert!(!payload.is_empty()),
            (1, _) => assert_eq!(payload, "6o6PAQcKBWF1ZGlv"),
            (2, _) => assert_eq!(payload, "GAE="),
            _ => panic!("unexpected upload"),
        }
        if payload == "GAE=" {
            uploads.upload_finished.notify_one();
        }
        ([("content-type","text/plain")],"7\n[1,2,3]".to_owned())
    }).get(async move |Query(query): Query<HashMap<String, String>>| {
        if let Reply::Finals(first, second) = response {
            let reply = if query["AID"] == "0" {
                replies.upload_finished.notified().await;
                first
            } else {
                replies.release_reply.notified().await;
                second.unwrap()
            };
            return ([("content-encoding","identity")], format!("{}\n{reply}", reply.len()).into_bytes());
        }
        replies.upload_finished.notified().await;
        let reply = r#"[[1,["noop"]],[2,["yo/kBCUKIxohGh8KC0ZpcnN0IHBhcnQuYhDiloFmaXJzdCDiloFwYXJ0"]],[3,["close"]]]"#;
        let reply = if matches!(response, Reply::Gap) { r#"[[1,["noop"]],[3,["close"]]]"# } else { reply };
        let mut frame = format!("{}\n{reply}", reply.len());
        if matches!(response, Reply::Oversized) {
            let padding = format!("[{}]", " ".repeat(3 * 1024 * 1024));
            frame = format!("{}\n{padding}", padding.len()).repeat(3) + &frame;
        }
        if !matches!(response, Reply::Gzip) {
            return ([("content-encoding","identity")],frame.into_bytes());
        }
        let mut encoded = GzEncoder::new(Vec::new(), Compression::fast());
        encoded.write_all(frame.as_bytes()).unwrap();
        ([("content-encoding","gzip")], encoded.finish().unwrap())
    });
    let signed_in = cookie_file.is_some();
    let requests = received.clone();
    let app = Router::new().route("/", route).layer(middleware::from_fn(
        move |request: Request, next: Next| {
          let requests = requests.clone();
          async move {
            let query = request.uri().query().unwrap_or_default();
            let terminate = query.split('&').any(|pair| pair == "TYPE=terminate");
            let opening = query.split('&').any(|pair| pair == "CVER=22");
            assert_channel_headers(&request, signed_in, terminate);
            assert_eq!(
                request.headers()[USER_AGENT],
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36"
            );
            assert_eq!(
                request.headers()[ACCEPT_ENCODING],
                "gzip, deflate, br, zstd"
            );
            assert_eq!(request.headers().get(ACCEPT_LANGUAGE).map(|header| header.to_str().unwrap()), language);
            if request.method() == reqwest::Method::OPTIONS {
                assert!(opening);
                let previous = requests.preflights.fetch_add(1, Ordering::SeqCst);
                assert_eq!(requests.openings.load(Ordering::SeqCst), previous);
                if matches!(response, Reply::PreflightPaused) {
                    requests.encoding_release.notify_one();
                    requests.release_reply.notified().await;
                }
                return match response {
                    Reply::Denied => StatusCode::FORBIDDEN,
                    Reply::Plain => StatusCode::OK,
                    _ => StatusCode::NO_CONTENT,
                }.into_response();
            }
            if opening {
                assert_eq!(request.method(), reqwest::Method::POST);
                let attempt = requests.openings.fetch_add(1, Ordering::SeqCst);
                assert_eq!(requests.preflights.load(Ordering::SeqCst), attempt + 1);
                if matches!(response, Reply::OpeningPaused) {
                    requests.encoding_started.notified().await;
                }
                if matches!(response, Reply::KeyRejected)
                    && request.headers()["x-goog-api-key"] == "AIza00000000000000000000000000000000000"
                {
                    return StatusCode::FORBIDDEN.into_response();
                }
            }
            if terminate {
                assert_eq!(request.method(), reqwest::Method::POST);
                assert!(query.split('&').any(|pair| pair == "SID=session"));
                let uploads = requests.upload_times.lock().unwrap().last().unwrap().len();
                let rid = format!("RID={}", 10001 + uploads);
                assert!(query.split('&').any(|pair| pair == rid));
                requests.terminations.fetch_add(1, Ordering::SeqCst);
                requests.termination_started.notify_one();
                if matches!(response, Reply::TerminationDelayed) {
                    std::future::pending::<()>().await;
                }
                return if matches!(response, Reply::TerminationFailed) { StatusCode::BAD_GATEWAY } else { StatusCode::OK }.into_response();
            }
            assert_eq!(request.headers()["priority"], "u=1, i");
            next.run(request).await
          }
        },
    ));
    let page_requests = received.clone();
    let app = app.route(
        "/app",
        get(async move || {
            let index = page_requests.key_fetches.fetch_add(1, Ordering::SeqCst);
            format!(r#"{{"VVlN6d":"AIza{index:035}"}}"#)
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut provider = Gemini::with_session(Session::load(cookie_file).unwrap(), || {
        Gemini::client_builder().https_only(false)
    })
    .unwrap();
    provider.endpoint = format!("http://{address}/");
    provider.web_url = format!("http://{address}/app");
    (provider, received)
}

#[tokio::test]
async fn offers_http2_only_for_speech_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut provider = Gemini::new(None).unwrap();
    provider.endpoint = format!("https://{}/", listener.local_addr().unwrap());
    provider.web_url = format!("{}app", provider.endpoint);
    for expect_http2 in [false, true] {
        let handshake = async {
            let (socket, _) = listener.accept().await.unwrap();
            let handshake = tokio_rustls::LazyConfigAcceptor::new(Default::default(), socket)
                .await
                .unwrap();
            let hello = handshake.client_hello();
            let protocols: Vec<_> = hello.alpn().unwrap().collect();
            assert!(protocols.contains(&b"http/1.1".as_slice()));
            assert_eq!(protocols.contains(&b"h2".as_slice()), expect_http2);
        };
        let request = async {
            if expect_http2 {
                let _ = provider
                    .request(ChannelRequest::Preflight, Some("en"))
                    .send()
                    .await;
            } else {
                let _ = provider.load_web_key().await;
            }
        };
        tokio::select! {
            () = handshake => (),
            () = request => panic!("request finished before the TLS handshake"),
        }
    }
}

const FINALS_DELAYED: Reply = Reply::Finals(
    r#"[[1,["yo/kBAwKCioIGgYKBETDvG4="]],[2,["yo/kBAoKCBoGGgQKAiAg"]],[3,["yo/kBBQKEhoQCAAQsK4VGggKBkJ1Z8O8bg=="]]]"#,
    Some(
        r#"[[3,["yo/kBBQKEhoQCAAQsK4VGggKBkJ1Z8O8bg=="]],[4,["yo/kBBcKFRoTCNC7GxCg9zYaCQoHZ8O8emVsLg=="]],[5,["close"]]]"#,
    ),
);

tokio::task_local! {
    static ENCODING: (Arc<ChannelRequests>, Failure);
}

pub(super) fn notify_channel_ready() {
    let _ = ENCODING.try_with(|(requests, _)| requests.encoding_release.notify_one());
}

pub(super) async fn pause_encoding() -> Result<(), Failure> {
    if let Ok((requests, failure)) = ENCODING.try_with(Clone::clone) {
        requests.encoding_started.notify_one();
        tokio::time::timeout(Duration::from_secs(5), requests.encoding_release.notified())
            .await
            .expect("WebM encoding started without channel opening");
        if failure == Failure::Timeout {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(121)).await;
            tokio::time::resume();
            std::future::pending::<()>().await;
        }
        requests.release_reply.notify_one();
        return Err(Failure::Unavailable);
    }
    Ok(())
}

#[tokio::test]
async fn skips_opening_when_short_smart_encoding_fails_during_preflight() {
    let (provider, requests) = fixture(Reply::PreflightPaused, None, "en").await;
    let transcription = provider.transcribe(Recording {
        audio: silent_webm(1).await,
        model: MODEL_SMART.into(),
        language: Some("en".to_owned()),
    });
    let outcome = ENCODING
        .scope((requests.clone(), Failure::Unavailable), transcription)
        .await;
    assert_eq!(outcome.err(), Some(Failure::Unavailable));
    assert_eq!(requests.preflights.load(Ordering::SeqCst), 1);
    assert_eq!(requests.openings.load(Ordering::SeqCst), 0);
    assert_eq!(requests.terminations.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn closes_short_smart_channel_when_concurrent_encoding_fails_or_stalls() {
    for (reply, failure) in [
        (Reply::OpeningPaused, Failure::Unavailable),
        (Reply::OpeningReplyPaused, Failure::Unavailable),
        (Reply::OpeningPaused, Failure::Timeout),
    ] {
        let (provider, requests) = fixture(reply, None, "en").await;
        let transcription = provider.transcribe(Recording {
            audio: silent_webm(60).await,
            model: MODEL_SMART.into(),
            language: Some("en".to_owned()),
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(125),
            ENCODING.scope((requests.clone(), failure), transcription),
        )
        .await
        .expect("WebM preparation outlived the channel deadline");
        assert_eq!(outcome.err(), Some(failure));
        assert_eq!(requests.openings.load(Ordering::SeqCst), 1);
        requests.wait_for_termination().await;
        assert!(requests.upload_times.lock().unwrap()[0].is_empty());
        assert_eq!(requests.terminations.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn prepares_the_next_clip_during_the_current_upload() {
    let (provider, requests) = fixture(Reply::UploadPaused, None, "en").await;
    let mut transcript = Transcript::default();
    let prepare_next = async {
        requests.upload_started.notified().await;
        assert_eq!(requests.openings.load(Ordering::SeqCst), 1);
        assert_eq!(requests.terminations.load(Ordering::SeqCst), 0);
        requests.release_reply.notify_one();
        Ok("ready")
    };
    let prepared = tokio::time::timeout(
        Duration::from_secs(5),
        provider.transcribe_clip(CLIP_NATURAL, "en", &mut transcript, prepare_next),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(prepared, "ready");
    assert_eq!(transcript.text, "First part.");
    requests.assert_complete();
}

#[tokio::test]
async fn returns_short_smart_text_before_termination_replies() {
    let (provider, requests) = fixture(Reply::TerminationDelayed, None, "tr").await;
    let (updates, mut deltas) = tokio::sync::mpsc::channel(1);
    let recording = Recording {
        audio: silent_webm(1).await,
        model: MODEL_SMART.into(),
        language: Some("tr".to_owned()),
    };
    let transcription = provider.transcribe_with(recording, TranscriptionMode::Streaming(updates));
    let consumer = async {
        assert_eq!(deltas.recv().await.as_deref(), Some("First part."));
        requests.wait_for_termination().await;
        tokio::time::timeout(Duration::from_secs(1), deltas.recv())
            .await
            .expect("the stream stayed open while waiting for termination")
    };
    let (transcript, last_delta) = tokio::join!(transcription, consumer);
    assert_eq!(transcript.unwrap().text, "First part.");
    assert_eq!(last_delta, None);
    requests.assert_complete();
}

#[tokio::test]
async fn keeps_preparing_audio_during_slow_termination() {
    let (provider, requests) = fixture(Reply::TerminationDelayed, None, "en").await;
    let mut transcript = Transcript::default();
    let prepare_next = async {
        requests.termination_started.notified().await;
        Ok(Instant::now())
    };
    let prepared_at = provider
        .transcribe_clip(CLIP_NATURAL, "en", &mut transcript, prepare_next)
        .await
        .unwrap();
    assert!(prepared_at.elapsed() > Duration::from_secs(1));
    requests.assert_complete();
}

#[tokio::test]
async fn closes_the_active_session_if_preparation_fails() {
    let (provider, requests) = fixture(FINALS_DELAYED, None, "en").await;
    let mut transcript = Transcript::default();
    let (updates, mut deltas) = tokio::sync::mpsc::channel(1);
    let clip = Clip {
        updates: Some(&updates),
        ..CLIP_NATURAL
    };
    let prepare_next = async {
        assert_eq!(deltas.recv().await.as_deref(), Some("Bugün"));
        Err::<(), _>(Failure::Unavailable)
    };
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        provider.transcribe_clip(clip, "en", &mut transcript, prepare_next),
    )
    .await
    .unwrap();
    assert_eq!(outcome, Err(Failure::Unavailable));
    requests.assert_complete();
}

#[tokio::test]
async fn streams_only_new_finals_before_the_next_reply_across_sessions() {
    let (provider, requests) = fixture(FINALS_DELAYED, None, "tr").await;
    let (updates, mut deltas) = tokio::sync::mpsc::channel(1);
    let dictation = Dictation::new(provider).unwrap();
    let transcription = dictation.transcribe_with(
        silent_webm(181).await,
        Some("gemini-detailed-tr"),
        None,
        TranscriptionMode::Streaming(updates),
    );
    let consumer = async {
        let mut text = String::new();
        for first in ["Bugün", " Bugün"] {
            let delta = deltas.recv().await.unwrap();
            assert_eq!(delta, first);
            text.push_str(&delta);
            requests.release_reply.notify_one();
            let delta = deltas.recv().await.unwrap();
            assert_eq!(delta, " güzel.");
            text.push_str(&delta);
        }
        assert!(deltas.recv().await.is_none());
        text
    };
    let (transcript, text) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(transcription, consumer)
    })
    .await
    .unwrap();
    assert_eq!(transcript.unwrap().text, text);
    assert_eq!(requests.terminations.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn terminates_pending_session_when_stream_consumer_disconnects() {
    for (model, seconds) in [(None, 1), (Some(MODEL_DETAILED), 61)] {
        for direct in [false, true] {
            assert_disconnect_terminates_session(model, seconds, direct).await;
        }
    }
}

async fn assert_disconnect_terminates_session(model: Option<&str>, seconds: usize, direct: bool) {
    let language = (direct || model.is_some()).then_some("en");
    let (provider, requests) = fixture(FINALS_DELAYED, None, language).await;
    let (updates, mut deltas) = tokio::sync::mpsc::channel(1);
    let audio = silent_webm(seconds).await;
    let mode = TranscriptionMode::Streaming(updates);
    let transcription = async {
        if direct {
            let recording = Recording {
                audio,
                model: model.unwrap_or(MODEL_SMART).into(),
                language: Some("en".into()),
            };
            provider.transcribe_with(recording, mode).await
        } else {
            Dictation::new(provider)
                .unwrap()
                .transcribe_with(audio, model, None, mode)
                .await
        }
    };
    let disconnect = async move {
        assert_eq!(deltas.recv().await.as_deref(), Some("Bugün"));
        drop(deltas);
    };
    let (transcript, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(transcription, disconnect)
    })
    .await
    .unwrap();
    assert!(transcript.is_err());
    requests.wait_for_termination().await;
    requests.assert_complete();
}

#[tokio::test]
async fn streams_text_before_the_final_segment_times_arrive() {
    let (provider, requests) = fixture(FINALS_DELAYED, None, "tr").await;
    let (updates, mut deltas) = tokio::sync::mpsc::channel(1);
    let dictation = Dictation::new(provider).unwrap();
    let transcription = dictation.transcribe_with(
        silent_webm(1).await,
        Some("gemini-detailed-tr"),
        None,
        TranscriptionMode::StreamingSegments(updates),
    );
    let consumer = async {
        assert_eq!(deltas.recv().await.as_deref(), Some("Bugün"));
        requests.release_reply.notify_one();
        assert_eq!(deltas.recv().await.as_deref(), Some(" güzel."));
        assert!(deltas.recv().await.is_none());
    };
    let (transcript, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(transcription, consumer)
    })
    .await
    .unwrap();
    let transcript = transcript.unwrap();
    assert_eq!(transcript.text, "Bugün güzel.");
    let timing = transcript.timing.unwrap();
    assert_eq!(timing.segments.len(), 2);
    assert_eq!(timing.segments[0].end, 0.35);
    assert_eq!(timing.segments[1].start, 0.45);
    requests.assert_complete();
}

#[tokio::test]
async fn rejects_a_broken_final_frame_before_contacting_gemini() {
    let (provider, requests) = fixture(Reply::Denied, None, "en").await;
    let dictation = Dictation::new(provider).unwrap();
    for (model, seconds, missing_bytes) in [(MODEL_DETAILED, 185, 5), (MODEL_SMART, 60, 1)] {
        let mut audio = audio::fixtures::silent_flac(seconds).await;
        audio.truncate(audio.len() - missing_bytes);
        let (updates, mut deltas) = tokio::sync::mpsc::channel(1);
        let transcript = dictation
            .transcribe_with(
                audio,
                Some(model),
                None,
                TranscriptionMode::Streaming(updates),
            )
            .await;
        assert_eq!(transcript.err(), Some(Failure::InvalidAudio), "{model}");
        assert!(deltas.recv().await.is_none());
    }
    assert_eq!(requests.key_fetches.load(Ordering::SeqCst), 0);
    assert_eq!(requests.preflights.load(Ordering::SeqCst), 0);
    assert_eq!(requests.openings.load(Ordering::SeqCst), 0);
    assert!(requests.upload_times.lock().unwrap().is_empty());
}

#[tokio::test]
async fn rejects_segment_requests_without_detailed_before_decoding_audio() {
    let (provider, requests) = fixture(Reply::Denied, None, "en").await;
    let dictation = Dictation::new(provider).unwrap();
    for model in [
        None,
        Some("unknown"),
        Some(MODEL_SMART),
        Some(MODEL_NATURAL),
    ] {
        let transcript = dictation
            .transcribe_with(
                Bytes::from_static(b"invalid"),
                model,
                None,
                TranscriptionMode::Segments,
            )
            .await;
        assert_eq!(transcript.err(), Some(Failure::UnsupportedMode));
    }
    assert_eq!(requests.key_fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn offsets_detailed_finals_by_the_actual_silence_cut() {
    let reply = Reply::Finals(
        r#"[[1,["yo/kBAoKCBoGGgQKAiAg"]],[2,["yo/kBBQKEhoQCAAQsK4VGggKBkJ1Z8O8bg=="]],[3,["yo/kBBcKFRoTCNC7GxCg9zYaCQoHZ8O8emVsLg=="]],[4,["close"]]]"#,
        None,
    );
    let (provider, requests) = fixture(reply, None, "tr-TR").await;
    let transcript = Dictation::new(provider)
        .unwrap()
        .transcribe_with(
            silent_webm(181).await,
            Some("gemini-detailed-tr-TR"),
            None,
            TranscriptionMode::Segments,
        )
        .await
        .unwrap();
    assert_eq!(transcript.text, "Bugün güzel. Bugün güzel.");
    let timing = transcript.timing.unwrap();
    assert_eq!(timing.language, "tr-TR");
    assert_eq!(timing.duration, 181.0);
    assert_eq!(timing.segments.len(), 4);
    for (segment, (text, start, end)) in timing.segments.iter().zip([
        ("Bugün", 0.0, 0.35),
        ("güzel.", 0.45, 0.9),
        ("Bugün", 175.025, 175.375),
        ("güzel.", 175.475, 175.925),
    ]) {
        assert_eq!(segment.text, text);
        assert!((segment.start - start).abs() < 1e-9);
        assert!((segment.end - end).abs() < 1e-9);
    }
    assert_eq!(requests.terminations.load(Ordering::SeqCst), 2);
}

async fn assert_single_session(
    model: &'static str,
    recognizer: &'static str,
    seconds: usize,
    chunk_bytes: usize,
    upload_seconds: u64,
) {
    let audio = silent_webm(seconds).await;
    let webm_bytes = audio.len();
    let delay = Duration::from_secs(upload_seconds.saturating_sub(1));
    let (provider, received) = fixture(Reply::Recording(recognizer, delay), None, "en").await;
    let transcript = provider
        .transcribe(Recording {
            audio,
            model: model.into(),
            language: Some("en".to_owned()),
        })
        .await
        .unwrap();

    assert_eq!(transcript.text, "First part.");
    assert_eq!(received.openings.load(Ordering::SeqCst), 1);
    if model == MODEL_SMART && seconds <= 60 {
        received.wait_for_termination().await;
    }
    assert_eq!(received.terminations.load(Ordering::SeqCst), 1);
    let sessions = received.upload_times.lock().unwrap();
    let upload_times = &sessions[0];
    let packets = webm_bytes.div_ceil(chunk_bytes);
    assert_eq!(upload_times.len(), packets + 2);
    let last = upload_times[packets] - upload_times[0];
    let finish = upload_times[packets + 1] - upload_times[packets];
    let tolerance = Duration::from_millis(500);
    assert!(
        last.abs_diff(Duration::from_secs(upload_seconds)) < tolerance,
        "{model} took {last:?}"
    );
    assert!(finish < tolerance, "{finish:?}");
}

#[tokio::test]
async fn sends_short_recordings_without_pacing_on_every_model() {
    for (model, recognizer) in [
        (MODEL_SMART, RECOGNIZER_SMART),
        (MODEL_NATURAL, RECOGNIZER_NATURAL),
        (MODEL_DETAILED, "recognizer"),
    ] {
        assert_single_session(model, recognizer, 30, 128_000, 0).await;
        assert_single_session(model, recognizer, 60, 128_000, 0).await;
    }
}

#[test]
fn switches_to_model_upload_settings_only_after_one_minute() {
    let boundary = 60 * audio::BYTES_PER_SECOND as u64;
    for (model, chunk_bytes, speed) in [
        (UploadSettings::SMART, 24_000, Some(6)),
        (UploadSettings::NATURAL, 64_000, Some(4)),
        (UploadSettings::DETAILED, 64_000, None),
    ] {
        let short = model.for_recording(boundary);
        assert_eq!(short.chunk_bytes, 128_000);
        assert_eq!(short.speed, None);
        let long = model.for_recording(boundary + 2);
        assert_eq!(long.chunk_bytes, chunk_bytes);
        assert_eq!(long.speed, speed);
    }
}

#[tokio::test]
async fn transcribes_three_minutes_in_one_smart_session() {
    assert_single_session(MODEL_SMART, RECOGNIZER_SMART, 180, 24_000, 30).await;
}

#[tokio::test]
async fn transcribes_three_minutes_in_one_natural_session() {
    assert_single_session(MODEL_NATURAL, RECOGNIZER_NATURAL, 180, 64_000, 45).await;
}

#[tokio::test]
async fn transcribes_three_minutes_in_one_detailed_session() {
    assert_single_session(MODEL_DETAILED, "recognizer", 180, 64_000, 0).await;
}

#[tokio::test]
async fn joins_sessions_after_three_minutes_for_every_model() {
    let audio = silent_webm(181).await;
    let first_silent_cut = Duration::from_millis(175_025);
    let tail_duration = Duration::from_secs(181) - first_silent_cut;
    for (model, recognizer, delay, tail_upload) in [
        (MODEL_SMART, RECOGNIZER_SMART, 30, tail_duration / 6),
        (MODEL_NATURAL, RECOGNIZER_NATURAL, 45, tail_duration / 4),
        (MODEL_DETAILED, "recognizer", 0, Duration::ZERO),
    ] {
        let reply = Reply::Recording(recognizer, Duration::from_secs(delay));
        let (provider, received) = fixture(reply, None, "en").await;
        let transcript = provider
            .transcribe(Recording {
                audio: audio.clone(),
                model: model.into(),
                language: Some("en".to_owned()),
            })
            .await
            .unwrap();
        assert_eq!(transcript.text, "First part. First part.", "{model}");
        assert_eq!(received.openings.load(Ordering::SeqCst), 2, "{model}");
        assert_eq!(received.terminations.load(Ordering::SeqCst), 2, "{model}");
        let sessions = received.upload_times.lock().unwrap();
        let tail = &sessions[1];
        let elapsed = tail[tail.len() - 2] - tail[0];
        assert!(
            elapsed.abs_diff(tail_upload) < Duration::from_millis(350),
            "{model} uploaded the last part in {elapsed:?}"
        );
    }
}

#[tokio::test]
async fn sends_smart_only_the_language_from_the_request_or_model_suffix() {
    let audio = silent_webm(1).await;
    for (model, hint, expected) in [
        (MODEL_SMART, None, None),
        ("unknown", None, None),
        ("gemini-smart-fr", None, Some("fr")),
        ("gemini-smart-fr", Some("es"), Some("es")),
    ] {
        let reply = Reply::Recording(RECOGNIZER_SMART, Duration::ZERO);
        let (provider, requests) = fixture(reply, None, expected).await;
        let dictation = Dictation::new(provider)
            .unwrap()
            .with_language(parse_language("tr").unwrap());
        let language = hint.map(|code| parse_language(code).unwrap());
        let transcript = dictation
            .transcribe(audio.clone(), Some(model), language)
            .await
            .unwrap();
        assert_eq!(transcript.text, "First part.");
        requests.wait_for_termination().await;
        requests.assert_complete();
    }
}

#[tokio::test]
async fn uses_the_recognizer_language_and_word_parts_for_each_gemini_model() {
    let audio = silent_webm(1).await;
    for (model, recognizer, language, word_parts) in [
        (None, RECOGNIZER_SMART, None, None),
        (Some("gemini-smart-en"), RECOGNIZER_SMART, Some("en"), None),
        (Some("gemini-natural"), RECOGNIZER_NATURAL, Some("tr"), None),
        (
            Some("gemini-detailed"),
            "recognizer",
            Some("tr"),
            Some(vec!["▁first".to_owned(), "▁part".to_owned()]),
        ),
    ] {
        let (provider, received) =
            fixture(Reply::Recording(recognizer, Duration::ZERO), None, language).await;
        let dictation = Dictation::new(provider)
            .unwrap()
            .with_language(parse_language("tr").unwrap());
        let transcript = dictation
            .transcribe(audio.clone(), model, None)
            .await
            .unwrap();
        assert_eq!(transcript.text, "First part.");
        assert_eq!(transcript.word_parts, word_parts, "{model:?}");
        received.wait_for_termination().await;
        received.assert_complete();
    }
}

impl Gemini {
    async fn transcribe_clip<T>(
        &self,
        clip: Clip<'_>,
        language: &str,
        transcript: &mut Transcript,
        prepare_next: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        self.start_channel(Some(language), None)
            .await?
            .transcribe_clip(clip, transcript, prepare_next)
            .await
    }

    async fn transcribe_sample(
        &self,
        language: &str,
        transcript: &mut Transcript,
    ) -> Result<(), Failure> {
        self.transcribe_clip(
            CLIP_NATURAL,
            language,
            transcript,
            std::future::ready(Ok(())),
        )
        .await
    }
}

#[tokio::test]
async fn refreshes_a_rejected_web_key_on_the_next_request_without_replaying_audio() {
    let (provider, received) = fixture(Reply::KeyRejected, None, "en").await;
    let mut transcript = Transcript::default();
    let first = provider.transcribe_sample("en", &mut transcript).await;
    assert_eq!(first, Err(Failure::Authentication));
    assert!(received.upload_times.lock().unwrap().is_empty());
    provider
        .transcribe_sample("en", &mut transcript)
        .await
        .unwrap();
    assert_eq!(received.key_fetches.load(Ordering::SeqCst), 2);
    assert_eq!(received.upload_times.lock().unwrap()[0].len(), 3);
    assert_eq!(transcript.text, "First part.");
}

#[tokio::test]
async fn sends_config_audio_and_finish_and_reads_the_channel() {
    let (provider, received) = fixture(Reply::Plain, None, "en").await;
    let mut transcript = Transcript::default();
    provider
        .transcribe_sample("en", &mut transcript)
        .await
        .unwrap();
    assert_eq!(transcript.text, "First part.");
    assert!(transcript.word_parts.is_none());
    received.assert_complete();
}

#[tokio::test]
async fn rejects_incomplete_or_oversized_replies_and_closes_the_channel() {
    for reply in [Reply::Gap, Reply::Oversized] {
        let (provider, received) = fixture(reply, None, "en").await;
        let mut transcript = Transcript::default();
        let outcome = provider.transcribe_sample("en", &mut transcript).await;
        assert_eq!(outcome, Err(Failure::Upstream));
        received.assert_complete();
    }
}

#[tokio::test]
async fn uses_the_captured_user_agent_with_an_explicit_session() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(file, "SAPISID=sample; __Secure-1PSID=example").unwrap();
    let (provider, received) = fixture(Reply::Gzip, Some(file.path()), "en").await;
    let mut transcript = Transcript::default();
    provider
        .transcribe_sample("en", &mut transcript)
        .await
        .unwrap();
    received.assert_complete();
}

#[tokio::test]
async fn preserves_the_regional_language_and_decodes_gzip() {
    let (provider, _) = fixture(Reply::Gzip, None, "en-US").await;
    let mut transcript = Transcript::default();
    provider
        .transcribe_sample("en-US", &mut transcript)
        .await
        .unwrap();
    assert_eq!(transcript.text, "First part.");
}

#[tokio::test]
async fn stops_before_opening_a_channel_when_preflight_fails() {
    let (provider, received) = fixture(Reply::Denied, None, "en").await;
    let mut transcript = Transcript::default();
    let outcome = provider.transcribe_sample("en", &mut transcript).await;
    assert_eq!(outcome, Err(Failure::Authentication));
    assert_eq!(received.preflights.load(Ordering::SeqCst), 1);
    assert_eq!(received.openings.load(Ordering::SeqCst), 0);
    assert!(received.upload_times.lock().unwrap().is_empty());
}

#[tokio::test]
async fn keeps_the_transcript_when_termination_fails_or_times_out() {
    for reply in [Reply::TerminationFailed, Reply::TerminationDelayed] {
        let (provider, received) = fixture(reply, None, "en").await;
        let mut transcript = Transcript::default();
        provider
            .transcribe_sample("en", &mut transcript)
            .await
            .unwrap();
        assert_eq!(transcript.text, "First part.");
        received.assert_complete();
    }
}
