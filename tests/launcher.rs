#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::{
    env, fs, iter,
    net::{SocketAddr, TcpListener},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    time::timeout,
};

const SERVER_BINARY: &str = env!("CARGO_BIN_EXE_transcribe-api");
const SERVER_PATH: &str = "target/release/transcribe-api";

fn create_project(project: &Path) -> SocketAddr {
    let executable = project.join(SERVER_PATH);
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::copy(SERVER_BINARY, &executable).unwrap();
    fs::copy("api.sh", project.join("api.sh")).unwrap();
    fs::copy(".env.example", project.join(".env")).unwrap();
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

async fn read_output(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .await
        .unwrap();
    String::from_utf8(output.stdout).unwrap()
}

async fn start_server(project: &Path) -> Child {
    let address = create_project(project);
    let mut server = Command::new(project.join(SERVER_PATH))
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

#[tokio::test]
async fn background_server_is_independent_of_the_launching_app() {
    let workspace = tempfile::tempdir().unwrap();
    let project = workspace.path().join("background & project");
    let address = create_project(&project);
    let tools = project.join("tools");
    let cargo = tools.join("cargo");
    fs::create_dir(&tools).unwrap();
    fs::write(&cargo, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let inherited_path = env::var_os("PATH").unwrap();
    let path = env::join_paths(iter::once(tools).chain(env::split_paths(&inherited_path))).unwrap();
    let launch = |mode: &str| {
        Command::new("bash")
            .current_dir(&project)
            .env("PATH", &path)
            .env("PORT", address.port().to_string())
            .args(["api.sh", mode])
            .output()
    };
    let managed = cfg!(target_os = "macos")
        && read_output("launchctl", &["managername"]).await.trim() == "Aqua";

    let startup = launch("background").await.unwrap();
    let mut service = None;
    if managed {
        let listener = format!("-iTCP:{}", address.port());
        let server_pid = read_output("lsof", &["-nPt", &listener, "-sTCP:LISTEN"]).await;
        service = read_output("launchctl", &["list"])
            .await
            .lines()
            .find(|entry| entry.split('\t').next() == Some(server_pid.trim()))
            .and_then(|entry| entry.split('\t').next_back().map(str::to_owned));
    }
    let shutdown = launch("stop").await.unwrap();

    assert!(startup.status.success(), "{startup:?}");
    assert!(
        String::from_utf8_lossy(&startup.stdout).starts_with(&format!("http://{address}/")),
        "{startup:?}"
    );
    assert!(shutdown.status.success(), "{shutdown:?}");
    assert!(TcpStream::connect(address).await.is_err());
    if managed {
        let service = service.expect("the server must run as its own launchd service");
        let services = read_output("launchctl", &["list"]).await;
        assert!(!services.contains(&service), "{service} is still loaded");
    }
}
