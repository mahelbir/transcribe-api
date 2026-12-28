use std::sync::Arc;

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderMap, HeaderName, Method, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use reqwest::{Client, multipart};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};
use transcribe_api::{
    ApiFormat,
    dictation::{
        Dictation, DictationError, LANGUAGE_DEFAULT, Provider, Recording, Transcript,
        TranscriptSegment, TranscriptTiming, TranscriptionMode, parse_language,
    },
    openai, router, router_with_api_key,
};

struct OtherProvider;

struct TimedProvider;

impl Provider for TimedProvider {
    const ID: &'static str = "timed";
    const MODEL_DEFAULT: &'static str = "timed-clean";

    async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
        unreachable!()
    }

    async fn transcribe_with(
        &self,
        recording: Recording,
        mode: TranscriptionMode,
    ) -> Result<Transcript, DictationError> {
        assert!(matches!(mode, TranscriptionMode::Segments));
        Ok(Transcript {
            text: "Bugün.".into(),
            timing: Some(TranscriptTiming {
                duration: 2.0,
                language: recording.language.unwrap(),
                segments: vec![TranscriptSegment {
                    start: 0.25,
                    end: 1.5,
                    text: "Bugün.".into(),
                }],
            }),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn requires_an_explicit_registered_model_even_when_the_default_supports_segments() {
    let dictation = Dictation::new(TimedProvider).unwrap();
    for model_id in [None, Some(""), Some("  "), Some("whisper-1")] {
        let transcript = dictation
            .transcribe_with("sample".into(), model_id, None, TranscriptionMode::Segments)
            .await;
        assert!(matches!(transcript, Err(DictationError::UnsupportedMode)));
    }
}

#[tokio::test]
async fn returns_provider_timing_with_the_effective_language() {
    let transcript = Dictation::new(TimedProvider)
        .unwrap()
        .transcribe_with(
            "sample".into(),
            Some("timed-clean-en"),
            Some(parse_language("tr").unwrap()),
            TranscriptionMode::Segments,
        )
        .await
        .unwrap();
    let timing = transcript.timing.unwrap();
    assert_eq!(timing.language, "tr");
    assert_eq!(timing.duration, 2.0);
    let [segment] = timing.segments.as_slice() else {
        panic!("Expected one segment");
    };
    assert_eq!((segment.start, segment.end), (0.25, 1.5));
    assert_eq!(segment.text, transcript.text);
}

#[tokio::test]
async fn rejects_segments_before_transcribing_with_an_unsupported_provider() {
    let dictation = Dictation::new(AmbiguousProvider).unwrap();
    let transcript = dictation
        .transcribe_with(
            "sample".into(),
            Some(AmbiguousProvider::MODEL_DEFAULT),
            None,
            TranscriptionMode::Segments,
        )
        .await;
    assert!(matches!(transcript, Err(DictationError::UnsupportedMode)));
}

#[tokio::test]
async fn releases_the_upload_before_calling_a_byte_based_provider() {
    struct FileObserver(std::fs::File);

    impl Provider for FileObserver {
        const ID: &'static str = "observer";
        const MODEL_DEFAULT: &'static str = "observer-test";

        async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
            assert_eq!(recording.audio, "sample");
            self.0.try_lock().expect("the upload is still open");
            Ok(Transcript::default())
        }
    }

    let upload = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(upload.path(), "sample").unwrap();
    let file = upload.reopen().unwrap();
    file.try_lock().unwrap();
    let provider = FileObserver(upload.reopen().unwrap());
    provider
        .transcribe_file(
            Recording {
                audio: file,
                language: Some("en".into()),
                model: FileObserver::MODEL_DEFAULT.into(),
            },
            TranscriptionMode::Standard,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn streams_the_final_text_once_for_a_provider_without_updates() {
    let dictation = Dictation::new(OtherProvider).unwrap();
    let (updates, mut reader) = tokio::sync::mpsc::channel(2);
    let transcript = dictation
        .transcribe_with(
            "sample".into(),
            Some("other-provider-natural-en-US"),
            None,
            TranscriptionMode::Streaming(updates),
        )
        .await
        .unwrap();
    assert_eq!(transcript.text, "Today, sorry, tomorrow.");
    assert_eq!(reader.recv().await, Some(transcript.text));
    assert_eq!(reader.recv().await, None);
}

#[tokio::test]
async fn stops_pending_transcription_when_the_stream_reader_disconnects() {
    struct PendingProvider;

    impl Provider for PendingProvider {
        const ID: &'static str = "pending";
        const MODEL_DEFAULT: &'static str = "pending-default";

        async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
            std::future::pending().await
        }
    }

    let dictation = Dictation::new(PendingProvider).unwrap();
    let (updates, reader) = tokio::sync::mpsc::channel(1);
    let transcription = dictation.transcribe_with(
        "sample".into(),
        None,
        None,
        TranscriptionMode::Streaming(updates),
    );
    tokio::pin!(transcription);
    tokio::select! {
        biased;
        _ = &mut transcription => panic!("Expected pending transcription"),
        _ = std::future::ready(()) => drop(reader),
    }
    let transcript = tokio::time::timeout(std::time::Duration::from_secs(1), transcription)
        .await
        .unwrap();
    assert!(matches!(transcript, Err(DictationError::Unavailable)));
}

async fn upload_sample(
    client: &Client,
    base: &str,
    model: Option<&'static str>,
    language: Option<&'static str>,
) -> reqwest::Response {
    let mut form = multipart::Form::new().text("file", "sample");
    if let Some(model) = model {
        form = form.text("model", model);
    }
    if let Some(language) = language {
        form = form.text("language", language);
    }
    client
        .post(format!("{base}/openai/v1/audio/transcriptions"))
        .multipart(form)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn all_formats_use_the_default_for_unknown_models_and_keep_the_language() {
    let base = serve_with("en-US").await;
    let client = Client::new();
    for model in ["unlisted", "whisper-1", "gemini-smart"] {
        let response = upload_sample(&client, &base, Some(model), Some("en")).await;
        assert_eq!(response.json::<Value>().await.unwrap()["text"], "Tomorrow.");
        let alternate = client
            .post(format!("{base}/demo/v1/audio/transcriptions"))
            .header("model", model)
            .header("language", "en")
            .body("sample")
            .send()
            .await
            .unwrap();
        assert_eq!(alternate.text().await.unwrap(), "Transcript: Tomorrow.");
    }
}

#[tokio::test]
async fn routes_a_registered_whisper_model_to_its_provider() {
    struct Whisper;

    impl Provider for Whisper {
        const ID: &'static str = "whisper";
        const MODEL_DEFAULT: &'static str = "whisper-1";

        async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
            Ok(Transcript {
                text: recording.model.to_owned(),
                ..Default::default()
            })
        }
    }

    let dictation = Dictation::new(OtherProvider)
        .unwrap()
        .with_provider(Whisper)
        .unwrap();
    let base = serve_dictation(dictation).await;
    let response = upload_sample(&Client::new(), &base, Some("whisper-1"), None).await;
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"text":"whisper-1"})
    );
}

