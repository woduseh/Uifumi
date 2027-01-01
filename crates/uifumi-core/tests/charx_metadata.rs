use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};
use uifumi_core::{
    codec_charx::{build_charx_bytes, parse_charx_bytes, parse_json_card},
    codec_risum::{build_risum, parse_risum},
    diff::{diff_targets, DiffStatus},
    doctor::{
        unpack_and_verify_fast, verify_archive_bytes_roundtrip, verify_archive_roundtrip,
        verify_unpacked_roundtrip,
    },
    workspace::{
        init_workspace, pack_from_dir, pack_to_bytes, read_raw_sidecar, unpack_bytes_to_dir,
        write_raw_sidecar, ArtifactKind,
    },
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
fn card_roundtrip_keeps_unknown_fields_without_scanning_for_chat_like_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let fields = json!({
        "name": "Synthetic", "type": "risuChatExtra", "message": [], "note": "test",
        "extensions": {"vendor": {"type": "risuAllChats", "data": [1, 2]}}
    });
    let mut custom_fields = fields.clone();
    custom_fields["type"] = json!("risuAllChats");
    custom_fields["data"] = json!(["vendor"]);
    let cards = [
        fields,
        json!({"spec": "chara_card_v2", "spec_version": "2.0", "data": custom_fields}),
        json!({"spec": "chara_card_v3", "spec_version": "3.0", "data": custom_fields}),
    ];
    for (idx, card) in cards.iter().enumerate() {
        let ws = tmp.path().join(idx.to_string());
        unpack_bytes_to_dir("json", "card", &serde_json::to_vec(card).unwrap(), &ws).unwrap();
        let packed = parse_charx_bytes(&pack_to_bytes(&ws).unwrap().2).unwrap();
        for (key, value) in card.get("data").unwrap_or(card).as_object().unwrap() {
            assert_eq!(&packed.card["data"][key], value);
        }
    }
}

#[test]
fn previously_promoted_chat_payloads_cannot_be_republished() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("legacy");
    init_workspace(&ws, ArtifactKind::Charx, "Legacy").unwrap();
    let mut raw = read_raw_sidecar(&ws);
    let chat = json!({"message": [], "note": "private-note"});
    for card in [
        json!({"spec": "chara_card_v3", "type": "risuChat", "ver": 1, "data": chat}),
        json!({"spec": "chara_card_v3", "data": {"type": "risuAllChats", "ver": 2, "data": [chat]}}),
        json!({"spec": "chara_card_v3", "data": {"type": "risuAllChats", "data": [chat]}}),
    ] {
        raw.card = Some(card.clone());
        write_raw_sidecar(&ws, &raw).unwrap();
        let err = pack_to_bytes(&ws).unwrap_err().to_string();
        assert!(err.contains(".uifumi/raw.json") && err.contains("RisuAI 채팅 가져오기"));
        assert_eq!(read_raw_sidecar(&ws).card.as_ref(), Some(&card));

        let mut archive = parse_json_card(b"{}").unwrap();
        archive.card = card.clone();
        assert!(build_charx_bytes(&archive).is_err());
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("card.json", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&serde_json::to_vec(&card).unwrap()).unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let err = verify_archive_bytes_roundtrip("charx", "legacy.charx", &bytes).unwrap_err();
        assert!(err.to_string().contains("RisuAI 채팅 가져오기"));
    }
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
        verify_archive_bytes_roundtrip("charx", "test", &bytes).unwrap_err(),
        verify_archive_roundtrip(&input).unwrap_err(),
    ] {
        assert!(error.to_string().contains("경로 충돌"));
        assert!(!ws.join("assets").exists());
    }
}

#[test]
fn doctor_checks_real_zip_payloads_and_preserves_metadata_across_a_prefixed_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("prefixed.CHARX");
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let card = json!({
        "spec": "chara_card_v3", "spec_version": "3.0",
        "data": {
            "name": "prefixed", "description": "", "first_mes": "hello",
            "assets": [{"type":"other","uri":"embeded://assets/other/sample.webp",
                        "name":"an alias","ext":"webp","vendor":42}],
            "extensions":{"risuai":{"onboarding":{"title":"Welcome","vendor":"keep"}}}
        }
    });
    zip.start_file("card.json", opts).unwrap();
    zip.write_all(&serde_json::to_vec(&card).unwrap()).unwrap();
    for (name, data) in [
        ("x_meta/info.json", r#"{"source":17}"#),
        ("x_meta/raw.json", "{invalid JSON"),
        ("vendor/readme.txt", "extra"),
    ] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.start_file("assets/other/sample.webp", opts).unwrap();
    zip.write_all(&vec![17; 5 * 1024 * 1024]).unwrap();
    // An embedded file can contain a central directory signature of its own.
    zip.write_all(b"PK\x01\x02").unwrap();
    zip.write_all(&[0xff; 48]).unwrap();
    zip.write_all(b"unique-tail").unwrap();
    // Exercise a ZIP header split across the prefix scanner's buffer boundary.
    let mut bytes = vec![b'x'; 65534];
    bytes.extend(zip.finish().unwrap().into_inner());
    fs::write(&src, &bytes).unwrap();
    let file_report = verify_archive_roundtrip(&src).unwrap();
    assert!(file_report.ok, "{file_report:?}");
    assert_eq!(file_report.asset_count, 3);
    let byte_report =
        verify_archive_bytes_roundtrip(".CHARX", &file_report.source_label, &bytes).unwrap();
    assert_eq!(json!(file_report), json!(byte_report));

    // The ZIP index and sizes are still intact. Only reading to EOF detects the bad CRC.
    let tail = bytes.windows(11).position(|w| w == b"unique-tail").unwrap();
    bytes[tail] ^= 1;
    fs::write(&src, &bytes).unwrap();
    assert!(verify_archive_roundtrip(&src).is_err());
    assert!(verify_archive_bytes_roundtrip(".CHARX", "test", &bytes).is_err());
    let destination = tmp.path().join("incomplete");
    assert!(unpack_bytes_to_dir("charx", "test", &bytes, &destination).is_err());
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
    assert!(unpack_and_verify_fast(&src, &destination).is_err());
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
}

