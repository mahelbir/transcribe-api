use reqwest::{Client, Method, multipart};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time,
};
use transcribe_api::{
    dictation::{Dictation, DictationError, Provider, Recording, Transcript},
    gemini::Gemini,
    openai, router_with_api_key,
};

const TRANSCRIBE_API_KEY: &str = "test-only-secret";
const DESKTOP_ENDPOINTS: [(Method, &str); 2] = [
    (Method::GET, "/openai/v1/models"),
    (Method::POST, "/openai/v1/audio/transcriptions"),
];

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
async fn explains_why_null_origin_requires_a_configured_api_key() {
    let base = serve().await;
    let response = Client::new()
        .post(format!("{base}/openai/v1/audio/transcriptions"))
        .header("origin", "null")
        .send()
        .await
        .unwrap();
    assert_forbidden(&response);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "api_key_required");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("TRANSCRIBE_API_KEY"));
    assert!(message.contains("API Key"));
}

fn assert_forbidden(response: &reqwest::Response) {
    assert_eq!(response.status(), 403);
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
}

#[tokio::test]
async fn accepts_null_origin_only_for_authenticated_openai_requests() {
    let base = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    for (method, path) in DESKTOP_ENDPOINTS {
        let request = || client.request(method.clone(), format!("{base}{path}"));
        let desktop = || request().header("origin", "null");
        for unauthorized in [desktop(), desktop().bearer_auth("incorrect")] {
            assert_eq!(unauthorized.send().await.unwrap().status(), 401);
        }
        for forbidden in [
            request().header("origin", "https://example.org"),
            desktop().header("host", "example.org"),
            desktop().header("origin", "https://example.org"),
            client
                .head(format!("{base}{path}"))
                .header("origin", "null"),
        ] {
            let response = forbidden
                .bearer_auth(TRANSCRIBE_API_KEY)
                .send()
                .await
                .unwrap();
            assert_forbidden(&response);
        }
        let mut authorized = desktop().bearer_auth(TRANSCRIBE_API_KEY);
        if method == Method::POST {
            authorized =
                authorized.multipart(multipart::Form::new().text("model", "gemini-natural"));
        }
        let response = authorized.send().await.unwrap();
        assert_eq!(response.headers()["access-control-allow-origin"], "null");
        assert_eq!(response.headers()["vary"], "Origin");
        let body: Value = response.json().await.unwrap();
        if method == Method::POST {
            assert_eq!(body["error"]["param"], "file");
        } else {
            assert_eq!(body["object"], "list");
        }
    }
}

#[tokio::test]
async fn limits_null_origin_preflights_to_authenticated_openai_methods() {
    let base = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    let preflight = |base: &str, path: &str, method: &str, names: &str| {
        client
            .request(Method::OPTIONS, format!("{base}{path}"))
            .header("origin", "null")
            .header("access-control-request-method", method)
            .header("access-control-request-headers", names)
    };
    for (method, path) in DESKTOP_ENDPOINTS {
        let response = preflight(&base, path, method.as_str(), "authorization")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 204);
        let headers = response.headers();
        assert_eq!(headers["access-control-allow-origin"], "null");
        assert_eq!(headers["access-control-allow-methods"], method.as_str());
        assert_eq!(
            headers["access-control-allow-headers"],
            "authorization, content-type"
        );
        assert!(!headers.contains_key("access-control-allow-credentials"));
    }
    let path = "/openai/v1/audio/transcriptions";
    let response = preflight(&base, path, "POST", "Content-Type, Authorization")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    for forbidden in [
        preflight(&serve().await, path, "POST", "authorization"),
        preflight(&base, path, "GET", "authorization"),
        preflight(&base, path, "POST", "authorization, x-extra"),
        preflight(&base, path, "POST", "content-type"),
        preflight(&base, path, "POST", "authorization").header("host", "example.org"),
        preflight(&base, "/", "GET", "authorization"),
    ] {
        let response = forbidden.send().await.unwrap();
        assert_forbidden(&response);
    }
}

#[tokio::test]
async fn keeps_health_local_and_keyless_when_api_authentication_is_enabled() {
    let health = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    let response = client.get(&health).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"status": "ok"})
    );
    assert_eq!(client.head(&health).send().await.unwrap().status(), 200);
    for request in [
        client.get(&health).header("origin", "null"),
        client.get(&health).header("origin", "https://example.org"),
        client.get(&health).header("host", "example.org"),
    ] {
        assert_forbidden(&request.send().await.unwrap());
    }
}

