use serde_json::{json, Value};
use std::{fs, process::Command};
use uifumi_core::{
    diagnose::diagnose_workspace,
    session::StudioSession,
    workspace::{init_workspace, ArtifactKind},
};

#[test]
fn cli_and_studio_diagnose_json_match_core_report_including_sidecar_rules() {
    let stage = tempfile::tempdir().unwrap();
    init_workspace(stage.path(), ArtifactKind::Charx, "CliParity").unwrap();
    fs::write(stage.path().join("variables.txt"), "hp=100\n").unwrap();
    fs::write(
        stage.path().join("first-message.md"),
        "{{#when::var::hp}}HP={{getvar::hp}}",
    )
    .unwrap();
    // Create a dangling folder entry in lorebook/_order.yaml to verify workspace sidecar rules
    // fire identically across core, CLI, and StudioSession.
    let lore_dir = stage.path().join("lorebook");
    fs::create_dir_all(&lore_dir).unwrap();
    fs::write(
        lore_dir.join("_order.yaml"),
        "folders:\n  - id: existing\n    name: Existing\norder:\n  - folder:ghost\n",
    )
    .unwrap();

    let core_report = diagnose_workspace(stage.path()).unwrap();
    assert!(
        core_report
            .findings
            .iter()
            .any(|f| f.code == "lore.folder-order-mismatch" && f.file == "lorebook/_order.yaml"),
        "expected sidecar/folder diagnostic in core report: {:?}",
        core_report.findings
    );

    let output = Command::new(env!("CARGO_BIN_EXE_uifumi"))
        .args(["diagnose", stage.path().to_str().unwrap(), "--json"])
        .output()
        .expect("execute uifumi diagnose --json");

    assert!(
        !output.status.success(),
        "diagnose must exit non-zero when core reports errors"
    );
    let cli_json: Value =
        serde_json::from_slice(&output.stdout).expect("parse CLI diagnose --json output");
    assert_eq!(cli_json["ok"], core_report.ok);
    assert_eq!(cli_json["error_count"], core_report.error_count);
    assert_eq!(cli_json["warning_count"], core_report.warning_count);
    assert_eq!(
        cli_json["findings"].as_array().map(Vec::len),
        Some(core_report.findings.len())
    );

    let session = StudioSession::new();
    let ws_str = stage.path().to_string_lossy().to_string();
    session
        .dispatch_with_meta("load_workspace", json!({ "workspaceDir": ws_str }))
        .unwrap();
    let studio_out = session
        .dispatch_with_meta("diagnose_workspace", json!({ "workspaceDir": ws_str }))
        .unwrap();
    let studio_json = studio_out.value;
    assert_eq!(studio_json["ok"], core_report.ok);
    assert_eq!(studio_json["error_count"], core_report.error_count);
    assert_eq!(studio_json["warning_count"], core_report.warning_count);
    assert_eq!(
        studio_json["findings"].as_array().map(Vec::len),
        Some(core_report.findings.len())
    );
}