#[test]
fn standalone_risum_keeps_each_payload_with_its_tuple_and_unknown_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("mixed.risum");
    let work = tmp.path().join("module");
    let module = json!({
        "type": "risuModule", "x-wrapper": {"format": 5},
        "module": {
            "name": "Mixed", "id": "test", "description": "", "x-vendor": "v",
            "assets": [
                ["Zulu", "asset:z", "png", {"scale": 1.5}, null],
                ["Alpha", "", "webp"],
                ["Twin", "asset:x", "png"],
                ["Twin", "asset:y", "png", {"slot": 4}]
            ]
        }
    });
    let payloads = vec![vec![9; 12], vec![2; 3], vec![3; 4], vec![4; 4]];
    let bytes = build_risum(&module, &payloads).unwrap();
    fs::write(&src, &bytes).unwrap();
    let (_, _, fast) = unpack_and_verify_fast(&src, &work).unwrap();
    for report in [
        fast,
        verify_archive_bytes_roundtrip("risum", "mixed", &bytes).unwrap(),
        verify_archive_roundtrip(&src).unwrap(),
        verify_unpacked_roundtrip(&src, &work).unwrap(),
    ] {
        assert!(report.ok, "{report:?}");
        assert_eq!(report.asset_count, 4);
    }

    let raw = read_raw_sidecar(&work);
    assert!(raw.risum_asset_map[1].extra.is_empty());
    assert!(json!(raw.risum_asset_map[1]).get("extra").is_none());
    let original = parse_risum(&pack_to_bytes(&work).unwrap().2).unwrap();
    assert_eq!(original.assets, payloads);
    assert_eq!(
        original.module_json["module"]["assets"],
        module["module"]["assets"]
    );
    assert_eq!(original.module_json["x-wrapper"], module["x-wrapper"]);

    uifumi_core::assets::rename_workspace_asset(&work, &raw.risum_asset_map[0].file_path, "Bravo")
        .unwrap();
    fs::remove_file(work.join(&raw.risum_asset_map[1].file_path)).unwrap();
    fs::write(work.join("assets/A.png"), [6, 6]).unwrap();
    let changed = parse_risum(&pack_to_bytes(&work).unwrap().2).unwrap();
    assert_eq!(
        changed.assets,
        [vec![9; 12], vec![3; 4], vec![4; 4], vec![6, 6]]
    );
    assert_eq!(
        changed.module_json["module"]["assets"],
        json!([
            ["Bravo", "asset:z", "png", {"scale": 1.5}, null],
            ["Twin", "asset:x", "png"],
            ["Twin", "asset:y", "png", {"slot": 4}],
            ["A", "", "png"]
        ])
    );
    assert!(!verify_unpacked_roundtrip(&src, &work).unwrap().ok);
    let truncated = &bytes[..bytes.len() - 2];
    fs::write(&src, truncated).unwrap();
    assert!(verify_archive_roundtrip(&src).is_err());
    assert!(verify_archive_bytes_roundtrip("risum", "broken", truncated).is_err());
}

#[test]
fn doctor_reports_bindings_dropped_by_repacking_instead_of_comparing_the_workspace_to_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("missing.charx");
    let mut zip = ZipWriter::new(fs::File::create(&src).unwrap());
    zip.start_file("card.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(
        br#"{"spec":"chara_card_v3","spec_version":"3.0","data":{
        "name":"lost","description":"","first_mes":"","assets":[
            {"uri":"embeded://assets/missing.png","name":"alias","vendor":"must survive"}
        ]}}"#,
    )
    .unwrap();
    zip.finish().unwrap();
    let bytes = fs::read(&src).unwrap();
    for report in [
        verify_archive_roundtrip(&src).unwrap(),
        verify_archive_bytes_roundtrip("charx", "memory", &bytes).unwrap(),
    ] {
        assert!(!report.ok);
        assert!(report
            .drifts
            .iter()
            .any(|d| d.pointer == "/card/data/assets/0"));
    }
    assert_eq!(fs::read(&src).unwrap(), bytes);
}