#[tokio::test]
async fn forwards_three_simultaneous_requests_to_the_provider() {
    struct ConcurrentProvider(tokio::sync::Barrier);

    impl Provider for ConcurrentProvider {
        const ID: &'static str = "concurrent";
        const MODEL_DEFAULT: &'static str = "concurrent-test";

        async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
            self.0.wait().await;
            Ok(Transcript::default())
        }
    }

    let provider = ConcurrentProvider(tokio::sync::Barrier::new(3));
    let base = serve_dictation(Dictation::new(provider).unwrap()).await;
    let client = Client::new();
    let upload = || upload_sample(&client, &base, None, None);
    let requests = async { tokio::join!(upload(), upload(), upload()) };
    let (first, second, third) = tokio::time::timeout(std::time::Duration::from_secs(5), requests)
        .await
        .unwrap();
    for response in [first, second, third] {
        assert_eq!(response.status(), 200);
    }
}

impl Provider for OtherProvider {
    const ID: &'static str = "other-provider";
    const MODEL_DEFAULT: &'static str = "other-provider-clean";
    const MODELS_ADDITIONAL: &'static [&'static str] = &["other-provider-natural"];

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        if recording.audio == "busy" {
            return Err(DictationError::RateLimited);
        }
        let text = match (
            recording.model.as_str(),
            recording.language.as_deref(),
            recording.audio.as_ref(),
        ) {
            (Self::MODEL_DEFAULT, Some("en"), b"sample") => "Tomorrow.",
            ("other-provider-natural", Some("en-US"), b"sample") => "Today, sorry, tomorrow.",
            _ => return Err(DictationError::InvalidAudio),
        };
        Ok(Transcript {
            text: text.to_owned(),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn uses_the_configured_language_without_a_hint_or_model_suffix() {
    let base = serve_with("en-US").await;
    let response = upload_sample(&Client::new(), &base, Some("other-provider-natural"), None).await;
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"text":"Today, sorry, tomorrow."})
    );
}

