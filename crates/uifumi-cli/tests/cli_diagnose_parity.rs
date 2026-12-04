use serde_json::Value;
use std::{fs, process::Command};
use uifumi_core::{
    diagnose::diagnose_workspace,
    workspace::{init_workspace, ArtifactKind},
};

#[test]
fn cli_diagnose_json_matches_core_report() {
    let stage = tempfile::tempdir().unwrap();
    init_workspace(stage.path(), ArtifactKind::Charx, "CliParity").unwrap();
    fs::write(stage.path().join("variables.txt"), "hp=100\n").unwrap();
    fs::write(
        stage.path().join("first-message.md"),
        "{{#when::var::hp}}HP={{getvar::hp}}",
    )
    .unwrap();

    let core_report = diagnose_workspace(stage.path()).unwrap();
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
}
