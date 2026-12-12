use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};
use uifumi_core::{
    session::StudioSession,
    uimori::{save_uimori_link, UimoriLinkState},
    workspace::{init_workspace, ArtifactKind},
};

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_uifumi"))
}

fn link(dir: &Path, url: String, kind: &str) {
    save_uimori_link(
        dir,
        &UimoriLinkState {
            base_url: url,
            target_id: "original".into(),
            resource_kind: kind.into(),
            title: "Old".into(),
            last_revision: Some(7),
            asset_hashes: Default::default(),
            asset_stats: Default::default(),
        },
    )
    .unwrap();
}

#[test]
fn occupied_targets_are_protected_and_explicit_replacement_keeps_a_separate_backup() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("old");
    init_workspace(&dir, ArtifactKind::Charx, "Old").unwrap();
    let asset = "assets/other/old.png";
    fs::create_dir_all(dir.join("assets/other")).unwrap();
    fs::write(dir.join(asset), b"original").unwrap();
    fs::write(dir.join("description.md"), "unsaved manuscript").unwrap();
    link(&dir, "http://127.0.0.1:1".into(), "content");
    let input = root.path().join("incoming.json");
    fs::write(&input, r#"{"spec":"chara_card_v3","data":{"name":"New","description":"text","first_mes":"first"}}"#).unwrap();
    for output in [
        cli().arg("init").arg(&dir).output().unwrap(),
        cli()
            .arg("unpack")
            .arg(&input)
            .arg(&dir)
            .arg("--verify")
            .output()
            .unwrap(),
        cli()
            .arg("pull-uimori")
            .arg(&dir)
            .args(["--url", "http://127.0.0.1:1", "--id", "test"])
            .output()
            .unwrap(),
    ] {
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--overwrite"));
    }
    let session = StudioSession::new();
    for (cmd, params) in [
        (
            "init_new_workspace",
            json!({"workspaceDir":dir, "kind":"charx", "name":"New"}),
        ),
        (
            "open_archive_unpack",
            json!({"sourcePath":input, "targetDir":dir}),
        ),
        (
            "pull_from_uimori",
            json!({"request":{"base_url":"http://127.0.0.1:1","resource_kind":"content","target_id":"test"},"targetDir":dir}),
        ),
    ] {
        let error = session.dispatch_with_meta(cmd, params).unwrap_err();
        assert!(error.contains("기존 파일"), "{cmd}: {error}");
    }
    let broken = root.path().join("broken.json");
    fs::write(&broken, "{").unwrap();
    assert!(!cli()
        .arg("unpack")
        .arg(&broken)
        .arg(&dir)
        .arg("--overwrite")
        .output()
        .unwrap()
        .status
        .success());
    assert_eq!(
        fs::read_to_string(dir.join("description.md")).unwrap(),
        "unsaved manuscript"
    );
    let output = cli()
        .arg("unpack")
        .arg(&input)
        .arg(&dir)
        .arg("--overwrite")
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["workspace_dir"], json!(dir));
    let backup = Path::new(result["backup_dir"].as_str().unwrap());
    assert_eq!(fs::read(backup.join(asset)).unwrap(), b"original");
    assert_eq!(
        fs::read_to_string(backup.join("description.md")).unwrap(),
        "unsaved manuscript"
    );
    assert!(backup.join(".uifumi/uimori-link.json").exists());
    assert!(!dir.join(".uifumi/uimori-link.json").exists());
    assert!(!dir.join(asset).exists());
    assert_eq!(
        fs::read_to_string(dir.join("description.md")).unwrap(),
        "text"
    );
}

#[test]
fn stale_or_missing_remote_never_falls_back_to_create_or_rebases_local_edits() {
    for (kind, resource) in [
        (ArtifactKind::Charx, "content"),
        (ArtifactKind::Risup, "prompt-preset"),
    ] {
        for status in [200, 404] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            init_workspace(dir, kind, "Local").unwrap();
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let url = format!("http://{}", server.server_addr());
            link(dir, url.clone(), resource);
            let path = dir.join(".uifumi/uimori-link.json");
            let original = fs::read(&path).unwrap();
            let worker = thread::spawn(move || {
                let req = server
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap()
                    .unwrap();
                assert_eq!(req.url(), "/api/session");
                req.respond(tiny_http::Response::from_string(r#"{"required":false}"#))
                    .unwrap();
                let req = server
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap()
                    .unwrap();
                assert_eq!(req.url(), format!("/api/resources/{resource}/original"));
                let item = json!({"id":"original", "revision":8,"kind":"bot","package":{"nativeRisu":{"card":{}}},"program":{"nativeRisuPreset":{}}});
                req.respond(
                    tiny_http::Response::from_string(item.to_string()).with_status_code(status),
                )
                .unwrap();
                server
            });
            let output = cli()
                .arg("push-uimori")
                .arg(dir)
                .args(["--url", &url])
                .output()
                .unwrap();
            let server = worker.join().unwrap();
            assert!(!output.status.success());
            assert!(server.try_recv().unwrap().is_none());
            let err = String::from_utf8_lossy(&output.stderr);
            assert!(
                err.contains(if status == 404 {
                    "404"
                } else {
                    "r7, 서재 r8"
                }),
                "{err}"
            );
            assert_eq!(fs::read(path).unwrap(), original);
        }
    }
}

#[test]
fn stdin_cases_preserve_order_long_input_and_base_options() {
    let root = tempfile::tempdir().unwrap();
    init_workspace(root.path(), ArtifactKind::Charx, "Batch").unwrap();
    let mut command = cli();
    command
        .arg("simulate")
        .arg(root.path())
        .args(["--json", "--cases-stdin", "--var", "hp=5"]);
    let mut process = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let long = "안녕".repeat(20000);
    let input = json!([{"input_text":long},{"label":"custom","input_text":"{{getvar::hp}}"},{"input_text":"{{getvar::hp}}","variables":{"hp":"3"}}]);
    process
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = process.wait_with_output().unwrap();
    assert!(output.status.success());
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(data[0]["label"], "case_1");
    assert_eq!(data[0]["after_regex"], long);
    assert_eq!(data[1]["label"], "custom");
    assert_eq!(data[1]["after_regex"], "5");
    assert_eq!(data[2]["after_regex"], "3");
}
