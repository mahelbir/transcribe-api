use reqwest::{Client, Method, multipart};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::net::TcpListener;
use transcribe_api::{dictation::Dictation, gemini::Gemini, openai, router_with_api_key};

const TRANSCRIBE_API_KEY: &str = "test-only-secret";

async fn upload(form: multipart::Form) -> reqwest::Response {
    Client::new()
        .post(format!("{}/openai/v1/audio/transcriptions", serve().await))
        .multipart(form)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn blocks_browser_origins_and_nonlocal_hosts() {
    let endpoint = format!("{}/openai/v1/audio/transcriptions", serve().await);
    for (header, entry) in [
        ("origin", "https://example.org"),
        ("origin", "null"),
        ("host", "example.org"),
    ] {
        let response = Client::new()
            .post(&endpoint)
            .header(header, entry)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
}

#[tokio::test]
async fn requires_the_configured_api_key_before_handling_any_request() {
    let base = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    for (method, path, expected) in [
        (Method::GET, "/health", 200),
        (Method::GET, "/openai/v1/models", 200),
        (Method::POST, "/openai/v1/audio/transcriptions", 400),
    ] {
        let request = || client.request(method.clone(), format!("{base}{path}"));
        for unauthorized in [
            request(),
            request().bearer_auth("incorrect"),
            request().header("authorization", TRANSCRIBE_API_KEY),
            request()
                .bearer_auth(TRANSCRIBE_API_KEY)
                .bearer_auth("extra"),
        ] {
            let response = unauthorized.send().await.unwrap();
            assert_eq!(response.status(), 401, "{path}");
            assert_eq!(response.headers()["www-authenticate"], "Bearer");
            let message = response.text().await.unwrap();
            assert!(message.contains("TRANSCRIBE_API_KEY"));
            assert!(!message.contains(TRANSCRIBE_API_KEY));
        }
        let response = request()
            .bearer_auth(TRANSCRIBE_API_KEY)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
    }
}

#[tokio::test]
async fn limits_audio_size_and_returns_an_openai_error() {
    let file = multipart::Part::bytes(vec![0; 25 * 1024 * 1024 + 1]);
    let response = upload(multipart::Form::new().part("file", file)).await;
    assert_eq!(response.status(), 413);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "file_too_large");
    assert_eq!(body["error"]["param"], "file");
}

#[tokio::test]
async fn rejects_unreadable_audio_before_contacting_google() {
    let part = multipart::Part::bytes(b"not audio".to_vec()).file_name("recording.m4a");
    let response = upload(multipart::Form::new().part("file", part)).await;
    assert_eq!(response.status(), 400);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["param"], "file");
}

#[tokio::test]
async fn rejects_short_model_names_with_or_without_a_language() {
    for model in ["natural", "smart", "detailed", "natural-en-US", "smart-tr"] {
        let response = upload(multipart::Form::new().text("model", model)).await;
        assert_eq!(response.status(), 400, "{model}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["param"], "model", "{model}");
    }
}

#[tokio::test]
async fn rejects_unknown_models_missing_audio_and_unsupported_formats() {
    for (form, param) in [
        (multipart::Form::new().text("model", "whisper-1"), "file"),
        (multipart::Form::new().text("model", "unlisted"), "model"),
        (multipart::Form::new().text("language", "123"), "language"),
        (
            multipart::Form::new().text("languages[]", "123"),
            "languages",
        ),
        (
            multipart::Form::new()
                .text("language", "fr")
                .text("languages[]", "en"),
            "languages",
        ),
        (
            multipart::Form::new()
                .text("languages[]", "fr")
                .text("languages[]", "en"),
            "languages",
        ),
        (
            multipart::Form::new().text("response_format", "srt"),
            "response_format",
        ),
        (multipart::Form::new().text("stream", "true"), "stream"),
        (
            multipart::Form::new().text("temperature", "1e-1000"),
            "temperature",
        ),
        (multipart::Form::new().text("file", ""), "file"),
        (
            multipart::Form::new().text("file", "a").text("file", "b"),
            "file",
        ),
    ] {
        let response = upload(form).await;
        assert_eq!(response.status(), 400, "{param}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert_eq!(body["error"]["param"], param);
    }
}

async fn serve() -> String {
    serve_with_api_key(None).await
}

async fn serve_with_api_key(transcribe_api_key: Option<&str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let dictation = Dictation::new(Gemini::new(None).unwrap()).unwrap();
    let app = router_with_api_key(Arc::new(dictation), openai::router(), transcribe_api_key);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

#[tokio::test]
async fn reports_health_and_lists_gemini_models_with_the_default_first() {
    let base = serve().await;
    let client = Client::new();
    let health: Value = client
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health, json!({"status": "ok"}));
    let models: Value = client
        .get(format!("{base}/openai/v1/models"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["object"], "list");
    let names: Vec<_> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["id"])
        .collect();
    assert_eq!(names, ["gemini-smart", "gemini-natural", "gemini-detailed"]);
    assert_eq!(models["data"][0]["object"], "model");
}

#[tokio::test]
async fn rejects_unprefixed_api_routes_and_keeps_health_at_the_root() {
    let base = serve().await;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for request in [
        client.get(format!("{base}/v1/models")),
        client.post(format!("{base}/v1/audio/transcriptions")),
        client.get(format!("{base}/openai/v1/health")),
    ] {
        assert_eq!(request.send().await.unwrap().status(), 404);
    }
}
