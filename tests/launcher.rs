#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::{fs, net::TcpListener, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::timeout,
};

const SERVER_BINARY: &str = env!("CARGO_BIN_EXE_transcribe-api");
const SERVER_PATH: &str = "target/release/transcribe-api";

async fn start_server(project: &Path) -> Child {
    let executable = project.join(SERVER_PATH);
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::copy(SERVER_BINARY, &executable).unwrap();
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let mut server = Command::new(executable)
        .current_dir(project)
        .env_clear()
        .env("PORT", address.port().to_string())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap()).lines();
    let url = output.next_line().await.unwrap().unwrap();
    assert!(url.starts_with(&format!("http://{address}/")));
    server
}

#[tokio::test]
async fn detects_and_stops_only_the_project_server_after_a_rebuild() {
    let workspace = tempfile::tempdir().unwrap();
    let project = workspace.path().join("local project");
    let mut server = start_server(&project).await;
    let mut other_server = start_server(&workspace.path().join("other project")).await;
    fs::copy("api.sh", project.join("api.sh")).unwrap();
    fs::copy(".env.example", project.join(".env")).unwrap();
    let replacement = project.join("replacement");
    fs::copy(SERVER_BINARY, &replacement).unwrap();
    fs::rename(replacement, project.join(SERVER_PATH)).unwrap();

    let launch = |mode: &str| {
        Command::new("bash")
            .current_dir(&project)
            .args(["api.sh", mode])
            .output()
    };
    let startup = launch("background").await.unwrap();
    assert!(!startup.status.success());
    assert_eq!(
        String::from_utf8_lossy(&startup.stderr).trim(),
        "The local server is already running."
    );

    let (shutdown, exit) = timeout(Duration::from_secs(15), async {
        tokio::try_join!(launch("stop"), server.wait())
    })
    .await
    .unwrap()
    .unwrap();
    assert!(shutdown.status.success(), "{shutdown:?}");
    assert!(exit.success());
    assert!(other_server.try_wait().unwrap().is_none());
    other_server.kill().await.unwrap();
}