#[tokio::test]
async fn accepts_model_languages_and_prioritizes_explicit_fields_in_any_order() {
    let base = serve().await;
    let client = Client::new();
    for form in [
        multipart::Form::new().text("model", "other-provider-natural-en-US"),
        multipart::Form::new()
            .text("language", "en-US")
            .text("model", "other-provider-natural-fr"),
        multipart::Form::new()
            .text("model", "other-provider-natural-fr")
            .text("languages[]", "en-US"),
        multipart::Form::new()
            .text("model", "other-provider-natural")
            .text("language", "en-US"),
    ] {
        let body: Value = client
            .post(format!("{base}/openai/v1/audio/transcriptions"))
            .multipart(form.text("file", "sample"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body, json!({"text":"Today, sorry, tomorrow."}));
    }
    for model in ["other-provider-natural-", "other-provider-natural-007"] {
        let response = upload_sample(&client, &base, Some(model), None).await;
        assert_eq!(response.status(), 400);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["param"], "model");
    }
}

async fn serve() -> String {
    serve_with(LANGUAGE_DEFAULT).await
}

async fn serve_with(language: &str) -> String {
    serve_dictation(
        Dictation::new(OtherProvider)
            .unwrap()
            .with_language(parse_language(language).unwrap()),
    )
    .await
}

async fn serve_dictation(dictation: Dictation) -> String {
    serve_app(router(Arc::new(dictation), api_formats())).await
}

async fn transcribe_demo(
    State(dictation): State<Arc<Dictation>>,
    headers: HeaderMap,
    body: Body,
) -> Result<String, StatusCode> {
    let audio = to_bytes(body, 2 * 1024 * 1024)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let hint = |name: &str| headers.get(name).and_then(|header| header.to_str().ok());
    let language = hint("language")
        .map(parse_language)
        .transpose()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let transcript = dictation
        .transcribe(audio, hint("model"), language)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(format!("Transcript: {}", transcript.text))
}

fn demo_format(base_path: &'static str, routes: Router<Arc<Dictation>>) -> ApiFormat {
    ApiFormat {
        base_path,
        routes,
        cors: CorsLayer::new()
            .allow_origin(Any)
            .allow_methods([Method::POST])
            .allow_headers([header::AUTHORIZATION, HeaderName::from_static("model")])
            .expose_headers([HeaderName::from_static("x-demo")]),
        unauthorized: || "Key required".into_response(),
    }
}

fn api_formats() -> [ApiFormat; 2] {
    let routes = Router::new().route("/audio/transcriptions", post(transcribe_demo));
    [openai::router(), demo_format("/demo/v1", routes)]
}

async fn serve_app(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn requires_the_api_key_for_other_methods_at_the_health_path() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let apis = demo_format("/", Router::new().route("/", post(async || "accepted")));
    let base = serve_app(router_with_api_key(dictation, apis, Some("test-key"))).await;
    let client = Client::new();
    assert_eq!(client.get(&base).send().await.unwrap().status(), 200);
    assert_eq!(client.head(&base).send().await.unwrap().status(), 200);
    assert_eq!(client.post(&base).send().await.unwrap().status(), 401);
    let response = client
        .post(&base)
        .bearer_auth("test-key")
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "accepted");
}

