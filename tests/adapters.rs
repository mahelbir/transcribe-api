use std::sync::Arc;

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    handler::Handler,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use reqwest::{Client, multipart};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use transcribe_api::{
    dictation::{
        Dictation, DictationError, LANGUAGE_DEFAULT, Provider, Recording, Transcript,
        parse_language,
    },
    openai, router, router_with_api_key,
};

struct OtherProvider;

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
async fn openai_aliases_use_the_default_model_and_allow_a_language_override() {
    let base = serve_with("en-US").await;
    let client = Client::new();
    for alias in [
        None,
        Some("whisper-1"),
        Some("gpt-transcribe"),
        Some("gpt-4o-transcribe"),
        Some("gpt-4o-mini-transcribe"),
    ] {
        let response = upload_sample(&client, &base, alias, Some("en")).await;
        assert_eq!(response.json::<Value>().await.unwrap()["text"], "Tomorrow.");
    }
}

#[tokio::test]
async fn routes_listed_models_before_applying_openai_aliases() {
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
async fn rejects_overload_before_reading_the_file() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let base = serve_shared(dictation.clone()).await;
    let first = dictation.reserve().unwrap();
    let _second = dictation.reserve().unwrap();
    let endpoint = format!("{base}/openai/v1/audio/transcriptions");
    let send = || {
        Client::new()
            .post(&endpoint)
            .multipart(multipart::Form::new().text("model", "unsupported"))
            .send()
    };
    assert_eq!(send().await.unwrap().status(), 429);
    let alternate = Client::new()
        .post(format!("{base}/demo/v1/audio/transcriptions"))
        .body("sample")
        .send()
        .await
        .unwrap();
    assert_eq!(alternate.status(), 429);
    let send_oversized = || {
        let request = Request::post("/demo/v1/audio/transcriptions")
            .body(Body::from(vec![0; 2 * 1024 * 1024 + 1]))
            .unwrap();
        transcribe_demo.call(request, dictation.clone())
    };
    assert_eq!(send_oversized().await.status(), 429);
    drop(first);
    assert_eq!(send().await.unwrap().status(), 400);
    assert_eq!(send_oversized().await.status(), 413);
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
            recording.model,
            recording.language.as_str(),
            recording.audio.as_ref(),
        ) {
            (Self::MODEL_DEFAULT, "en", b"sample") => "Tomorrow.",
            ("other-provider-natural", "en-US", b"sample") => "Today, sorry, tomorrow.",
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
    for model in [
        "gemini-smart",
        "other-provider-natural-",
        "other-provider-natural-007",
    ] {
        let response = upload_sample(&client, &base, Some(model), None).await;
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
    serve_shared(Arc::new(dictation)).await
}

async fn transcribe_demo(
    State(dictation): State<Arc<Dictation>>,
    headers: HeaderMap,
    body: Body,
) -> Result<String, StatusCode> {
    let slot = dictation
        .reserve()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let audio = to_bytes(body, 2 * 1024 * 1024)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let hint = |name: &str| headers.get(name).and_then(|header| header.to_str().ok());
    let language = hint("language")
        .map(parse_language)
        .transpose()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let transcript = slot
        .transcribe(audio, hint("model"), language)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(format!("Transcript: {}", transcript.text))
}

async fn serve_shared(dictation: Arc<Dictation>) -> String {
    serve_app(router(dictation, api_formats())).await
}

fn api_formats() -> Router<Arc<Dictation>> {
    let alternate = Router::new().route("/demo/v1/audio/transcriptions", post(transcribe_demo));
    openai::router().merge(alternate)
}

async fn serve_app(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn authenticates_all_formats_but_limits_null_origin_to_openai() {
    let dictation = Arc::new(Dictation::new(OtherProvider).unwrap());
    let api_key = "test-only-key";
    let base = serve_app(router_with_api_key(dictation, api_formats(), Some(api_key))).await;
    let client = Client::new();
    let demo = || client.post(format!("{base}/demo/v1/audio/transcriptions"));
    assert_eq!(demo().send().await.unwrap().status(), 401);
    let forbidden = demo()
        .bearer_auth(api_key)
        .header("origin", "null")
        .body("sample")
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), 403);
    let response = client
        .post(format!("{base}/openai/v1/audio/transcriptions"))
        .bearer_auth(api_key)
        .header("origin", "null")
        .multipart(multipart::Form::new().text("file", "sample"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "null");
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
    for (model, expected_status) in [("other-words", 400), ("whisper-1", 429)] {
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
        assert_eq!(response.status(), expected_status);
        assert!(response.json::<Value>().await.unwrap()["error"]["message"].is_string());
    }
}

#[tokio::test]
async fn guards_every_api_format_and_the_health_check() {
    let base = serve().await;
    let client = Client::new();
    for (header, entry) in [("origin", "https://example.org"), ("host", "example.org")] {
        for request in [
            client.get(format!("{base}/health")),
            client.get(format!("{base}/openai/v1/models")),
            client
                .post(format!("{base}/demo/v1/audio/transcriptions"))
                .body("sample"),
        ] {
            assert_eq!(
                request.header(header, entry).send().await.unwrap().status(),
                403
            );
        }
    }
}

struct EchoProvider;

impl Provider for EchoProvider {
    const ID: &'static str = "other";
    const MODEL_DEFAULT: &'static str = "other-words";

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        Ok(Transcript {
            text: format!("{} {}", recording.model, recording.language),
            word_parts: Some(vec!["part".to_owned()]),
        })
    }
}

#[tokio::test]
async fn uses_the_default_providers_own_model_when_no_model_is_given() {
    let dictation = Dictation::new(EchoProvider)
        .unwrap()
        .with_provider(OtherProvider)
        .unwrap();
    let base = serve_dictation(dictation).await;
    let client = Client::new();
    for model in [None, Some("whisper-1"), Some("other-words")] {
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
    let alternate = client
        .post(format!("{base}/demo/v1/audio/transcriptions"))
        .header("model", "other-words-en-US")
        .header("language", "fr")
        .body("sample")
        .send()
        .await
        .unwrap();
    assert_eq!(
        alternate.text().await.unwrap(),
        "Transcript: other-words fr"
    );
    let unknown = client
        .post(format!("{base}/demo/v1/audio/transcriptions"))
        .header("model", "whisper-1")
        .body("sample")
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 400);
    for model in [
        "other-clean",
        "other-provider-words",
        "clean",
        "words",
        "other-wordsx",
    ] {
        let response = upload_sample(&client, &base, Some(model), None).await;
        assert_eq!(response.status(), 400);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["param"],
            "model"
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
