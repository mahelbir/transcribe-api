use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn compose_uses_the_same_port_and_settings_as_the_server() {
    if !Command::new("docker")
        .args(["compose", "version"])
        .output()
        .is_ok_and(|version| version.status.success())
    {
        eprintln!("Skipping Compose configuration test because Docker Compose is unavailable.");
        return;
    }
    let project = tempfile::tempdir().unwrap();
    fs::copy(
        "docker-compose.yaml",
        project.path().join("docker-compose.yaml"),
    )
    .unwrap();
    fs::write(
        project.path().join(".env"),
        "PORT=7718\nDICTATION_LANGUAGE=en\nGEMINI_COOKIE='a=one; b=two#3'\n",
    )
    .unwrap();
    let mut compose = Command::new("docker");
    compose.current_dir(project.path()).args([
        "compose",
        "-p",
        "transcribe-test",
        "config",
        "--format",
        "json",
    ]);
    let settings = [
        ("PORT", "9456"),
        ("TRANSCRIBE_API_KEY", "test-key"),
        ("DICTATION_LANGUAGE", "fr"),
        ("GEMINI_COOKIE", "a=other"),
    ];
    for (name, _) in settings {
        compose.env_remove(name);
    }
    let config = |command: &mut Command| {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut project: Value = serde_json::from_slice(&output.stdout).unwrap();
        project["services"]["transcribe-api"].take()
    };
    let defaults = config(&mut compose);
    assert_eq!(defaults["read_only"], true);
    assert!(defaults["tmpfs"].is_null());
    assert!(defaults["volumes"].as_array().is_some_and(|volumes| {
        volumes.iter().any(|mount| {
            mount["type"] == "volume" && mount["target"] == "/tmp" && mount["read_only"] != true
        })
    }));
    assert_eq!(defaults["environment"]["PORT"], "7718");
    assert_eq!(defaults["environment"]["GEMINI_COOKIE"], "a=one; b=two#3");
    let service = config(compose.envs(settings));
    assert_eq!(service["ports"][0]["published"], "9456");
    assert_eq!(service["ports"][0]["target"], 9456);
    for (name, expected) in settings {
        assert_eq!(service["environment"][name], expected, "{name}");
    }
}
