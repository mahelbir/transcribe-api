use reqwest::{Client, Method, Response, multipart};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::net::TcpListener;
use transcribe_api::{
    dictation::{
        Dictation, DictationError, Provider, Recording, Transcript, TranscriptSegment,
        TranscriptTiming, TranscriptionMode, parse_language,
    },
    gemini::Gemini,
    openai, router_with_api_key,
};

const AUDIO: &[u8] = b"\x00\xff\r\n\x80\x00";
const TRANSCRIPTIONS: &str = "/openai/v1/audio/transcriptions";
const MODELS: &str = "/openai/v1/models";

struct SampleProvider;

impl Provider for SampleProvider {
    const ID: &'static str = "sample";
    const MODEL_DEFAULT: &'static str = "sample-clean";
    const MODELS_ADDITIONAL: &'static [&'static str] = &["sample-clean-detailed"];

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        match recording.audio.as_ref() {
            AUDIO => Ok(Transcript {
                text: format!("{} {}", recording.model, recording.language.unwrap()),
                word_parts: Some(vec!["söz".into()]),
                ..Default::default()
            }),
            b"busy" => Err(DictationError::RateLimited),
            b"expired" => Err(DictationError::Authentication),
            _ => Err(DictationError::InvalidAudio),
        }
    }

    async fn transcribe_with(
        &self,
        recording: Recording,
        mode: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        if let TranscriptionMode::Streaming(updates) = mode {
            updates.send("İlk".into()).await.unwrap();
            if recording.audio == "timeout" {
                return Err(DictationError::Timeout);
            }
            updates.send(" söz.".into()).await.unwrap();
        } else if !matches!(mode, TranscriptionMode::Segments) {
            return self.transcribe(recording).await;
        }
        Ok(Transcript {
            text: "İlk söz.".into(),
            timing: Some(TranscriptTiming {
                language: recording.language.unwrap(),
                duration: 2.5,
                segments: vec![TranscriptSegment {
                    start: 0.5,
                    end: 2.0,
                    text: "İlk söz.".into(),
                }],
            }),
            ..Default::default()
        })
    }
}

async fn serve(provider: impl Provider) -> String {
    let dictation = Dictation::new(provider)
        .unwrap()
        .with_language(parse_language("fr").unwrap());
    let app = router_with_api_key(Arc::new(dictation), openai::router(), Some("test-key"));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

async fn upload(
    base: &str,
    audio: &'static [u8],
    fields: &[(&'static str, &'static str)],
) -> Response {
    let mut form = multipart::Form::new().part("file", multipart::Part::bytes(audio));
    for &(name, content) in fields {
        form = form.text(name, content);
    }
    Client::new()
        .post(format!("{base}{TRANSCRIPTIONS}"))
        .bearer_auth("test-key")
        .header("origin", "null")
        .multipart(form)
        .send()
        .await
        .unwrap()
}

async fn assert_json(response: Response, http_status: u16, expected: Value) {
    assert_eq!(response.status(), http_status);
    assert_eq!(response.headers()["content-type"], "application/json");
    assert_eq!(response.json::<Value>().await.unwrap(), expected);
}

#[tokio::test]
async fn keeps_health_public_and_rejects_missing_wrong_and_duplicate_credentials() {
    let base = serve(SampleProvider).await;
    let client = Client::new();
    let health = client.get(&base).send().await.unwrap();
    assert_json(health, 200, json!({"status":"ok"})).await;
    for request in [
        client.get(format!("{base}{MODELS}")),
        client
            .post(format!("{base}{TRANSCRIPTIONS}"))
            .bearer_auth("wrong"),
        client
            .get(format!("{base}{MODELS}"))
            .bearer_auth("test-key")
            .bearer_auth("test-key"),
    ] {
        let response = request.header("origin", "null").send().await.unwrap();
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
        assert_eq!(response.headers()["access-control-allow-origin"], "*");
        assert_json(
            response,
            401,
            json!({"error":{
                "message":"Set your app's API key to match TRANSCRIBE_API_KEY on the server.",
                "type":"authentication_error","code":"invalid_api_key"
            }}),
        )
        .await;
    }
}

#[tokio::test]
async fn lists_gemini_models_locally_in_registration_order() {
    let base = serve(Gemini::new(None).unwrap()).await;
    let response = Client::new()
        .get(format!("{base}{MODELS}"))
        .header("authorization", "bEaReR test-key")
        .send()
        .await
        .unwrap();
    assert_json(
        response,
        200,
        json!({"object":"list","data":[
            {"id":"gemini-smart","created":0,"object":"model","owned_by":"gemini"},
            {"id":"gemini-natural","created":0,"object":"model","owned_by":"gemini"},
            {"id":"gemini-detailed","created":0,"object":"model","owned_by":"gemini"}
        ]}),
    )
    .await;
}

#[tokio::test]
async fn allows_preflight_and_exposes_only_ignored_names_with_plain_text() {
    let base = serve(SampleProvider).await;
    let preflight = Client::new()
        .request(Method::OPTIONS, format!("{base}{TRANSCRIPTIONS}"))
        .header("origin", "null")
        .header("access-control-request-method", "POST")
        .header(
            "access-control-request-headers",
            "authorization, content-type",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), 200);
    let headers = preflight.headers();
    assert_eq!(headers["access-control-allow-origin"], "*");
    assert_eq!(headers["access-control-allow-methods"], "GET,HEAD,POST");
    assert_eq!(
        headers["access-control-allow-headers"],
        "authorization,content-type"
    );
    assert!(!headers.contains_key("access-control-allow-credentials"));
    assert_eq!(preflight.text().await.unwrap(), "");
    let response = upload(
        &base,
        AUDIO,
        &[
            ("response_format", "text"),
            ("keywords[]", "one"),
            ("keywords[]", "two"),
            ("temperature", "0.2"),
            ("prompt", "private"),
        ],
    )
    .await;
    assert_eq!(response.status(), 200);
    let headers = response.headers();
    assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
    assert_eq!(headers["access-control-allow-origin"], "*");
    assert_eq!(
        headers["access-control-expose-headers"],
        "x-ignored-parameters"
    );
    assert_eq!(
        headers["x-ignored-parameters"],
        "prompt, temperature, keywords"
    );
    assert_eq!(response.text().await.unwrap(), "sample-clean fr");
}

