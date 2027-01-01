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

#[test]
fn cli_and_studio_stop_chat_exports_before_writing_a_workspace() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("history.JSON");
    let ws = root.path().join("workspace");
    let export = json!({
        "type": "risuAllChats", "ver": 2, "folders": [],
        "data": [{"name": "test", "note": "private-note", "message": [], "localLore": []}]
    });
    fs::write(&input, export.to_string()).unwrap();
    let check_error = |error: &str| {
        assert!(
            error.contains("risuAllChats") && error.contains("RisuAI 채팅 가져오기"),
            "{error}"
        );
        assert!(!error.contains("private-note"));
        assert!(!ws.exists());
    };
    for flag in [None, Some("--verify")] {
        let output = cli()
            .arg("unpack")
            .arg(&input)
            .arg(&ws)
            .args(flag)
            .output()
            .unwrap();
        assert!(!output.status.success());
        check_error(&String::from_utf8_lossy(&output.stderr));
    }
    let doctor = cli()
        .args(["doctor", "--json"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(!doctor.status.success());
    let report: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    check_error(report[0]["error"].as_str().unwrap());

    let session = StudioSession::new();
    for (command, params) in [
        ("inspect_dropped_path", json!({"path":input})),
        (
            "open_archive_unpack",
            json!({"sourcePath":input,"targetDir":ws}),
        ),
        ("doctor_target", json!({"targetPath":input})),
    ] {
        check_error(&session.dispatch_with_meta(command, params).unwrap_err());
    }
    assert_eq!(fs::read_to_string(input).unwrap(), export.to_string());
}

#[test]
fn doctor_keeps_batch_order_json_and_failure_status_for_a_damaged_archive() {
    let root = tempfile::tempdir().unwrap();
    let ws = root.path().join("work");
    let good = root.path().join("good.charx");
    let bad = root.path().join("bad.charx");
    init_workspace(&ws, ArtifactKind::Charx, "Archive").unwrap();
    uifumi_core::workspace::pack_from_dir(&ws, &good).unwrap();
    let bytes = fs::read(&good).unwrap();
    fs::write(&bad, &bytes[..bytes.len() / 2]).unwrap();

    let check = cli()
        .args(["doctor", "--json"])
        .args([&good, &bad, &ws])
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    let results: Vec<Value> = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["source_label"], json!(good));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["source_label"], json!(bad));
    assert_eq!(results[1]["ok"], false);
    assert!(results[1]["error"].is_string());
    assert_eq!(results[2]["ok"], true);
    assert!(results[2]["source_label"]
        .as_str()
        .unwrap()
        .ends_with("(Archive.charx)"));
    assert_eq!(fs::read(good).unwrap(), bytes);
    assert_eq!(fs::read(bad).unwrap(), &bytes[..bytes.len() / 2]);
}

fn link(dir: &Path, url: String, kind: &str) {
    save_uimori_link(
        dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: url,
            target_id: "original".into(),
            resource_kind: kind.into(),
            content_kind: None,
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
fn missing_remote_never_falls_back_to_create_and_ahead_remote_syncs_frictionlessly_unless_cas_requested(
) {
    for (kind, resource) in [
        (ArtifactKind::Charx, "content"),
        (ArtifactKind::Risup, "prompt-preset"),
    ] {
        // 1) Missing remote (404) must fail cleanly without falling back to creating a duplicate item
        {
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
                req.respond(tiny_http::Response::from_string(r#"{"code":"NOT_FOUND"}"#).with_status_code(404))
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
            assert!(err.contains("404"), "{err}");
            assert_eq!(fs::read(path).unwrap(), original);
        }

        // 2) Ahead remote (r8 while local link had r7): explicit --expected-revision 7 rejects,
        //    while default frictionless push updates cleanly on top of r8 -> r9.
        {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            init_workspace(dir, kind, "Local").unwrap();
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let url = format!("http://{}", server.server_addr());
            link(dir, url.clone(), resource);
            let path = dir.join(".uifumi/uimori-link.json");
            let original = fs::read(&path).unwrap();
            let worker = thread::spawn(move || {
                // First CLI call (--expected-revision 7): session + GET (stops before save)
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
                let item = json!({
                    "id": "original",
                    "revision": 8,
                    "kind": "bot",
                    "role": "main",
                    "package": { "version": 2, "nativeRisu": { "version": 1, "card": {}, "assets": [] } },
                    "program": { "version": 1, "nativeRisuPreset": { "version": 1, "preset": {} } },
                    "values": {}
                });
                req.respond(tiny_http::Response::from_string(item.to_string()))
                    .unwrap();

                // Second CLI call (default frictionless): session + GET + POST /api/resources/save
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
                req.respond(tiny_http::Response::from_string(item.to_string()))
                    .unwrap();
                let mut save_req = server
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap()
                    .unwrap();
                assert_eq!(save_req.url(), "/api/resources/save");
                let mut body = Vec::new();
                let _ = save_req.as_reader().read_to_end(&mut body);
                let parsed: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(parsed["expectedRevision"], 8);
                save_req
                    .respond(tiny_http::Response::from_string(
                        r#"{"saved":{"id":"original","revision":9},"created":false}"#,
                    ))
                    .unwrap();
                server
            });

            let cas_blocked = cli()
                .arg("push-uimori")
                .arg(dir)
                .args(["--url", &url, "--expected-revision", "7"])
                .output()
                .unwrap();
            assert!(!cas_blocked.status.success());
            let err = String::from_utf8_lossy(&cas_blocked.stderr);
            assert!(err.contains("r7, 서재 r8"), "{err}");
            assert_eq!(fs::read(&path).unwrap(), original);

            let frictionless_ok = cli()
                .arg("push-uimori")
                .arg(dir)
                .args(["--url", &url])
                .output()
                .unwrap();
            let server = worker.join().unwrap();
            assert!(
                frictionless_ok.status.success(),
                "{}",
                String::from_utf8_lossy(&frictionless_ok.stderr)
            );
            assert!(server.try_recv().unwrap().is_none());
            let out: Value = serde_json::from_slice(&frictionless_ok.stdout).unwrap();
            assert_eq!(out["synced_in_place"], true);
            assert_eq!(out["revision"], 9);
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
