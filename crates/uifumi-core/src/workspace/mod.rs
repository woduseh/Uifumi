mod load;
mod mappers;
mod materialize;
mod model;
mod pack;
mod residual;
mod slug;
mod triggers;
mod unpack;

pub(crate) fn target_has_content(dir: &std::path::Path) -> crate::Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn require_empty_target(dir: &std::path::Path) -> crate::Result<()> {
    if target_has_content(dir)? {
        return Err(crate::UifumiError::Format(format!(
            "대상 폴더에 기존 파일이 있습니다. 새 폴더를 선택하세요: {}", dir.display()
        )));
    }
    Ok(())
}

pub use load::{load_workspace, reload_workspace_paths, scan_assets};
pub use materialize::{
    materialize_workspace_files, materialize_workspace_with_doc, read_raw_sidecar, save_workspace,
    save_workspace_incremental, save_workspace_incremental_with_options, write_raw_sidecar,
};
pub(crate) use materialize::{
    check_save_conflicts, check_workspace_baselines_clean, collect_normalized_managed_disk_files,
    collect_normalized_managed_disk_files_under, load_raw_sidecar, read_normalized_disk_file,
    read_raw_bytes, save_delta_files_with_cas, workspace_changes, FileDelta,
};
pub use model::{
    ArtifactKind, AssetEntry, GreetingItem, IncrementalSaveReport, LorebookItem, LuaTriggerItem,
    PackReport, PromptBlockItem, RawSidecar, RegexItem, RisumAssetRecord, RootTextField,
    SaveConflict, WorkspaceDocument, WorkspaceManifest, WorkspacePatch, WorkspaceSummary,
    RESIDUAL_FORMAT_VERSION, WORKSPACE_FORMAT_VERSION,
};
pub use pack::{
    build_charx_doc_values, build_risum_doc_value, build_risup_doc_value, pack_from_dir,
    pack_to_bytes, summarize,
};
pub use slug::sanitize_slug;
pub(crate) use slug::write_atomic;
pub use triggers::rebuild_triggers;
pub use unpack::{init_workspace, unpack_bytes_to_dir, unpack_to_dir};
pub(crate) use unpack::{
    unpack_charx_archive, unpack_charx_file_streaming, unpack_risum_file_streaming,
    unpack_risup_archive,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec_risum::build_risum;
    use serde_json::{json, Value};
    use std::fs;

    #[test]
    fn incremental_save_preserves_external_agent_edits() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "TestBot").unwrap();

        let mut doc = load_workspace(dir).unwrap();
        doc.lorebook.push(LorebookItem {
            id: "lore_1".into(),
            comment: "Library".into(),
            keys: "book".into(),
            insert_order: 100,
            mode: "normal".into(),
            position: "before_char".into(),
            probability: 100,
            content: "Original lore".into(),
            ..Default::default()
        });
        save_workspace(dir, &doc).unwrap();

        let loaded = load_workspace(dir).unwrap();
        assert_eq!(loaded.lorebook[0].file_path, "lorebook/Library.md");
        let baseline = materialize_workspace_files(&loaded).unwrap();

        let lore1_path = dir.join("lorebook").join("Library.md");
        let existing_lore1 = fs::read_to_string(&lore1_path).unwrap();
        fs::write(
            &lore1_path,
            existing_lore1.replace("Original lore", "Agent updated lore"),
        )
        .unwrap();
        fs::write(
            dir.join("lorebook").join("AgentNote.md"),
            "---\ncomment: AgentNote\nkeys: agent\n---\nCreated by external agent\n",
        )
        .unwrap();

        let mut gui_doc = loaded.clone();
        gui_doc.first_message = "GUI updated first message".into();
        let report = save_workspace_incremental(dir, Some(&baseline), &gui_doc).unwrap();
        assert_eq!(report.written, vec!["first-message.md".to_string()]);
        assert!(report.deleted.is_empty());

        let reloaded = load_workspace(dir).unwrap();
        assert_eq!(reloaded.first_message, "GUI updated first message");
        assert_eq!(reloaded.lorebook.len(), 2);
        assert!(reloaded
            .lorebook
            .iter()
            .any(|l| l.content.contains("Agent updated lore")));
        assert!(reloaded
            .lorebook
            .iter()
            .any(|l| l.content.contains("Created by external agent")));
    }

    #[test]
    fn reordering_items_keeps_stable_filenames_and_only_updates_order_file() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "StableBot").unwrap();

        let mut doc = load_workspace(dir).unwrap();
        doc.lorebook.push(LorebookItem {
            id: "lore_a".into(),
            comment: "Alpha".into(),
            keys: "a".into(),
            insert_order: 100,
            mode: "normal".into(),
            position: "before_char".into(),
            probability: 100,
            content: "Alpha body".into(),
            ..Default::default()
        });
        doc.lorebook.push(LorebookItem {
            id: "lore_b".into(),
            comment: "Beta".into(),
            keys: "b".into(),
            insert_order: 100,
            mode: "normal".into(),
            position: "before_char".into(),
            probability: 100,
            content: "Beta body".into(),
            ..Default::default()
        });
        let first_save = save_workspace_incremental(dir, None, &doc).unwrap();
        let mut reordered = first_save.document.clone();
        assert_eq!(reordered.lorebook[0].file_path, "lorebook/Alpha.md");
        assert_eq!(reordered.lorebook[1].file_path, "lorebook/Beta.md");

        reordered.lorebook.swap(0, 1);
        let second_save =
            save_workspace_incremental(dir, Some(&first_save.snapshot), &reordered).unwrap();
        assert_eq!(second_save.written, vec!["lorebook/_order.yaml".to_string()]);
        assert!(second_save.deleted.is_empty());
        assert_eq!(second_save.document.lorebook[0].file_path, "lorebook/Beta.md");
        assert_eq!(second_save.document.lorebook[1].file_path, "lorebook/Alpha.md");
    }

    #[test]
    fn case_insensitive_slug_collisions_preserve_all_prompts_on_windows() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Risup, "CaseBot").unwrap();

        let mut doc = load_workspace(dir).unwrap();
        doc.prompts = vec![
            PromptBlockItem {
                id: "prompt_001".into(),
                block_type: "plain".into(),
                name: Some("<narrative_reference>".into()),
                text: "FIRST BLOCK".into(),
                ..Default::default()
            },
            PromptBlockItem {
                id: "prompt_002".into(),
                block_type: "plain".into(),
                name: Some("Narrative Reference".into()),
                text: "SECOND BLOCK".into(),
                ..Default::default()
            },
        ];
        save_workspace(dir, &doc).unwrap();

        let loaded = load_workspace(dir).unwrap();
        assert_eq!(loaded.prompts.len(), 2);
        assert_ne!(
            loaded.prompts[0].file_path.to_lowercase(),
            loaded.prompts[1].file_path.to_lowercase()
        );
        assert_eq!(loaded.prompts[0].text, "FIRST BLOCK");
        assert_eq!(loaded.prompts[1].text, "SECOND BLOCK");
    }

    #[test]
    fn residual_sidecar_strips_promoted_fields_and_cleared_fields_do_not_resurrect() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        let mod_doc = json!({
            "type": "risuModule",
            "module": {
                "name": "ZombieGuard",
                "description": "Original desc",
                "id": "mod-z1",
                "customModuleToggle": "hud=HUD=toggle",
                "backgroundEmbedding": "<style>.x{color:red}</style>",
                "defaultVariables": "hp=10",
                "unknownVendorFlag": { "keep": 777 },
                "lorebook": [
                    {
                        "id": "uuid-folder-1",
                        "key": "folder:f1",
                        "secondkey": "",
                        "comment": "Prog",
                        "content": "",
                        "mode": "folder",
                        "insertorder": 100,
                        "alwaysActive": true,
                        "selective": false,
                        "useRegex": false
                    }
                ],
                "regex": [],
                "trigger": [],
                "assets": []
            }
        });
        let risum_bytes = build_risum(&mod_doc, &[]).unwrap();
        unpack_bytes_to_dir("risum", "zg", &risum_bytes, dir).unwrap();

        let raw = read_raw_sidecar(dir);
        assert_eq!(raw.residual_version, RESIDUAL_FORMAT_VERSION);
        let residual_mod = raw
            .module_json
            .as_ref()
            .and_then(|v| v.get("module"))
            .and_then(|v| v.as_object())
            .unwrap();
        assert!(!residual_mod.contains_key("lorebook"));
        assert!(!residual_mod.contains_key("customModuleToggle"));
        assert!(!residual_mod.contains_key("backgroundEmbedding"));
        assert_eq!(residual_mod["unknownVendorFlag"]["keep"], 777);

        let mut doc = load_workspace(dir).unwrap();
        assert!(doc.lorebook[0].always_active);
        assert_eq!(doc.lorebook[0].id, "uuid-folder-1");
        doc.toggles.clear();
        doc.background_html.clear();
        save_workspace(dir, &doc).unwrap();

        let (_, _, repacked) = pack_to_bytes(dir).unwrap();
        let reparsed = crate::codec_risum::parse_risum(&repacked).unwrap();
        let m = &reparsed.module_json["module"];
        assert_eq!(m["customModuleToggle"], Value::String(String::new()));
        assert_eq!(m["backgroundEmbedding"], Value::String(String::new()));
        assert_eq!(m["unknownVendorFlag"]["keep"], 777);
        assert_eq!(m["lorebook"][0]["alwaysActive"], Value::Bool(true));
        assert_eq!(m["lorebook"][0]["id"], "uuid-folder-1");
    }

    #[test]
    fn deterministic_prng_fuzz_roundtrip_preserves_random_extensions_and_unicode() {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next_u64 = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };

        let samples = [
            "일반 한글 텍스트\n",
            "---",
            "line with trailing space \nsecond line\n\n",
            "emoji 🌏🔥 and : colons # hash",
            "",
        ];

        for case in 0..2 {
            let ext_num = (next_u64() % 10_000) as i64;
            let pick = |n: u64| samples[(n as usize) % samples.len()];
            let charx_bytes =
                crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
                    card: json!({
                        "spec": "chara_card_v3",
                        "spec_version": "3.0",
                        "data": {
                            "name": format!("FuzzCharx_{case}"),
                            "description": pick(next_u64()),
                            "first_mes": pick(next_u64()),
                            "character_book": { "entries": [] },
                            "extensions": {
                                "risuai": { "defaultVariables": "hp=10\n" },
                                "vendorExt": { "seed": ext_num, "note": pick(next_u64()) }
                            }
                        }
                    }),
                    module_json: Some(json!({
                        "type": "risuModule",
                        "module": {
                            "name": format!("FuzzMod_{case}"),
                            "description": "",
                            "id": format!("mod-{case}"),
                            "lorebook": [{
                                "id": format!("l_{case}"),
                                "key": "k1",
                                "secondkey": "",
                                "comment": pick(next_u64()),
                                "content": pick(next_u64()),
                                "mode": "normal",
                                "insertorder": 100,
                                "alwaysActive": false,
                                "selective": false,
                                "useRegex": false,
                                "customSeed": ext_num
                            }],
                            "regex": [],
                            "trigger": [{
                                "comment": "t",
                                "type": "start",
                                "conditions": [],
                                "effect": [{ "type": "triggerlua", "code": "\nlocal x = 1\n" }],
                                "lowLevelAccess": false
                            }],
                            "assets": []
                        }
                    })),
                    risum_assets: vec![],
                    assets: vec![crate::codec_charx::CharxAsset {
                        path: "assets/icon/main.png".into(),
                        data: vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
                    }],
                    x_meta: std::collections::BTreeMap::from([(
                        "fuzz".into(),
                        json!({ "seed": ext_num }),
                    )]),
                    extra_entries: vec![],
                })
                .unwrap();
            let rep = crate::doctor::verify_archive_bytes_roundtrip(
                "charx",
                &format!("fuzz_{case}.charx"),
                &charx_bytes,
            )
            .unwrap();
            assert!(rep.ok, "charx fuzz {case} drifted: {:?}", rep.drifts);
        }

        let ext_num = (next_u64() % 10_000) as i64;
        let pick = |n: u64| samples[(n as usize) % samples.len()];
        let risum_doc = json!({
            "type": "risuModule",
            "module": {
                "name": "FuzzRisum",
                "description": pick(next_u64()),
                "id": "mod-fuzz-risum",
                "lorebook": [{
                    "id": "lr1",
                    "key": "alpha",
                    "secondkey": "",
                    "comment": "유니코드 🌏",
                    "content": pick(next_u64()),
                    "mode": "normal",
                    "insertorder": 50,
                    "alwaysActive": true,
                    "selective": false,
                    "useRegex": false
                }],
                "regex": [],
                "trigger": [],
                "assets": [["sprite", "", "png"]],
                "unknownVendorExt": { "seed": ext_num, "note": pick(next_u64()) }
            }
        });
        let risum_bytes = build_risum(&risum_doc, &[vec![0x89, 0x50, 0x4E, 0x47, 1, 2]]).unwrap();
        let risum_rep =
            crate::doctor::verify_archive_bytes_roundtrip("risum", "fuzz.risum", &risum_bytes)
                .unwrap();
        assert!(
            risum_rep.ok,
            "risum fuzz drifted: {:?} / {:?}",
            risum_rep.drifts, risum_rep.asset_mismatches
        );

        for (case, mode) in [
            crate::codec_risup::RisupCompressionMode::Gzip,
            crate::codec_risup::RisupCompressionMode::Zlib,
            crate::codec_risup::RisupCompressionMode::Raw,
        ]
        .into_iter()
        .enumerate()
        {
            let ext_num = (next_u64() % 10_000) as i64;
            let pick = |n: u64| samples[(n as usize) % samples.len()];
            let preset = json!({
                "name": format!("FuzzPreset_{case}"),
                "temperature": (next_u64() % 120) as i64,
                "formatingOrder": [
                    { "token": "main" },
                    "personaPrompt",
                    { "token": "chats" }
                ],
                "promptTemplate": [
                    {
                        "type": "plain",
                        "name": "Block_A",
                        "role": "system",
                        "text": pick(next_u64()),
                        "customBlockProp": ext_num
                    },
                    {
                        "type": "description",
                        "name": "block_a",
                        "innerFormat": pick(next_u64()),
                        "text": ""
                    }
                ],
                "unknownPresetExt": { "seed": ext_num, "note": pick(next_u64()) }
            });
            let risup_bytes = crate::codec_risup::build_risup(&crate::codec_risup::RisupArchive {
                preset,
                envelope_extras: serde_json::Map::new(),
                compression_mode: mode,
            })
            .unwrap();
            let rep = crate::doctor::verify_archive_bytes_roundtrip(
                "risup",
                &format!("fuzz_{case}.risup"),
                &risup_bytes,
            )
            .unwrap();
            assert!(
                rep.ok,
                "risup fuzz {case} ({mode:?}) drifted: {:?}",
                rep.drifts
            );
        }
    }

    #[test]
    fn windows_reserved_slugs_numbered_v2_filenames_and_order_errors_are_handled() {
        assert_eq!(sanitize_slug("CON", "fallback"), "CON_file");
        assert_eq!(sanitize_slug("nul", "fallback"), "nul_file");

        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "HygieneBot").unwrap();

        fs::create_dir_all(dir.join("lorebook")).unwrap();
        fs::write(
            dir.join("lorebook").join("01_intro.md"),
            "---\ncomment: 01_intro\nkeys: intro\n---\nLine 1\n\n",
        )
        .unwrap();
        fs::write(dir.join("lorebook").join("agent-notes.txt"), "keep me").unwrap();

        let loaded = load_workspace(dir).unwrap();
        assert_eq!(loaded.lorebook[0].file_path, "lorebook/01_intro.md");
        assert_eq!(loaded.lorebook[0].content, "Line 1\n");

        save_workspace(dir, &loaded).unwrap();
        assert!(dir.join("lorebook").join("01_intro.md").exists());
        assert!(dir.join("lorebook").join("agent-notes.txt").exists());

        fs::write(dir.join("lorebook").join("_order.yaml"), "order: [unclosed").unwrap();
        let err = load_workspace(dir).unwrap_err().to_string();
        assert!(
            err.contains("lorebook/_order.yaml"),
            "expected file path in error, got: {err}"
        );
    }

    #[test]
    fn blank_yaml_null_keys_load_as_defaults_and_parse_errors_include_path() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "NullKeyBot").unwrap();

        fs::write(
            dir.join("uifumi.yaml"),
            "format_version: 2\nkind: charx\nname: NullKeyBot\ncreator:\nversion:\ntags:\n",
        )
        .unwrap();

        fs::create_dir_all(dir.join("lorebook")).unwrap();
        fs::write(
            dir.join("lorebook").join("BlankKeys.md"),
            "---\ncomment: Blank Lore\nkeys:\nsecondary_keys:\nmode:\nposition:\ninsert_order:\nprobability:\nalways_active:\n---\nLore body\n",
        )
        .unwrap();

        fs::create_dir_all(dir.join("scripts").join("regex")).unwrap();
        fs::write(
            dir.join("scripts").join("regex").join("BlankRule.yaml"),
            "comment:\ntype:\nflag:\nable_flag:\nin:\nout:\n",
        )
        .unwrap();

        let loaded = load_workspace(dir).unwrap();
        assert_eq!(loaded.manifest.creator, "");
        assert!(loaded.manifest.tags.is_empty());

        assert_eq!(loaded.lorebook.len(), 1);
        let lore = &loaded.lorebook[0];
        assert_eq!(lore.comment, "Blank Lore");
        assert_eq!(lore.keys, "");
        assert_eq!(lore.secondary_keys, "");
        assert_eq!(lore.mode, "normal");
        assert_eq!(lore.position, "before_char");
        assert_eq!(lore.insert_order, 100);
        assert_eq!(lore.probability, 100);
        assert!(!lore.always_active);
        assert_eq!(lore.content, "Lore body");

        assert_eq!(loaded.regex_scripts.len(), 1);
        let rx = &loaded.regex_scripts[0];
        assert_eq!(rx.regex_type, "editdisplay");
        assert_eq!(rx.in_pattern, "");
        assert_eq!(rx.out_pattern, "");

        fs::write(
            dir.join("lorebook").join("Broken.md"),
            "---\ncomment: [unclosed\n---\nBody\n",
        )
        .unwrap();
        let err = load_workspace(dir).unwrap_err().to_string();
        assert!(
            err.contains("lorebook/Broken.md"),
            "expected lorebook/Broken.md in error, got: {err}"
        );
    }

    #[test]
    fn charx_uimori_illustration_profiles_roundtrip_preserves_sibling_extensions_and_cleans_removal() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path().join("bot_with_sibling");
        let profiles = json!([
            {
                "id": "prof_aria",
                "name": "Aria",
                "aliases": ["아리아"],
                "baseAppearance": "1girl, silver hair, violet eyes",
                "defaultOutfitKey": "academy",
                "outfits": {
                    "academy": {
                        "label": "아카데미 교복",
                        "hair": "silver long hair, side braid",
                        "top": "navy blazer, white shirt, purple ribbon",
                        "bottom": "pleated plaid skirt",
                        "legwear": "black thighhighs",
                        "shoes": "brown loafers"
                    }
                }
            }
        ]);

        let charx_bytes = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "AriaBot",
                    "description": "Silver-haired mage",
                    "first_mes": "안녕하세요.",
                    "character_book": { "entries": [] },
                    "extensions": {
                        "risuai": { "defaultVariables": "affection=0\n" },
                        "uimori": {
                            "illustrationProfiles": profiles,
                            "translationGuide": "아리아는 정중한 존댓말을 유지한다."
                        }
                    }
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![],
            x_meta: std::collections::BTreeMap::new(),
            extra_entries: vec![],
        })
        .unwrap();

        unpack_bytes_to_dir("charx", "aria", &charx_bytes, &dir).unwrap();

        let profiles_path = dir.join("illustration-profiles.json");
        assert!(profiles_path.is_file(), "illustration-profiles.json must be created");
        let disk_raw = fs::read_to_string(&profiles_path).unwrap();
        assert!(disk_raw.ends_with('\n'), "pretty JSON must end with trailing newline");
        let disk_parsed: Value = serde_json::from_str(&disk_raw).unwrap();
        assert_eq!(disk_parsed, profiles);

        let raw = read_raw_sidecar(&dir);
        assert!(raw.present_keys.contains("card.uimori.illustrationProfiles"));
        let residual_uimori = raw
            .card
            .as_ref()
            .and_then(|c| c.pointer("/data/extensions/uimori"))
            .and_then(|v| v.as_object())
            .expect("uimori object must remain when sibling keys exist");
        assert!(
            !residual_uimori.contains_key("illustrationProfiles"),
            "promoted illustrationProfiles must be stripped from residual"
        );
        assert_eq!(
            residual_uimori.get("translationGuide"),
            Some(&json!("아리아는 정중한 존댓말을 유지한다."))
        );

        let (_, _, repacked_bytes) = pack_to_bytes(&dir).unwrap();
        let reparsed = crate::codec_charx::parse_charx_bytes(&repacked_bytes).unwrap();
        assert_eq!(
            reparsed.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&profiles)
        );
        assert_eq!(
            reparsed.card.pointer("/data/extensions/uimori/translationGuide"),
            Some(&json!("아리아는 정중한 존댓말을 유지한다."))
        );

        let doctor_rep =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "aria.charx", &charx_bytes)
                .unwrap();
        assert!(doctor_rep.ok, "doctor drifts: {:?}", doctor_rep.drifts);

        fs::remove_file(&profiles_path).unwrap();
        let (_, _, repacked_after_delete) = pack_to_bytes(&dir).unwrap();
        let reparsed_del = crate::codec_charx::parse_charx_bytes(&repacked_after_delete).unwrap();
        assert!(
            reparsed_del
                .card
                .pointer("/data/extensions/uimori/illustrationProfiles")
                .is_none()
        );
        assert_eq!(
            reparsed_del.card.pointer("/data/extensions/uimori/translationGuide"),
            Some(&json!("아리아는 정중한 존댓말을 유지한다."))
        );

        let solo_dir = stage.path().join("bot_solo_uimori");
        let solo_bytes = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "SoloBot",
                    "description": "",
                    "first_mes": "Hi",
                    "extensions": {
                        "uimori": {
                            "illustrationProfiles": profiles
                        }
                    }
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![],
            x_meta: std::collections::BTreeMap::new(),
            extra_entries: vec![],
        })
        .unwrap();
        unpack_bytes_to_dir("charx", "solo", &solo_bytes, &solo_dir).unwrap();
        let solo_raw = read_raw_sidecar(&solo_dir);
        assert!(
            solo_raw
                .card
                .as_ref()
                .and_then(|c| c.pointer("/data/extensions/uimori"))
                .is_none(),
            "empty uimori object must be removed from residual"
        );
        fs::remove_file(solo_dir.join("illustration-profiles.json")).unwrap();
        let (_, _, solo_repacked) = pack_to_bytes(&solo_dir).unwrap();
        let solo_parsed = crate::codec_charx::parse_charx_bytes(&solo_repacked).unwrap();
        assert!(
            solo_parsed.card.pointer("/data/extensions/uimori").is_none(),
            "empty uimori object must stay absent after deleting illustration-profiles.json"
        );
    }

    #[test]
    fn dropping_illustration_profiles_into_fresh_charx_workspace_embeds_on_pack_and_validates_array() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path().join("fresh_bot");
        let out_charx = stage.path().join("fresh_bot.charx");

        let init_doc = init_workspace(&dir, ArtifactKind::Charx, "FreshBot").unwrap();
        assert!(init_doc.illustration_profiles.is_none());
        assert!(!dir.join("illustration-profiles.json").exists());

        let exported_profiles = json!([
            {
                "id": "p_1",
                "name": "FreshBot",
                "baseAppearance": "1girl, short black hair",
                "outfits": {
                    "casual": {
                        "hair": "short bob",
                        "top": "hoodie",
                        "bottom": "denim shorts",
                        "legwear": "ankle socks",
                        "shoes": "sneakers"
                    }
                }
            }
        ]);
        fs::write(
            dir.join("illustration-profiles.json"),
            serde_json::to_string_pretty(&exported_profiles).unwrap() + "\n",
        )
        .unwrap();

        let (_, _, mem_bytes) = pack_to_bytes(&dir).unwrap();
        let mem_parsed = crate::codec_charx::parse_charx_bytes(&mem_bytes).unwrap();
        assert_eq!(
            mem_parsed.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&exported_profiles)
        );

        pack_from_dir(&dir, &out_charx).unwrap();
        let file_parsed =
            crate::codec_charx::parse_charx_bytes(&fs::read(&out_charx).unwrap()).unwrap();
        assert_eq!(
            file_parsed.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&exported_profiles)
        );

        let ws_rt = crate::doctor::verify_workspace_roundtrip(&dir).unwrap();
        assert!(ws_rt.ok, "workspace roundtrip drifts: {:?}", ws_rt.drifts);

        fs::write(dir.join("illustration-profiles.json"), r#"{"not":"an_array"}"#).unwrap();
        let non_arr_err = load_workspace(&dir).unwrap_err().to_string();
        assert!(
            non_arr_err.contains("illustration-profiles.json"),
            "expected file context in error, got: {non_arr_err}"
        );

        fs::write(dir.join("illustration-profiles.json"), "[broken json").unwrap();
        let syntax_err = load_workspace(&dir).unwrap_err().to_string();
        assert!(
            syntax_err.contains("illustration-profiles.json"),
            "expected file context in syntax error, got: {syntax_err}"
        );
    }

    #[test]
    fn external_illustration_profiles_created_after_baseline_is_preserved_across_incremental_save() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "IncrementalBot").unwrap();

        let loaded = load_workspace(dir).unwrap();
        assert!(loaded.illustration_profiles.is_none());
        let baseline = materialize_workspace_files(&loaded).unwrap();
        assert!(!baseline.contains_key("illustration-profiles.json"));

        let external_profiles = json!([
            {
                "id": "uibeni_exported",
                "name": "IncrementalBot",
                "baseAppearance": "1girl, twin drills"
            }
        ]);
        let profiles_path = dir.join("illustration-profiles.json");
        let external_raw = serde_json::to_string_pretty(&external_profiles).unwrap() + "\n";
        fs::write(&profiles_path, &external_raw).unwrap();

        let mut gui_doc = loaded.clone();
        assert!(gui_doc.illustration_profiles.is_none());
        gui_doc.first_message = "GUI updated greeting".into();

        let report = save_workspace_incremental(dir, Some(&baseline), &gui_doc).unwrap();
        assert_eq!(report.written, vec!["first-message.md".to_string()]);
        assert!(report.deleted.is_empty());
        assert!(report.conflicts.is_empty());
        assert!(
            profiles_path.is_file(),
            "externally created illustration-profiles.json must not be deleted"
        );
        assert_eq!(fs::read_to_string(&profiles_path).unwrap(), external_raw);

        let reloaded_partial = reload_workspace_paths(
            dir,
            &report.document,
            &["illustration-profiles.json".to_string()],
        )
        .unwrap();
        assert_eq!(
            reloaded_partial.illustration_profiles,
            Some(external_profiles.as_array().unwrap().clone())
        );

        let reloaded_full = load_workspace(dir).unwrap();
        assert_eq!(reloaded_full.first_message, "GUI updated greeting");
        assert_eq!(
            reloaded_full.illustration_profiles,
            Some(external_profiles.as_array().unwrap().clone())
        );
    }

    #[test]
    fn charx_and_risum_uimori_translation_guide_and_profiles_roundtrip_and_cleanup() {
        let stage = tempfile::tempdir().unwrap();
        let guide = json!({
            "instructions": "존댓말과 고유 호칭을 유지한다.",
            "terms": [
                { "source": "Vela", "target": "벨라", "note": "소속사명" }
            ]
        });
        let profiles = json!([
            {
                "id": "mod_char",
                "name": "Aria",
                "gender": "girl",
                "appearance": "silver hair, violet eyes",
                "referenceCrop": { "x": 0.1, "y": 0.1, "w": 0.5, "h": 0.5 }
            }
        ]);

        // 1. Charx (bot / persona) with both translationGuide and illustrationProfiles
        let charx_dir = stage.path().join("charx_ext");
        let charx_bytes = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "GuideChar",
                    "description": "Persona or bot body",
                    "first_mes": "",
                    "character_book": { "entries": [] },
                    "extensions": {
                        "risuai": {},
                        "uimori": {
                            "illustrationProfiles": profiles,
                            "translationGuide": guide
                        }
                    }
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![],
            x_meta: std::collections::BTreeMap::new(),
            extra_entries: vec![],
        })
        .unwrap();

        unpack_bytes_to_dir("charx", "guide_char", &charx_bytes, &charx_dir).unwrap();
        assert!(charx_dir.join("translation-guide.json").is_file());
        assert!(charx_dir.join("illustration-profiles.json").is_file());

        let charx_raw = read_raw_sidecar(&charx_dir);
        assert!(charx_raw.present_keys.contains("card.uimori.translationGuide"));
        assert!(charx_raw.present_keys.contains("card.uimori.illustrationProfiles"));
        assert!(
            charx_raw
                .card
                .as_ref()
                .and_then(|c| c.pointer("/data/extensions/uimori"))
                .is_none(),
            "empty uimori object must be pruned from residual"
        );

        let (_, _, charx_repacked) = pack_to_bytes(&charx_dir).unwrap();
        let charx_reparsed = crate::codec_charx::parse_charx_bytes(&charx_repacked).unwrap();
        assert_eq!(
            charx_reparsed.card.pointer("/data/extensions/uimori/translationGuide"),
            Some(&guide)
        );
        assert_eq!(
            charx_reparsed.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&profiles)
        );
        let charx_doc_rep =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "guide.charx", &charx_bytes)
                .unwrap();
        assert!(charx_doc_rep.ok, "charx doctor drifts: {:?}", charx_doc_rep.drifts);

        fs::remove_file(charx_dir.join("translation-guide.json")).unwrap();
        let (_, _, charx_after_del) = pack_to_bytes(&charx_dir).unwrap();
        let charx_reparsed_del = crate::codec_charx::parse_charx_bytes(&charx_after_del).unwrap();
        assert!(
            charx_reparsed_del
                .card
                .pointer("/data/extensions/uimori/translationGuide")
                .is_none()
        );
        assert_eq!(
            charx_reparsed_del.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&profiles)
        );

        // 2. Risum (module) with both translationGuide and illustrationProfiles
        let risum_dir = stage.path().join("risum_ext");
        let risum_bytes = crate::codec_risum::build_risum(
            &json!({
                "type": "risuModule",
                "module": {
                    "name": "GuideModule",
                    "description": "Module with uimori extensions",
                    "id": "mod_guide_1",
                    "lorebook": [],
                    "regex": [],
                    "trigger": [],
                    "assets": [],
                    "extensions": {
                        "uimori": {
                            "illustrationProfiles": profiles,
                            "translationGuide": guide
                        }
                    }
                }
            }),
            &[],
        )
        .unwrap();

        unpack_bytes_to_dir("risum", "guide_mod", &risum_bytes, &risum_dir).unwrap();
        assert!(risum_dir.join("translation-guide.json").is_file());
        assert!(risum_dir.join("illustration-profiles.json").is_file());

        let risum_raw = read_raw_sidecar(&risum_dir);
        assert!(risum_raw.present_keys.contains("risum.uimori.translationGuide"));
        assert!(risum_raw.present_keys.contains("risum.uimori.illustrationProfiles"));
        assert!(
            risum_raw
                .module_json
                .as_ref()
                .and_then(|m| m.pointer("/module/extensions"))
                .is_none(),
            "empty module.extensions must be pruned from residual"
        );

        let (_, _, risum_repacked) = pack_to_bytes(&risum_dir).unwrap();
        let risum_reparsed = crate::codec_risum::parse_risum(&risum_repacked)
            .unwrap()
            .module_json;
        assert_eq!(
            risum_reparsed.pointer("/module/extensions/uimori/translationGuide"),
            Some(&guide)
        );
        assert_eq!(
            risum_reparsed.pointer("/module/extensions/uimori/illustrationProfiles"),
            Some(&profiles)
        );
        let risum_doc_rep =
            crate::doctor::verify_archive_bytes_roundtrip("risum", "guide.risum", &risum_bytes)
                .unwrap();
        assert!(risum_doc_rep.ok, "risum doctor drifts: {:?}", risum_doc_rep.drifts);

        fs::remove_file(risum_dir.join("translation-guide.json")).unwrap();
        fs::remove_file(risum_dir.join("illustration-profiles.json")).unwrap();
        let (_, _, risum_after_del) = pack_to_bytes(&risum_dir).unwrap();
        let risum_reparsed_del = crate::codec_risum::parse_risum(&risum_after_del)
            .unwrap()
            .module_json;
        assert!(risum_reparsed_del.pointer("/module/extensions").is_none());

        // 3. Dropping translation-guide.json into fresh Risum embeds on pack & rejects non-object
        let fresh_mod = stage.path().join("fresh_mod");
        init_workspace(&fresh_mod, ArtifactKind::Risum, "FreshMod").unwrap();
        fs::write(
            fresh_mod.join("translation-guide.json"),
            serde_json::to_string_pretty(&guide).unwrap() + "\n",
        )
        .unwrap();
        let (_, _, packed_fresh) = pack_to_bytes(&fresh_mod).unwrap();
        let parsed_fresh = crate::codec_risum::parse_risum(&packed_fresh)
            .unwrap()
            .module_json;
        assert_eq!(
            parsed_fresh.pointer("/module/extensions/uimori/translationGuide"),
            Some(&guide)
        );
        fs::write(fresh_mod.join("translation-guide.json"), "[]\n").unwrap();
        let err = load_workspace(&fresh_mod).unwrap_err().to_string();
        assert!(err.contains("translation-guide.json"), "got: {err}");
    }

    #[test]
    fn charx_packs_toggles_and_low_level_access_into_card_risuai_extension_and_roundtrips() {
        let stage = tempfile::tempdir().unwrap();
        let fresh = stage.path().join("fresh_bot");
        init_workspace(&fresh, ArtifactKind::Charx, "KaleidoTest").unwrap();

        let mut doc = load_workspace(&fresh).unwrap();
        doc.manifest.low_level_access = Some(true);
        doc.manifest.hide_icon = Some(true);
        doc.manifest.module_namespace = Some("kaleido-ns".into());
        doc.toggles = "mk_hud=HUD=select=On,Off\n".into();
        save_workspace(&fresh, &doc).unwrap();

        let (_, _, packed) = pack_to_bytes(&fresh).unwrap();
        let parsed = crate::codec_charx::parse_charx_bytes(&packed).unwrap();
        let risu = parsed
            .card
            .pointer("/data/extensions/risuai")
            .and_then(Value::as_object)
            .expect("card.data.extensions.risuai must exist");
        assert_eq!(
            risu.get("toggles"),
            Some(&Value::String("mk_hud=HUD=select=On,Off\n".into()))
        );
        assert_eq!(risu.get("lowLevelAccess"), Some(&Value::Bool(true)));
        assert_eq!(risu.get("hideChatIcon"), Some(&Value::Bool(true)));
        assert_eq!(
            risu.get("moduleNamespace"),
            Some(&Value::String("kaleido-ns".into()))
        );
        let embedded_mod = parsed
            .module_json
            .as_ref()
            .and_then(|v| v.get("module"))
            .and_then(Value::as_object)
            .expect("embedded module");
        assert!(!embedded_mod.contains_key("customModuleToggle"));
        assert!(!embedded_mod.contains_key("lowLevelAccess"));

        let doc_rep =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "kaleido.charx", &packed)
                .unwrap();
        assert!(doc_rep.ok, "fresh charx doctor drifts: {:?}", doc_rep.drifts);

        // Unpack RisuAI-native charx, clear toggles, and ensure cleared toggle does not resurrect.
        let unpacked = stage.path().join("unpacked_bot");
        unpack_bytes_to_dir("charx", "kaleido", &packed, &unpacked).unwrap();
        let mut loaded = load_workspace(&unpacked).unwrap();
        assert_eq!(loaded.toggles, "mk_hud=HUD=select=On,Off\n");
        assert_eq!(loaded.manifest.low_level_access, Some(true));
        assert_eq!(loaded.manifest.hide_icon, Some(true));
        assert_eq!(loaded.manifest.module_namespace.as_deref(), Some("kaleido-ns"));

        loaded.toggles.clear();
        loaded.manifest.low_level_access = Some(false);
        save_workspace(&unpacked, &loaded).unwrap();
        let (_, _, repacked) = pack_to_bytes(&unpacked).unwrap();
        let reparsed = crate::codec_charx::parse_charx_bytes(&repacked).unwrap();
        assert_eq!(
            reparsed.card.pointer("/data/extensions/risuai/toggles"),
            Some(&Value::String(String::new()))
        );
        assert_eq!(
            reparsed
                .card
                .pointer("/data/extensions/risuai/lowLevelAccess"),
            Some(&Value::Bool(false))
        );

        // Legacy unpacked workspace where raw.json kept residual card.extensions.risuai.lowLevelAccess
        // and present_keys only listed charx.module.lowLevelAccess (no card.risuai.lowLevelAccess).
        let legacy_ws = stage.path().join("legacy_ws");
        init_workspace(&legacy_ws, ArtifactKind::Charx, "LegacyBot").unwrap();
        let legacy_raw = json!({
            "residual_version": RESIDUAL_FORMAT_VERSION,
            "kind": "charx",
            "card": {
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "extensions": {
                        "risuai": {
                            "lowLevelAccess": false,
                            "toggles": ""
                        }
                    }
                }
            },
            "module_json": {
                "type": "risuModule",
                "module": { "id": "legacy-1", "name": "LegacyBot Module", "description": "", "assets": [] }
            },
            "present_keys": [
                "charx.has_module",
                "charx.module.lowLevelAccess"
            ]
        });
        fs::create_dir_all(legacy_ws.join(".uifumi")).unwrap();
        fs::write(
            legacy_ws.join(".uifumi/raw.json"),
            serde_json::to_string_pretty(&legacy_raw).unwrap(),
        )
        .unwrap();
        let mut legacy_doc = load_workspace(&legacy_ws).unwrap();
        legacy_doc.manifest.low_level_access = Some(true);
        legacy_doc.toggles = "mode=Mode=select=A,B\n".into();
        save_workspace(&legacy_ws, &legacy_doc).unwrap();
        let (_, _, legacy_packed) = pack_to_bytes(&legacy_ws).unwrap();
        let legacy_parsed = crate::codec_charx::parse_charx_bytes(&legacy_packed).unwrap();
        assert_eq!(
            legacy_parsed
                .card
                .pointer("/data/extensions/risuai/lowLevelAccess"),
            Some(&Value::Bool(true))
        );
        let legacy_mod = legacy_parsed
            .module_json
            .as_ref()
            .and_then(|v| v.get("module"))
            .and_then(Value::as_object)
            .expect("legacy embedded module");
        assert!(
            !legacy_mod.contains_key("lowLevelAccess"),
            "embedded module.risum must never emit lowLevelAccess on .charx"
        );
        assert_eq!(
            legacy_parsed.card.pointer("/data/extensions/risuai/toggles"),
            Some(&Value::String("mode=Mode=select=A,B\n".into()))
        );

        // Legacy workspace with module-only lowLevelAccess (no residual card.extensions.risuai.lowLevelAccess
        // and stale module_json.module.lowLevelAccess) must still promote to card and strip from module.risum.
        let mod_only_ws = stage.path().join("mod_only_ws");
        init_workspace(&mod_only_ws, ArtifactKind::Charx, "ModOnlyBot").unwrap();
        let mod_only_raw = json!({
            "residual_version": RESIDUAL_FORMAT_VERSION,
            "kind": "charx",
            "card": {
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {}
            },
            "module_json": {
                "type": "risuModule",
                "module": {
                    "id": "legacy-2",
                    "name": "ModOnlyBot Module",
                    "description": "",
                    "lowLevelAccess": true,
                    "assets": []
                }
            },
            "present_keys": [
                "charx.has_module",
                "charx.module.lowLevelAccess"
            ]
        });
        fs::create_dir_all(mod_only_ws.join(".uifumi")).unwrap();
        fs::write(
            mod_only_ws.join(".uifumi/raw.json"),
            serde_json::to_string_pretty(&mod_only_raw).unwrap(),
        )
        .unwrap();
        let mut mod_only_doc = load_workspace(&mod_only_ws).unwrap();
        mod_only_doc.manifest.low_level_access = Some(true);
        save_workspace(&mod_only_ws, &mod_only_doc).unwrap();
        let (_, _, mod_only_packed) = pack_to_bytes(&mod_only_ws).unwrap();
        let mod_only_parsed = crate::codec_charx::parse_charx_bytes(&mod_only_packed).unwrap();
        assert_eq!(
            mod_only_parsed
                .card
                .pointer("/data/extensions/risuai/lowLevelAccess"),
            Some(&Value::Bool(true))
        );
        let mod_only_embedded = mod_only_parsed
            .module_json
            .as_ref()
            .and_then(|v| v.get("module"))
            .and_then(Value::as_object)
            .expect("module-only embedded module");
        assert!(!mod_only_embedded.contains_key("lowLevelAccess"));

        // Unpacking a legacy .charx whose embedded module.risum has lowLevelAccess: true must not record
        // charx.module.lowLevelAccess, and repacking must strip module.lowLevelAccess cleanly.
        let dirty_charx = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "DirtyCharx",
                    "description": "",
                    "first_mes": "",
                    "extensions": { "risuai": { "lowLevelAccess": true } }
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "id": "dirty-1",
                    "name": "DirtyCharx Module",
                    "description": "",
                    "lowLevelAccess": true,
                    "lorebook": [],
                    "regex": [],
                    "trigger": [],
                    "assets": []
                }
            })),
            risum_assets: vec![],
            assets: vec![],
            x_meta: Default::default(),
            extra_entries: vec![],
        })
        .unwrap();
        let dirty_unpacked = stage.path().join("dirty_unpacked");
        unpack_bytes_to_dir("charx", "dirty", &dirty_charx, &dirty_unpacked).unwrap();
        let dirty_raw = read_raw_sidecar(&dirty_unpacked);
        assert!(!dirty_raw.present_keys.contains("charx.module.lowLevelAccess"));
        let (_, _, cleaned_packed) = pack_to_bytes(&dirty_unpacked).unwrap();
        let cleaned_parsed = crate::codec_charx::parse_charx_bytes(&cleaned_packed).unwrap();
        assert_eq!(
            cleaned_parsed
                .card
                .pointer("/data/extensions/risuai/lowLevelAccess"),
            Some(&Value::Bool(true))
        );
        assert!(cleaned_parsed
            .module_json
            .as_ref()
            .and_then(|v| v.pointer("/module/lowLevelAccess"))
            .is_none());
        let dirty_doc_rep =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "dirty.charx", &dirty_charx)
                .unwrap();
        assert!(
            dirty_doc_rep.ok,
            "legacy dirty charx doctor drifts: {:?}",
            dirty_doc_rep.drifts
        );

        // Standalone .risum must continue writing module.lowLevelAccess.
        let risum_ws = stage.path().join("risum_ws");
        init_workspace(&risum_ws, ArtifactKind::Risum, "StandaloneMod").unwrap();
        let mut risum_doc = load_workspace(&risum_ws).unwrap();
        risum_doc.manifest.low_level_access = Some(true);
        save_workspace(&risum_ws, &risum_doc).unwrap();
        let (_, _, risum_packed) = pack_to_bytes(&risum_ws).unwrap();
        let risum_parsed = crate::codec_risum::parse_risum(&risum_packed).unwrap();
        assert_eq!(
            risum_parsed.module_json.pointer("/module/lowLevelAccess"),
            Some(&Value::Bool(true))
        );
    }
}