#[tokio::test]
async fn preserves_binary_uploads_and_prioritizes_language_then_suffix_then_default() {
    let base = serve(SampleProvider).await;
    for (fields, expected) in [
        (vec![], "sample-clean fr"),
        (vec![("model", "unknown-en")], "sample-clean fr"),
        (
            vec![("model", "sample-clean-detailed-en-US")],
            "sample-clean-detailed en-US",
        ),
        (
            vec![("language", "tr"), ("model", "sample-clean-en")],
            "sample-clean tr",
        ),
        (
            vec![("model", "unknown"), ("languages[]", "de")],
            "sample-clean de",
        ),
    ] {
        let response = upload(&base, AUDIO, &fields).await;
        assert!(!response.headers().contains_key("x-ignored-parameters"));
        assert_json(response, 200, json!({"text":expected,"word_parts":["söz"]})).await;
    }
}

#[tokio::test]
async fn returns_segment_times_and_effective_language_in_verbose_json() {
    let base = serve(SampleProvider).await;
    let response = upload(
        &base,
        AUDIO,
        &[
            ("model", "sample-clean-tr"),
            ("response_format", "verbose_json"),
            ("timestamp_granularities[]", "segment"),
        ],
    )
    .await;
    assert_json(
        response,
        200,
        json!({
            "text":"İlk söz.","duration":2.5,"language":"tr",
            "segments":[{"id":0,"start":0.5,"end":2.0,"text":"İlk söz."}]
        }),
    )
    .await;
}

#[tokio::test]
async fn distinguishes_bad_input_from_provider_limits() {
    let base = serve(SampleProvider).await;
    for (audio, model, http_status, category, code, param, message) in [
        (
            AUDIO,
            "sample-clean-007",
            400,
            "invalid_request_error",
            "invalid_parameter",
            Some("model"),
            "Use a language code such as en or en-US.",
        ),
        (
            b"",
            "",
            400,
            "invalid_request_error",
            "invalid_parameter",
            Some("file"),
            "Audio file is required.",
        ),
        (
            b"busy",
            "",
            429,
            "rate_limit_error",
            "rate_limit_exceeded",
            None,
            "Too many requests. Try again later.",
        ),
    ] {
        let response = upload(&base, audio, &[("model", model)]).await;
        let body = json!({"error":{"message":message,"code":code,"type":category,"param":param}});
        assert_json(response, http_status, body).await;
    }
}

#[tokio::test]
async fn distinguishes_provider_authentication_from_unsupported_modes() {
    let base = serve(SampleProvider).await;
    for (response, http_status, expected) in [
        (
            upload(&base, b"expired", &[]).await,
            502,
            json!({"code":"provider_authentication_error","type":"server_error","param":null}),
        ),
        (
            upload(&base, AUDIO, &[("response_format", "verbose_json")]).await,
            400,
            json!({"code":"invalid_parameter","type":"invalid_request_error","param":"model"}),
        ),
    ] {
        assert_eq!(response.status(), http_status);
        assert_eq!(response.headers()["content-type"], "application/json");
        let mut body = response.json::<Value>().await.unwrap();
        let message = body["error"]
            .as_object_mut()
            .unwrap()
            .remove("message")
            .unwrap();
        assert!(!message.as_str().unwrap().trim().is_empty());
        assert_eq!(body, json!({"error":expected}));
    }
}

#[tokio::test]
async fn streams_exact_deltas_then_completion_or_a_terminal_error() {
    let base = serve(SampleProvider).await;
    for (audio, remaining) in [
        (
            AUDIO,
            concat!(
                "data: {\"delta\":\" söz.\",\"type\":\"transcript.text.delta\"}\n\n",
                "data: {\"text\":\"İlk söz.\",\"type\":\"transcript.text.done\"}\n\n"
            ),
        ),
        (
            b"timeout",
            concat!(
                "data: {\"error\":{\"code\":\"timeout\",\"message\":\"Transcription timed out.\",",
                "\"param\":null,\"type\":\"server_error\"}}\n\n"
            ),
        ),
    ] {
        let response = upload(&base, audio, &[("stream", "true")]).await;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let first = "data: {\"delta\":\"İlk\",\"type\":\"transcript.text.delta\"}\n\n";
        assert_eq!(
            response.text().await.unwrap(),
            format!("{first}{remaining}")
        );
    }
}