#[tokio::test]
async fn protects_a_root_formats_custom_fallback() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let root = demo_format("/", Router::new().fallback(async || "custom"));
    let nested = demo_format("/nested", Router::new().fallback(async || "nested"));
    let base = serve_app(router_with_api_key(dictation, [root, nested], Some("test"))).await;
    let client = Client::new();
    let request = || client.get(format!("{base}/unknown"));
    assert_eq!(request().send().await.unwrap().status(), 401);
    let response = request().bearer_auth("test").send().await.unwrap();
    assert_eq!(response.text().await.unwrap(), "custom");
    let nested = client
        .get(format!("{base}/nested/unknown"))
        .bearer_auth("test")
        .send()
        .await
        .unwrap();
    assert_eq!(nested.text().await.unwrap(), "nested");
    assert_eq!(client.get(base).send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn shares_a_prefix_between_formats_with_distinct_routes() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let demo = demo_format(
        "/openai/v1",
        Router::new().route("/demo", post(async || "hello")),
    );
    let base = serve_app(router_with_api_key(
        dictation,
        [openai::router(), demo],
        Some("test"),
    ))
    .await;
    let client = Client::new();
    let request = || client.post(format!("{base}/openai/v1/demo"));
    assert_eq!(
        request().send().await.unwrap().text().await.unwrap(),
        "Key required"
    );
    let response = request().bearer_auth("test").send().await.unwrap();
    assert_eq!(response.text().await.unwrap(), "hello");
    let models = client
        .get(format!("{base}/openai/v1/models"))
        .bearer_auth("test")
        .send()
        .await
        .unwrap();
    assert_eq!(models.status(), 200);
}

#[tokio::test]
async fn protects_unknown_paths_with_the_matching_format_or_a_neutral_response() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let base = serve_app(router_with_api_key(dictation, api_formats(), Some("test"))).await;
    let client = Client::new();
    for path in [
        "/demo/v1",
        "/demo/v1/",
        "/demo/v1/unknown",
        "/openai/v1/unknown",
        "/other",
    ] {
        let response = client.get(format!("{base}{path}")).send().await.unwrap();
        assert_eq!(response.status(), 401, "{path}");
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
        if path.starts_with("/demo") {
            assert_eq!(response.text().await.unwrap(), "Key required");
        } else if path.starts_with("/openai") {
            let body: Value = response.json().await.unwrap();
            assert_eq!(body["error"]["code"], "invalid_api_key");
        } else {
            assert_eq!(response.text().await.unwrap(), "");
        }
    }
}

#[tokio::test]
async fn keeps_preflights_and_authentication_errors_specific_to_each_format() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let base = serve_app(router_with_api_key(
        dictation,
        api_formats(),
        Some("secret"),
    ))
    .await;
    let client = Client::new();
    for (path, methods, allowed, exposed) in [
        ("/demo/v1", "POST", "authorization,model", "x-demo"),
        (
            "/openai/v1",
            "GET,HEAD,POST",
            "authorization,content-type",
            "x-ignored-parameters",
        ),
    ] {
        let endpoint = format!("{base}{path}/audio/transcriptions");
        let preflight = client
            .request(Method::OPTIONS, &endpoint)
            .header("origin", "null")
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", allowed)
            .send()
            .await
            .unwrap();
        assert_eq!(preflight.status(), 200);
        assert_eq!(preflight.headers()["access-control-allow-methods"], methods);
        assert_eq!(preflight.headers()["access-control-allow-headers"], allowed);
        let response = client
            .post(&endpoint)
            .header("origin", "null")
            .bearer_auth("wrong")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
        assert_eq!(response.headers()["access-control-expose-headers"], exposed);
        if path == "/demo/v1" {
            assert_eq!(response.text().await.unwrap(), "Key required");
        } else {
            let body: Value = response.json().await.unwrap();
            assert_eq!(body["error"]["code"], "invalid_api_key");
        }
    }
    let health = client
        .get(base)
        .header("origin", "null")
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), 200);
    assert!(
        !health
            .headers()
            .contains_key("access-control-expose-headers")
    );
}

