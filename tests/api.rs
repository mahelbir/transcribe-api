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
const OPENAI_ENDPOINTS: [(Method, &str); 2] = [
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
async fn lists_models_for_domain_names_and_ip_addresses() {
    let endpoint = format!("{}/openai/v1/models", serve().await);
    let client = Client::new();
    for host in ["api.example.org", "192.0.2.1:7718"] {
        let response = client
            .get(&endpoint)
            .header("host", host)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{host}");
    }
}

#[tokio::test]
async fn accepts_web_and_desktop_uploads_without_a_configured_key() {
    let base = serve_with_provider(UploadProvider, None).await;
    let client = Client::new();
    for origin in ["https://example.org", "null"] {
        let response = client
            .post(format!("{base}/openai/v1/audio/transcriptions"))
            .header("host", "api.example.org")
            .header("origin", origin)
            .multipart(multipart::Form::new().text("file", "sample"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{origin}");
        assert_eq!(response.headers()["access-control-allow-origin"], "*");
        assert_eq!(response.json::<Value>().await.unwrap()["text"], "6");
    }
}

#[tokio::test]
async fn allows_browser_preflights_without_sending_the_api_key() {
    let base = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    for (method, path) in OPENAI_ENDPOINTS {
        let response = client
            .request(Method::OPTIONS, format!("{base}{path}"))
            .header("origin", "https://example.org")
            .header("access-control-request-method", method.as_str())
            .header(
                "access-control-request-headers",
                "authorization, content-type",
            )
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        let headers = response.headers();
        assert_eq!(headers["access-control-allow-origin"], "*");
        for (header, expected) in [
            ("access-control-allow-methods", method.as_str()),
            ("access-control-allow-headers", "authorization"),
            ("access-control-allow-headers", "content-type"),
        ] {
            let allowed = headers[header].to_str().unwrap();
            assert!(allowed.split(',').any(|entry| entry.trim() == expected));
        }
        assert!(!headers.contains_key("access-control-allow-credentials"));
    }
}

#[tokio::test]
async fn keeps_health_keyless_when_api_authentication_is_enabled() {
    let health = serve_with_api_key(Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    let response = client
        .get(&health)
        .header("host", "api.example.org")
        .header("origin", "https://example.org")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"status": "ok"})
    );
    assert_eq!(client.head(&health).send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn requires_the_configured_api_key_for_models_and_transcriptions() {
    let base = serve_with_provider(UploadProvider, Some(TRANSCRIBE_API_KEY)).await;
    let client = Client::new();
    for (method, path) in OPENAI_ENDPOINTS {
        let request = || client.request(method.clone(), format!("{base}{path}"));
        for unauthorized in [
            request(),
            request().header("origin", "https://example.org"),
            request().header("origin", "null"),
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
        let mut authorized = request()
            .bearer_auth(TRANSCRIBE_API_KEY)
            .header("origin", "https://example.org");
        if method == Method::POST {
            authorized = authorized.multipart(multipart::Form::new().text("file", "sample"));
        }
        let response = authorized.send().await.unwrap();
        assert_eq!(response.headers()["access-control-allow-origin"], "*");
        assert_eq!(response.status(), 200, "{path}");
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

async fn start_upload(base: &str) -> (TcpStream, &'static str) {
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
    (socket, body)
}

#[tokio::test]
async fn accepts_an_upload_that_takes_more_than_a_minute() {
    let base = serve_with_provider(UploadProvider, None).await;
    let (mut socket, body) = start_upload(&base).await;
    time::pause();
    time::advance(Duration::from_secs(61)).await;
    time::resume();
    socket.write_all(body.as_bytes()).await.unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.ends_with(r#"{"text":"6"}"#), "{response}");
}

#[cfg(unix)]
#[tokio::test]
async fn shuts_down_while_waiting_for_an_upload() {
    use std::process::Stdio;
    use tokio::{io::AsyncBufReadExt, process::Command};

    let directory = tempfile::tempdir().unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = Command::new(env!("CARGO_BIN_EXE_transcribe-api"))
        .current_dir(directory.path())
        .env_clear()
        .arg("--port")
        .arg(port.to_string())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut output = tokio::io::BufReader::new(server.stdout.take().unwrap()).lines();
    let url = output.next_line().await.unwrap().unwrap();
    let (mut socket, _) = start_upload(url.strip_suffix(openai::BASE_PATH).unwrap()).await;
    let signal = Command::new("kill")
        .args(["-INT", &server.id().unwrap().to_string()])
        .status()
        .await
        .unwrap();
    assert!(signal.success());
    let exit = time::timeout(Duration::from_secs(5), server.wait())
        .await
        .expect("shutdown waited for the unfinished upload")
        .unwrap();
    assert!(exit.success());
    let mut response = String::new();
    socket.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 503"), "{response}");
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
async fn health_probe_rejects_an_unrelated_homepage() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let app = axum::Router::new().route("/", axum::routing::get(async || r#"{"status":"no"}"#));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let probe = tokio::process::Command::new(env!("CARGO_BIN_EXE_transcribe-api"))
        .current_dir(tempfile::tempdir().unwrap().path())
        .env_clear()
        .args(["--port", &port, "--health-check"])
        .output()
        .await
        .unwrap();
    assert!(!probe.status.success());
    assert!(probe.stdout.is_empty());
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
