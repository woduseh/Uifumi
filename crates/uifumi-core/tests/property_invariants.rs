use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Cursor,
};
use uifumi_core::{
    cbs::{analyze_cbs, parse_cbs_cst, Severity},
    codec_charx::{build_charx_bytes, CharxArchive, CharxAsset},
    codec_risum::build_risum,
    codec_risup::{build_risup, parse_risup, RisupArchive, RisupCompressionMode},
    doctor::verify_archive_roundtrip,
    frontmatter::{normalize_lf, parse_frontmatter_with_flag, render_frontmatter},
    rpack,
    workspace::{
        init_workspace, load_workspace, materialize_workspace_files,
        save_workspace_incremental_with_options, ArtifactKind,
    },
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct TestMeta {
    #[serde(default)]
    title: String,
    #[serde(default)]
    keys: String,
    #[serde(default)]
    order: i64,
    #[serde(default)]
    active: bool,
}

fn safe_text_strategy() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("일반 텍스트".to_string()),
            Just("hello: world".to_string()),
            Just("---".to_string()),
            Just("  trailing  ".to_string()),
            Just("line1\nline2".to_string()),
            Just("{{getvar::hp}}".to_string()),
            Just("emoji 🎭✨".to_string()),
            "[a-zA-Z0-9 _:\\-\\.\\n]{0,24}",
        ],
        0..6,
    )
    .prop_map(|parts| parts.join(""))
}