#[tokio::test]
async fn authenticates_desktop_requests_across_api_formats() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let api_key = "test-only-key";
    let base = serve_app(router_with_api_key(dictation, api_formats(), Some(api_key))).await;
    let client = Client::new();
    let demo = || client.post(format!("{base}/demo/v1/audio/transcriptions"));
    assert_eq!(demo().send().await.unwrap().status(), 401);
    let response = demo()
        .bearer_auth(api_key)
        .header("origin", "null")
        .body("sample")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    let response = client
        .post(format!("{base}/openai/v1/audio/transcriptions"))
        .bearer_auth(api_key)
        .header("origin", "null")
        .multipart(multipart::Form::new().text("file", "sample"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"text":"Tomorrow."})
    );
}

#[tokio::test]
async fn serves_one_provider_through_two_independent_formats() {
    let base = serve().await;
    let client = Client::new();
    let endpoint = format!("{base}/openai/v1/audio/transcriptions");
    let json_body: Value = client
        .post(&endpoint)
        .multipart(multipart::Form::new().text("file", "sample"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(json_body, json!({"text":"Tomorrow."}));
    let plain = client
        .post(&endpoint)
        .multipart(
            multipart::Form::new()
                .text("model", "other-provider-natural")
                .text("response_format", "text")
                .text("temperature", "0.00e-4")
                .text("language", "en-US")
                .part("file", multipart::Part::bytes(b"sample".to_vec())),
        )
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(plain, "Today, sorry, tomorrow.");
    let current: Value = client
        .post(&endpoint)
        .multipart(
            multipart::Form::new()
                .text("model", "gpt-transcribe")
                .text("languages[]", "en")
                .text("file", "sample"),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(current, json!({"text":"Tomorrow."}));
    let alternate = client
        .post(format!("{base}/demo/v1/audio/transcriptions"))
        .body("sample")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(alternate, "Transcript: Tomorrow.");
}

#[tokio::test]
async fn maps_provider_limits_and_only_advertises_available_models() {
    let base = serve().await;
    let client = Client::new();
    let models: Value = client
        .get(format!("{base}/openai/v1/models"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["data"].as_array().unwrap().len(), 2);
    assert_eq!(models["data"][0]["id"], "other-provider-clean");
    for model in ["other-provider-clean", "other-words"] {
        let response = client
            .post(format!("{base}/openai/v1/audio/transcriptions"))
            .multipart(
                multipart::Form::new()
                    .text("file", "busy")
                    .text("model", model),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 429);
        assert!(response.json::<Value>().await.unwrap()["error"]["message"].is_string());
    }
}

#[tokio::test]
async fn accepts_browser_origins_on_every_api_format_and_the_health_check() {
    let base = serve().await;
    let client = Client::new();
    for request in [
        client.get(&base),
        client.get(format!("{base}/openai/v1/models")),
        client
            .post(format!("{base}/demo/v1/audio/transcriptions"))
            .body("sample"),
    ] {
        let response = request
            .header("origin", "https://example.org")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["access-control-allow-origin"], "*");
    }
}

struct EchoProvider;

impl Provider for EchoProvider {
    const ID: &'static str = "other";
    const MODEL_DEFAULT: &'static str = "other-words";

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        Ok(Transcript {
            text: format!("{} {}", recording.model, recording.language.unwrap()),
            word_parts: Some(vec!["part".to_owned()]),
            ..Default::default()
        })
    }
}

#[tokio::test]
async fn uses_the_first_providers_default_for_missing_or_unknown_models() {
    let dictation = Dictation::new(EchoProvider)
        .unwrap()
        .with_provider(OtherProvider)
        .unwrap();
    let base = serve_dictation(dictation).await;
    let client = Client::new();
    for model in [
        None,
        Some(""),
        Some("  "),
        Some("unlisted"),
        Some("other-words"),
    ] {
        let response = upload_sample(&client, &base, model, None).await;
        assert_eq!(response.status(), 200, "{model:?}");
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"text":"other-words en", "word_parts":["part"]})
        );
    }
}

