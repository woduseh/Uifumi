use serde_json::Value;
use std::{fs, path::PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn extract_workspace_cargo_version(cargo_toml: &str) -> Option<String> {
    let mut in_workspace_pkg = false;
    for raw_line in cargo_toml.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') {
            in_workspace_pkg = line == "[workspace.package]";
            continue;
        }
        if in_workspace_pkg {
            if let Some(rest) = line.strip_prefix("version") {
                let rest = rest.trim();
                if let Some(val) = rest.strip_prefix('=') {
                    let trimmed = val.trim().trim_matches('"');
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

#[test]
fn workspace_versions_stay_synchronized() {
    let root = repo_root();
    let cargo_raw = fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
    let cargo_ver = extract_workspace_cargo_version(&cargo_raw)
        .expect("[workspace.package] version must exist in root Cargo.toml");

    let pkg_raw = fs::read_to_string(root.join("package.json")).expect("read package.json");
    let pkg_json: Value = serde_json::from_str(&pkg_raw).expect("parse package.json");
    let pkg_ver = pkg_json["version"]
        .as_str()
        .expect("version must exist in root package.json");

    assert_eq!(
        cargo_ver, pkg_ver,
        "Cargo.toml ([workspace.package].version={cargo_ver}) and package.json (version={pkg_ver}) must stay in sync"
    );
}

#[test]
fn tauri_security_and_frontend_dist_contract() {
    let root = repo_root();
    let raw = fs::read_to_string(root.join("src-tauri/tauri.conf.json"))
        .expect("read src-tauri/tauri.conf.json");
    let conf: Value = serde_json::from_str(&raw).expect("parse tauri.conf.json");

    assert_eq!(
        conf["build"]["frontendDist"].as_str(),
        Some("../dist"),
        "src-tauri embeds ../dist; keep frontendDist pointing to ../dist and run build:web before release builds"
    );
    assert!(
        conf["build"]["beforeBuildCommand"]
            .as_str()
            .is_some_and(|s| s.contains("build:web")),
        "beforeBuildCommand must run build:web so dist/ stays fresh"
    );
    assert!(
        conf["app"]["security"]["csp"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "Tauri security.csp must stay explicitly configured"
    );
    assert_eq!(
        conf["app"]["security"]["assetProtocol"]["scope"],
        Value::Array(vec![]),
        "assetProtocol static scope must stay empty (allow opened workspaces dynamically at runtime only)"
    );
}