fn cbs_fuzz_strategy() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("{{".to_string()),
            Just("}}".to_string()),
            Just("::".to_string()),
            Just("#when::".to_string()),
            Just("#each::".to_string()),
            Just(":else".to_string()),
            Just("/".to_string()),
            Just("getvar::hp".to_string()),
            Just("setvar::hp::10".to_string()),
            Just("calc::1+2".to_string()),
            Just("한글".to_string()),
            Just("\n".to_string()),
            "[a-zA-Z0-9_{}:\\- ]{0,8}",
        ],
        0..24,
    )
    .prop_map(|parts| parts.join(""))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn rpack_roundtrip_and_streaming_parity(data in prop::collection::vec(any::<u8>(), 0..4096)) {
        let encoded = rpack::encode(&data);
        let decoded = rpack::decode(&encoded);
        prop_assert_eq!(&decoded, &data);

        let mut in_place = data.clone();
        rpack::encode_in_place(&mut in_place);
        prop_assert_eq!(&in_place, &encoded);
        rpack::decode_in_place(&mut in_place);
        prop_assert_eq!(&in_place, &data);

        let mut streamed = Vec::new();
        let mut cursor = Cursor::new(&data);
        let n = rpack::copy_encoded(&mut cursor, &mut streamed).unwrap();
        prop_assert_eq!(n as usize, data.len());
        prop_assert_eq!(&streamed, &encoded);
    }

    #[test]
    fn frontmatter_lossless_roundtrip_unicode_colons_delimiters(
        title in safe_text_strategy(),
        keys in safe_text_strategy(),
        order in -1000i64..1000i64,
        active in any::<bool>(),
        body in safe_text_strategy(),
    ) {
        // YAML / frontmatter normalizes line endings to LF; verify LF-normalized equality
        let meta = TestMeta {
            title: normalize_lf(&title),
            keys: normalize_lf(&keys),
            order,
            active,
        };
        let norm_body = normalize_lf(&body);
        let rendered = render_frontmatter(&meta, &norm_body).unwrap();
        let (parsed, parsed_body, has_fm): (TestMeta, String, bool) =
            parse_frontmatter_with_flag(&rendered).unwrap();
        prop_assert!(has_fm);
        prop_assert_eq!(parsed, meta);
        prop_assert_eq!(parsed_body, norm_body);
    }

    #[test]
    fn cbs_parser_and_analyzer_never_panic_on_arbitrary_input(text in cbs_fuzz_strategy()) {
        let _nodes = parse_cbs_cst(&text);
        let analysis = analyze_cbs(&text);
        for issue in &analysis.issues {
            prop_assert!(issue.line >= 1);
            prop_assert!(issue.column >= 1);
        }
    }

    #[test]
    fn cbs_balanced_when_blocks_have_zero_unclosed_errors(
        var_name in "[a-z][a-z0-9_]{0,10}",
        inner_text in "[a-zA-Z0-9 가-힣 ]{0,24}",
        else_text in "[a-zA-Z0-9 가-힣 ]{0,24}",
    ) {
        let doc = format!("{{{{#when::var::{var_name}}}}}{inner_text}{{{{:else}}}}{else_text}{{{{/}}}}");
        let analysis = analyze_cbs(&doc);
        let errors: Vec<_> = analysis
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .collect();
        prop_assert!(errors.is_empty(), "unexpected errors for balanced block: {:?}", errors);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]

    #[test]
    fn charx_codec_roundtrip_invariants(
        name in "[A-Za-z0-9가-힣 _-]{1,20}",
        first_mes in "[A-Za-z0-9가-힣 \\n\\{\\}:]{0,60}",
        lore_body in "[A-Za-z0-9가-힣 \\n]{0,60}",
        vendor_note in "[A-Za-z0-9가-힣 _-]{1,24}",
        xmeta_val in "[A-Za-z0-9_-]{1,24}",
        extra_bytes in prop::collection::vec(any::<u8>(), 4..64),
        asset_bytes in prop::collection::vec(any::<u8>(), 16..256),
    ) {
        let stage = tempfile::tempdir().unwrap();
        let charx_path = stage.path().join("prop.charx");

        let mut x_meta = BTreeMap::new();
        x_meta.insert("0".into(), json!({ "type": "custom", "tag": xmeta_val }));

        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": name,
                    "description": "prop desc",
                    "first_mes": first_mes,
                    "character_book": { "entries": [] },
                    "extensions": {
                        "risuai": {
                            "defaultVariables": "hp=100\n",
                            "unknownRisuField": vendor_note
                        },
                        "unknownVendor": {
                            "flag": true,
                            "note": vendor_note
                        }
                    }
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "PropMod",
                    "description": "",
                    "id": "prop-mod-1",
                    "unknownModuleField": { "v": vendor_note },
                    "lorebook": [{
                        "id": "lore_prop_1",
                        "key": "alpha",
                        "secondkey": "",
                        "comment": "PropLore",
                        "content": lore_body,
                        "mode": "normal",
                        "insertorder": 100,
                        "alwaysActive": false,
                        "selective": false,
                        "useRegex": false
                    }],
                    "regex": [],
                    "trigger": [],
                    "assets": []
                }
            })),
            risum_assets: vec![],
            assets: vec![CharxAsset {
                path: "assets/other/blob.bin".into(),
                data: asset_bytes,
            }],
            x_meta,
            extra_entries: vec![CharxAsset {
                path: "extra/vendor.dat".into(),
                data: extra_bytes,
            }],
        };

        let bytes = build_charx_bytes(&archive).unwrap();
        fs::write(&charx_path, bytes).unwrap();

        let report = verify_archive_roundtrip(&charx_path).unwrap();
        prop_assert!(
            report.ok,
            "charx roundtrip drift: {:?} {:?}",
            report.drifts,
            report.asset_mismatches
        );
    }

    #[test]
    fn risum_codec_roundtrip_invariants(
        mod_name in "[A-Za-z0-9가-힣 _-]{1,20}",
        vendor_ext in "[A-Za-z0-9_-]{1,24}",
        blob_a in prop::collection::vec(any::<u8>(), 8..256),
        blob_b in prop::collection::vec(any::<u8>(), 8..256),
    ) {
        let stage = tempfile::tempdir().unwrap();
        let risum_path = stage.path().join("prop.risum");

        let module_json = json!({
            "type": "risuModule",
            "module": {
                "name": mod_name,
                "description": "proptest risum",
                "id": "risum-prop-id",
                "customVendorMeta": { "token": vendor_ext, "nested": [1, 2] },
                "lorebook": [],
                "regex": [],
                "trigger": [],
                "assets": [
                    ["sprite_a", "", "bin"],
                    ["sprite_b", "", "bin"]
                ]
            }
        });
        let bytes = build_risum(&module_json, &[blob_a, blob_b]).unwrap();
        fs::write(&risum_path, bytes).unwrap();

        let report = verify_archive_roundtrip(&risum_path).unwrap();
        prop_assert!(
            report.ok,
            "risum roundtrip drift: {:?} {:?}",
            report.drifts,
            report.asset_mismatches
        );
    }

    #[test]
    fn risup_codec_roundtrip_invariants(
        preset_name in "[A-Za-z0-9가-힣 _-]{1,20}",
        main_prompt in "[A-Za-z0-9가-힣 \\n]{0,60}",
        vendor_ext in "[A-Za-z0-9_-]{1,24}",
        mode_idx in 0u8..3u8,
    ) {
        let compression_mode = match mode_idx {
            0 => RisupCompressionMode::Gzip,
            1 => RisupCompressionMode::Zlib,
            _ => RisupCompressionMode::Raw,
        };
        let mut envelope_extras = serde_json::Map::new();
        envelope_extras.insert("customFlag".into(), json!("ok"));
        let archive = RisupArchive {
            preset: json!({
                "name": preset_name,
                "mainPrompt": main_prompt,
                "jailbreak": "jb",
                "globalNote": "gn",
                "temperature": 80,
                "maxContext": 4096,
                "maxResponse": 512,
                "customPromptTemplateToggle": "mode=모드=check\n",
                "unknownPresetExt": { "tag": vendor_ext, "enabled": true }
            }),
            envelope_extras,
            compression_mode,
        };

        let encoded = build_risup(&archive).unwrap();
        let parsed = parse_risup(&encoded).unwrap();
        prop_assert_eq!(parsed.compression_mode, compression_mode);
        prop_assert_eq!(&parsed.preset["name"], &archive.preset["name"]);
        prop_assert_eq!(&parsed.preset["mainPrompt"], &archive.preset["mainPrompt"]);
        prop_assert_eq!(
            &parsed.preset["unknownPresetExt"],
            &archive.preset["unknownPresetExt"]
        );

        let stage = tempfile::tempdir().unwrap();
        let risup_path = stage.path().join("prop.risup");
        fs::write(&risup_path, &encoded).unwrap();
        let report = verify_archive_roundtrip(&risup_path).unwrap();
        prop_assert!(report.ok, "risup roundtrip drift: {:?}", report.drifts);
    }

    #[test]
    fn three_way_cas_never_clobbers_external_disk_edits(
        base_msg in "[a-zA-Z0-9가-힣 ]{1,30}",
        ours_msg in "[a-zA-Z0-9가-힣 ]{1,30}",
        disk_msg in "[a-zA-Z0-9가-힣 ]{1,30}",
    ) {
        prop_assume!(ours_msg != base_msg);
        prop_assume!(disk_msg != base_msg);
        prop_assume!(ours_msg != disk_msg);

        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "CasProp").unwrap();

        let mut doc = load_workspace(dir).unwrap();
        doc.first_message = base_msg.clone();
        let init_rep =
            save_workspace_incremental_with_options(dir, None, &doc, &HashSet::new()).unwrap();
        let baseline = materialize_workspace_files(&init_rep.document).unwrap();

        let fm_path = dir.join("first-message.md");
        fs::write(&fm_path, &disk_msg).unwrap();

        let mut edited = init_rep.document.clone();
        edited.first_message = ours_msg.clone();

        let rep = save_workspace_incremental_with_options(
            dir,
            Some(&baseline),
            &edited,
            &HashSet::new(),
        )
        .unwrap();

        prop_assert_eq!(rep.conflicts.len(), 1);
        prop_assert_eq!(&rep.conflicts[0].path, "first-message.md");
        prop_assert_eq!(&rep.conflicts[0].baseline, &base_msg);
        prop_assert_eq!(&rep.conflicts[0].ours, &ours_msg);
        prop_assert_eq!(&rep.conflicts[0].disk, &disk_msg);
        prop_assert_eq!(fs::read_to_string(&fm_path).unwrap(), disk_msg);
    }
}

#[test]
fn risup_preserves_whitespace_only_optional_text_fields() {
    let archive = RisupArchive {
        preset: json!({
            "name": " ",
            "mainPrompt": " ",
            "jailbreak": "\n",
            "globalNote": "  ",
            "temperature": 80,
            "maxContext": 4096,
            "maxResponse": 512,
        }),
        envelope_extras: serde_json::Map::new(),
        compression_mode: RisupCompressionMode::Gzip,
    };
    let encoded = build_risup(&archive).unwrap();
    let stage = tempfile::tempdir().unwrap();
    let risup_path = stage.path().join("ws.risup");
    fs::write(&risup_path, &encoded).unwrap();
    let report = verify_archive_roundtrip(&risup_path).unwrap();
    assert!(report.ok, "whitespace-only risup drift: {:?}", report.drifts);
}