#[tokio::test]
async fn requires_the_configured_api_key_for_models_and_transcriptions() {
    let base = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    for (method, path, expected) in [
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

#[cfg(unix)]
#[test]
fn rejects_non_unicode_api_keys_instead_of_disabling_authentication() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};

    let directory = tempfile::tempdir().unwrap();
    let startup = Command::new(env!("CARGO_BIN_EXE_transcribe-api"))
        .current_dir(directory.path())
        .env_clear()
        .env("TRANSCRIBE_API_KEY", OsStr::from_bytes(b"secret\xff"))
        .args(["--port", "7718", "--health-check"])
        .output()
        .unwrap();
    assert!(!startup.status.success());
    let message = String::from_utf8_lossy(&startup.stderr);
    assert!(message.contains("TRANSCRIBE_API_KEY"));
    assert!(!message.contains("secret"));
}

#[tokio::test]
async fn forwards_uploads_larger_than_25_mib_to_the_provider() {
    let base = serve_with_provider(UploadProvider, None).await;
    let file_size = 26 * 1024 * 1024;
    let file = multipart::Part::bytes(vec![0; file_size]);
    let response = Client::new()
        .post(format!("{base}/openai/v1/audio/transcriptions"))
        .multipart(multipart::Form::new().part("file", file))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<Value>().await.unwrap()["text"],
        file_size.to_string()
    );
}

#[tokio::test]
async fn accepts_an_upload_that_takes_more_than_a_minute() {
    let base = serve_with_provider(UploadProvider, None).await;
    let address = base.strip_prefix("http://").unwrap();
    let mut socket = TcpStream::connect(address).await.unwrap();
    let body = "--x\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\nsample\r\n--x--\r\n";
    let headers = format!(
        "POST /openai/v1/audio/transcriptions HTTP/1.1\r\nHost: {address}\r\n\
         Content-Type: multipart/form-data; boundary=x\r\nContent-Length: {}\r\n\
         Expect: 100-continue\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(headers.as_bytes()).await.unwrap();
    const READY: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
    let mut interim = [0; READY.len()];
    socket.read_exact(&mut interim).await.unwrap();
    assert_eq!(interim, READY);
    time::pause();
    time::advance(Duration::from_secs(61)).await;
    time::resume();
    socket.write_all(body.as_bytes()).await.unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.ends_with(r#"{"text":"6"}"#), "{response}");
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
async fn rejects_invalid_language_suffixes_on_known_models() {
    for model in ["gemini-smart-", "gemini-natural-123"] {
        let response = upload(multipart::Form::new().text("model", model)).await;
        assert_eq!(response.status(), 400, "{model}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"]["param"], "model", "{model}");
    }
}

#[tokio::test]
async fn rejects_missing_audio_and_unsupported_formats() {
    for (form, param) in [
        (multipart::Form::new().text("model", "whisper-1"), "file"),
        (multipart::Form::new().text("model", "unlisted"), "file"),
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
    serve_with_provider(Gemini::new(None).unwrap(), transcribe_api_key).await
}

struct UploadProvider;

impl Provider for UploadProvider {
    const ID: &'static str = "upload";
    const MODEL_DEFAULT: &'static str = "upload-size";

    async fn transcribe(&self, recording: Recording) -> Result<Transcript, DictationError> {
        Ok(Transcript {
            text: recording.audio.len().to_string(),
            ..Default::default()
        })
    }
}

async fn serve_with_provider(provider: impl Provider, transcribe_api_key: Option<&str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let dictation = Dictation::new(provider).unwrap();
    let app = router_with_api_key(Arc::new(dictation), openai::router(), transcribe_api_key);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

#[tokio::test]
async fn reports_health_and_lists_gemini_models_with_the_default_first() {
    let base = serve().await;
    let client = Client::new();
    let health: Value = client
        .get(&base)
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
        client.get(format!("{base}/health")),
        client.get(format!("{base}/openai/v1/health")),
    ] {
        assert_eq!(request.send().await.unwrap().status(), 404);
    }
}