#[tokio::test]
async fn lists_and_dispatches_only_the_models_of_each_registered_provider() {
    let dictation = Dictation::new(OtherProvider)
        .unwrap()
        .with_provider(EchoProvider)
        .unwrap();
    let base = serve_dictation(dictation).await;
    let client = Client::new();
    let models: Value = client
        .get(format!("{base}/openai/v1/models"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let advertised: Vec<_> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| {
            (
                model["owned_by"].as_str().unwrap(),
                model["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        advertised,
        [
            ("other-provider", "other-provider-clean"),
            ("other-provider", "other-provider-natural"),
            ("other", "other-words"),
        ]
    );
    for (model, expected) in [
        (
            "other-words-en-US",
            json!({"text":"other-words en-US", "word_parts":["part"]}),
        ),
        (
            "other-provider-natural-en-US",
            json!({"text":"Today, sorry, tomorrow."}),
        ),
        ("whisper-1", json!({"text":"Tomorrow."})),
    ] {
        let response = upload_sample(&client, &base, Some(model), None).await;
        assert_eq!(response.json::<Value>().await.unwrap(), expected);
    }
    for (model, language, expected) in [
        ("other-words-en-US", "fr", "Transcript: other-words fr"),
        ("other-provider-clean", "en", "Transcript: Tomorrow."),
    ] {
        let alternate = client
            .post(format!("{base}/demo/v1/audio/transcriptions"))
            .header("model", model)
            .header("language", language)
            .body("sample")
            .send()
            .await
            .unwrap();
        assert_eq!(alternate.text().await.unwrap(), expected);
    }
    for model in [
        "other-clean",
        "other-provider-words",
        "clean",
        "words",
        "other-wordsx",
    ] {
        let response = upload_sample(&client, &base, Some(model), None).await;
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"text":"Tomorrow."})
        );
    }
}

fn assert_provider_conflict(first: impl Provider, second: impl Provider) {
    assert!(
        Dictation::new(first)
            .unwrap()
            .with_provider(second)
            .is_err()
    );
}

#[test]
fn rejects_duplicate_provider_ids() {
    assert_provider_conflict(OtherProvider, OtherProvider);
}

#[test]
fn rejects_model_ids_that_change_when_trimmed() {
    struct PaddedProvider;

    impl Provider for PaddedProvider {
        const ID: &'static str = "padded";
        const MODEL_DEFAULT: &'static str = "padded-clean";
        const MODELS_ADDITIONAL: &'static [&'static str] = &["whisper-1 "];

        async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
            unreachable!()
        }
    }

    assert!(Dictation::new(PaddedProvider).is_err());
}

struct AmbiguousProvider;

impl Provider for AmbiguousProvider {
    const ID: &'static str = "other-provider-clean-en";
    const MODEL_DEFAULT: &'static str = "other-words-en-US";

    async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
        unreachable!()
    }
}

#[test]
fn rejects_model_ids_that_match_a_model_with_a_language_in_either_order() {
    assert_provider_conflict(EchoProvider, AmbiguousProvider);
    assert_provider_conflict(AmbiguousProvider, EchoProvider);
}

#[test]
fn rejects_a_provider_id_that_matches_its_own_model_with_a_language() {
    struct RegionalProvider;

    impl Provider for RegionalProvider {
        const ID: &'static str = "voice-en";
        const MODEL_DEFAULT: &'static str = "voice";

        async fn transcribe(&self, _: Recording) -> Result<Transcript, DictationError> {
            unreachable!()
        }
    }

    assert!(Dictation::new(RegionalProvider).is_err());
}

#[test]
fn rejects_provider_ids_that_match_a_model_with_a_language_in_either_order() {
    assert_provider_conflict(OtherProvider, AmbiguousProvider);
    assert_provider_conflict(AmbiguousProvider, OtherProvider);
}
