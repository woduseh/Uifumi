use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};
use uifumi_core::{
    codec_charx::parse_charx_bytes,
    codec_risum::build_risum,
    diff::{diff_targets, DiffStatus},
    doctor::{unpack_and_verify_fast, verify_archive_roundtrip, verify_unpacked_roundtrip},
    workspace::{pack_from_dir, pack_to_bytes, read_raw_sidecar, unpack_bytes_to_dir, write_raw_sidecar},
};
use zip::{write::SimpleFileOptions, ZipWriter};

fn fixture_with_sys(path: &Path, scenario: &str, system_prompt: &str, name: &str) -> Value {
    let assets = json!([
        {"type": "x-risu-asset", "uri": "embeded://assets/other/file_17.png",
            "name": name, "ext": "png", "x-vendor": {"variant": 2}},
        {"type": "emotion", "uri": "embedded://assets/other/file_17.png",
            "name": "friendly", "ext": "png"},
        {"type": "icon", "uri": "embeded://assets/icon/avatar.png", "name": "main", "ext": "png"},
        {"type": "other", "uri": "https://example.com/keep.png", "name": "remote", "ext": "png"}
    ]);
    let card = json!({
        "spec": "chara_card_v3", "spec_version": "3.0",
        "data": {
            "name": "test", "description": "", "first_mes": "{{img::smile}}",
            "scenario": scenario, "system_prompt": system_prompt, "assets": assets,
            "character_book": {"entries": [], "name": "custom", "extensions": {"vendor": 12}}
        }
    });
    let module = json!({"type": "risuModule", "module": {
        "id": "m", "name": "m", "assets": [["sound", "", "ogg"]]
    }});
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    for (file, bytes) in [
        ("card.json", serde_json::to_vec(&card).unwrap()),
        ("assets/icon/avatar.png", vec![2, 3]),
        ("assets/other/file_17.png", vec![4, 5]),
        ("module.risum", build_risum(&module, &[vec![6, 7]]).unwrap()),
        ("other.dat", vec![8, 9]),
    ] {
        zip.start_file(file, SimpleFileOptions::default()).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap();
    card
}

fn fixture(path: &Path, scenario: &str, name: &str) -> Value {
    fixture_with_sys(path, scenario, "default-sys", name)
}

#[test]
fn archive_metadata_survives_both_export_paths_and_independent_inspection() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("input.charx");
    let expected = fixture(&src, "station", "smile");
    let ws = tmp.path().join("ws");
    let (_, _, report) = unpack_and_verify_fast(&src, &ws).unwrap();
    assert!(report.ok, "{report:?}");
    let diagnosis = uifumi_core::diagnose::diagnose_workspace(&ws).unwrap();
    assert!(!diagnosis.findings.iter().any(|f| f.code == "assets.missing-reference"));
    assert!(verify_archive_roundtrip(&src).unwrap().ok);
    let out = tmp.path().join("streamed.charx");
    pack_from_dir(&ws, &out).unwrap();
    let bytes = pack_to_bytes(&ws).unwrap().2;
    assert_eq!(bytes, fs::read(&out).unwrap());
    let packed = parse_charx_bytes(&bytes).unwrap();
    for field in ["assets", "scenario", "character_book", "first_mes"] {
        assert_eq!(packed.card["data"][field], expected["data"][field]);
    }
    assert_eq!(packed.risum_assets, vec![vec![6, 7]]);
    assert_eq!(packed.extra_entries[0].data, [8, 9]);
    assert!(diff_targets(&src, &out).unwrap().files.is_empty());
}

#[test]
fn verification_reports_lost_alias_and_embedded_module_payload() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("input.charx");
    fixture(&src, "station", "smile");
    let ws = tmp.path().join("ws");
    unpack_bytes_to_dir("charx", "source", &fs::read(&src).unwrap(), &ws).unwrap();
    let mut raw = read_raw_sidecar(&ws);
    raw.card.as_mut().unwrap()["data"]["assets"][0]["name"] = json!("file_17");
    raw.charx_risum_assets_b64.clear();
    write_raw_sidecar(&ws, &raw).unwrap();
    let report = verify_unpacked_roundtrip(&src, &ws).unwrap();
    assert!(!report.ok);
    assert!(report.drifts.iter().any(|d| d.pointer == "/card/data/assets/0/name"));
    assert_eq!(report.asset_mismatches.len(), 1);
    raw.extra_entries_b64[0].1 = "broken%%%".to_string();
    write_raw_sidecar(&ws, &raw).unwrap();
    assert!(pack_to_bytes(&ws).is_err());
    assert!(verify_unpacked_roundtrip(&src, &ws).is_err());
}

#[test]
fn diff_includes_residual_card_fields_and_asset_bindings_without_binary_payloads() {
    let tmp = tempfile::tempdir().unwrap();
    let left = tmp.path().join("before.charx");
    let right = tmp.path().join("after.charx");
    fixture(&left, "station", "smile");
    for (scenario, sys, name, expected_path, changed) in [
        ("theater", "default-sys", "smile", "scenario.md", "theater"),
        ("station", "custom-sys", "smile", ".uifumi/raw.json", "custom-sys"),
        ("station", "default-sys", "wave", ".uifumi/raw.json", "wave"),
    ] {
        fixture_with_sys(&right, scenario, sys, name);
        let report = diff_targets(&left, &right).unwrap();
        assert_eq!(report.files.len(), 1, "{report:?}");
        let file = &report.files[0];
        assert_eq!(file.path, expected_path);
        assert_eq!(file.status, DiffStatus::Modified);
        let ud = file.unified_diff.as_deref().unwrap();
        assert!(ud.contains(changed));
        assert!(!ud.contains("CAk="));
    }
}

#[test]
fn case_collisions_fail_before_either_asset_is_extracted() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("collision.charx");
    let ws = temp.path().join("workspace");
    let mut zip = ZipWriter::new(fs::File::create(&input).unwrap());
    for (path, text) in [
        ("card.json", r#"{"data":{"name":"Test"}}"#),
        ("assets/other/File.png", "original"),
        ("assets/other/file.png", "different"),
    ] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let bytes = fs::read(&input).unwrap();
    for error in [
        unpack_bytes_to_dir("charx", "test", &bytes, &ws).unwrap_err(),
        unpack_and_verify_fast(&input, &ws).unwrap_err(),
    ] {
        assert!(error.to_string().contains("경로 충돌"));
        assert!(!ws.join("assets").exists());
    }
}
