use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

fn load_workspace(scope: &str) -> Value {
    let metadata = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--frozen", scope])
        .output()
        .unwrap();
    assert!(
        metadata.status.success(),
        "{}",
        String::from_utf8_lossy(&metadata.stderr)
    );
    serde_json::from_slice(&metadata.stdout).unwrap()
}

#[test]
fn workspace_dependencies_keep_providers_and_api_formats_independent() {
    let workspace = load_workspace("--no-deps");
    let members = workspace["packages"].as_array().unwrap();
    let core = "transcribe-core";
    let audio = "transcribe-audio";
    let gemini = "transcribe-gemini";
    let openai = "transcribe-openai";
    let expected = BTreeMap::from([
        (core, BTreeSet::new()),
        (audio, BTreeSet::from([core])),
        (gemini, BTreeSet::from([core, audio])),
        (openai, BTreeSet::from([core])),
        ("transcribe-api", BTreeSet::from([core, gemini, openai])),
    ]);
    let defaults = workspace["workspace_default_members"].as_array().unwrap();
    let packages = members
        .iter()
        .map(|member| {
            let manifest = Path::new(member["manifest_path"].as_str().unwrap());
            (manifest.parent().unwrap(), member["name"].as_str().unwrap())
        })
        .collect::<BTreeMap<_, _>>();
    let mut graph = BTreeMap::new();
    for member in members {
        let package = member["name"].as_str().unwrap();
        assert!(
            defaults.contains(&member["id"]),
            "{package} skipped by default"
        );
        let dependencies = member["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|dependency| {
                let name = dependency["name"].as_str().unwrap();
                let Some(path) = dependency["path"].as_str() else {
                    assert!(
                        !expected.contains_key(name),
                        "{package} -> {name} needs a workspace path"
                    );
                    return None;
                };
                assert_eq!(
                    packages.get(Path::new(path)),
                    Some(&name),
                    "{package} -> {path}"
                );
                Some(name)
            })
            .collect::<BTreeSet<_>>();
        graph.insert(package, dependencies);
    }
    assert_eq!(graph, expected, "workspace dependency graph changed");
}

#[test]
#[ignore = "requires cargo fetch --locked for all target platforms"]
fn external_dependencies_cannot_bridge_workspace_packages() {
    let workspace = load_workspace("--all-features");
    let members = workspace["workspace_members"].as_array().unwrap();
    for package in workspace["resolve"]["nodes"].as_array().unwrap() {
        let id = &package["id"];
        if !members.contains(id) {
            for dependency in package["dependencies"].as_array().unwrap() {
                assert!(!members.contains(dependency), "{id} -> {dependency}");
            }
        }
    }
}
