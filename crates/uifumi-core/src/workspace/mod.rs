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

pub(crate) use load::load_workspace_with_raw;
pub use load::{load_workspace, reload_workspace_paths, scan_assets};
pub(crate) use materialize::{
    check_save_conflicts, check_workspace_baselines_clean, collect_normalized_managed_disk_files,
    collect_normalized_managed_disk_files_under, load_raw_sidecar, read_normalized_disk_file,
    read_raw_bytes, save_delta_files_with_cas, try_read_normalized_disk_file, workspace_changes,
    FileDelta, SavePolicy,
};
pub use materialize::{
    materialize_workspace_files, materialize_workspace_with_doc, read_raw_sidecar, save_workspace,
    save_workspace_incremental, save_workspace_incremental_with_options, write_raw_sidecar,
};
pub use model::{
    ArtifactKind, AssetEntry, CharacterOnboarding, GreetingItem, IncrementalSaveReport,
    LorebookItem, LuaTriggerItem, OnboardingOption, OnboardingQuestion, PackReport,
    PromptBlockItem, RawSidecar, RegexItem, RisumAssetRecord, RootTextField, SaveConflict,
    WorkspaceDocument, WorkspaceManifest, WorkspacePatch, WorkspaceSummary,
    RESIDUAL_FORMAT_VERSION, WORKSPACE_FORMAT_VERSION,
};
pub use pack::{
    build_charx_doc_values, build_risum_doc_value, build_risup_doc_value, pack_from_dir,
    pack_to_bytes, summarize,
};
pub(crate) use pack::{
    build_risum_plan, output_filename, pack_risup, pack_to_spool, pack_to_writer, preview_pack,
    risum_asset_entries,
};
pub use slug::sanitize_slug;
pub(crate) use slug::write_atomic;
pub use triggers::rebuild_triggers;
pub use unpack::{init_workspace, unpack_bytes_to_dir, unpack_to_dir};
pub(crate) use unpack::{
    unpack_charx_archive, unpack_charx_streaming, unpack_risum_streaming, unpack_risup_archive,
    unpack_spool_to_dir,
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
    fn uimori_extensions_passthrough_via_raw_sidecar_and_legacy_disk_overlay_still_packs() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path().join("bot_passthrough");
        let profiles = json!([{ "id": "prof_aria", "name": "Aria" }]);
        let guide = json!({ "instructions": "존댓말 유지" });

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

        unpack_bytes_to_dir("charx", "aria", &charx_bytes, &dir).unwrap();
        assert!(!dir.join("illustration-profiles.json").exists());
        assert!(!dir.join("translation-guide.json").exists());

        let (_, _, repacked_bytes) = pack_to_bytes(&dir).unwrap();
        let reparsed = crate::codec_charx::parse_charx_bytes(&repacked_bytes).unwrap();
        assert_eq!(
            reparsed.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&profiles)
        );
        assert_eq!(
            reparsed.card.pointer("/data/extensions/uimori/translationGuide"),
            Some(&guide)
        );

        let doctor_rep =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "aria.charx", &charx_bytes)
                .unwrap();
        assert!(doctor_rep.ok, "doctor drifts: {:?}", doctor_rep.drifts);

        // Legacy unpacked workspace with top-level illustration-profiles.json / translation-guide.json
        // must still overlay cleanly into .charx / .risum on pack.
        let legacy_dir = stage.path().join("legacy_overlay");
        init_workspace(&legacy_dir, ArtifactKind::Charx, "LegacyOverlay").unwrap();
        fs::write(
            legacy_dir.join("illustration-profiles.json"),
            serde_json::to_string_pretty(&profiles).unwrap() + "\n",
        )
        .unwrap();
        fs::write(
            legacy_dir.join("translation-guide.json"),
            serde_json::to_string_pretty(&guide).unwrap() + "\n",
        )
        .unwrap();
        let (_, _, legacy_packed) = pack_to_bytes(&legacy_dir).unwrap();
        let legacy_parsed = crate::codec_charx::parse_charx_bytes(&legacy_packed).unwrap();
        assert_eq!(
            legacy_parsed.card.pointer("/data/extensions/uimori/illustrationProfiles"),
            Some(&profiles)
        );
        assert_eq!(
            legacy_parsed.card.pointer("/data/extensions/uimori/translationGuide"),
            Some(&guide)
        );
    }

    #[test]
    fn charx_optional_scenario_personality_and_unsplit_lua_banners_roundtrip() {
        let stage = tempfile::tempdir().unwrap();
        let empty_ws = stage.path().join("empty_charx");
        init_workspace(&empty_ws, ArtifactKind::Charx, "PlainBot").unwrap();
        assert!(!empty_ws.join("scenario.md").exists());
        assert!(!empty_ws.join("personality.md").exists());

        let banner_lua = "-- ===== Init =====\nlocal x = 1\n\n-- ===== Run =====\nsetChatVar(id, 'x', tostring(x))\n";
        let charx_bytes = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "StoryBot",
                    "description": "Main desc",
                    "personality": "Sharp and witty",
                    "scenario": "Rainy neon station",
                    "first_mes": "Welcome."
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "StoryBot Module",
                    "description": "Module for StoryBot",
                    "id": crate::codec_charx::deterministic_module_id("StoryBot"),
                    "lorebook": [],
                    "regex": [],
                    "assets": [],
                    "trigger": [{
                        "comment": "MainHook",
                        "type": "start",
                        "conditions": [],
                        "effect": [{ "type": "triggerlua", "code": banner_lua }]
                    }]
                }
            })),
            risum_assets: vec![],
            assets: vec![],
            x_meta: std::collections::BTreeMap::new(),
            extra_entries: vec![],
        })
        .unwrap();

        let ws = stage.path().join("story_ws");
        unpack_bytes_to_dir("charx", "story", &charx_bytes, &ws).unwrap();
        assert_eq!(fs::read_to_string(ws.join("personality.md")).unwrap(), "Sharp and witty");
        assert_eq!(fs::read_to_string(ws.join("scenario.md")).unwrap(), "Rainy neon station");

        let mut loaded = load_workspace(&ws).unwrap();
        assert_eq!(loaded.lua_triggers.len(), 1, "Lua banner comments must not split trigger into multiple files");
        assert_eq!(loaded.lua_triggers[0].content, banner_lua);

        let doc_rep =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "story.charx", &charx_bytes)
                .unwrap();
        assert!(doc_rep.ok, "drifts: {:?}", doc_rep.drifts);

        loaded.scenario.clear();
        save_workspace(&ws, &loaded).unwrap();
        assert!(!ws.join("scenario.md").exists(), "cleared scenario.md must be removed");
        let (_, _, repacked) = pack_to_bytes(&ws).unwrap();
        let reparsed = crate::codec_charx::parse_charx_bytes(&repacked).unwrap();
        assert_eq!(reparsed.card.pointer("/data/scenario"), Some(&json!("")));
        assert_eq!(reparsed.card.pointer("/data/personality"), Some(&json!("Sharp and witty")));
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

    #[test]
    fn charx_onboarding_roundtrip_preserves_fields_extras_and_omits_files_when_absent() {
        let stage = tempfile::tempdir().unwrap();

        // 1. Card without onboarding must not create onboarding/ directory or files.
        let plain_charx =
            crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
                card: json!({
                    "spec": "chara_card_v3",
                    "spec_version": "3.0",
                    "data": {
                        "name": "NoOnboarding",
                        "description": "Plain card",
                        "first_mes": "Hello!",
                        "extensions": { "risuai": {} }
                    }
                }),
                module_json: None,
                risum_assets: vec![],
                assets: vec![],
                x_meta: Default::default(),
                extra_entries: vec![],
            })
            .unwrap();
        let plain_ws = stage.path().join("plain_ws");
        unpack_bytes_to_dir("charx", "plain", &plain_charx, &plain_ws).unwrap();
        assert!(!plain_ws.join("onboarding").exists());
        let plain_doc = load_workspace(&plain_ws).unwrap();
        assert!(plain_doc.onboarding.is_none());
        let plain_dr =
            crate::doctor::verify_archive_bytes_roundtrip("charx", "plain.charx", &plain_charx)
                .unwrap();
        assert!(plain_dr.ok, "plain card drifts: {:?}", plain_dr.drifts);

        // 2. Full onboarding with questions, HTML, floating button, and unknown extension fields.
        let ob_charx = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "OnboardingHero",
                    "description": "Hero card",
                    "first_mes": "Welcome, {{getvar::hero_class}}!",
                    "extensions": {
                        "risuai": {
                            "onboarding": {
                                "enabled": true,
                                "mode": "form",
                                "title": "모험 시작 설정",
                                "description": "초기 설정을 선택하세요.",
                                "questions": [
                                    {
                                        "id": "q_class",
                                        "title": "직업",
                                        "description": "시작 직업",
                                        "type": "single",
                                        "varName": "hero_class",
                                        "required": true,
                                        "options": [
                                            { "label": "검사", "value": "knight", "icon": "sword" },
                                            { "label": "마법사", "value": "mage" }
                                        ],
                                        "xQuestionFlag": 42
                                    },
                                    {
                                        "id": "q_alias",
                                        "title": "별명",
                                        "type": "text",
                                        "varName": "hero_alias",
                                        "placeholder": "별명을 입력하세요"
                                    }
                                ],
                                "html": "<button risu-change-var-name=\"hero_class\" risu-change-var-value=\"knight\" risu-onboarding-action=\"done\">Start</button>",
                                "fullCustomHTML": true,
                                "floatingButton": true,
                                "floatingButtonHTML": "<button class=\"fab\">설정</button>",
                                "vendorTheme": { "accent": "#f59e0b" }
                            }
                        }
                    }
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![],
            x_meta: Default::default(),
            extra_entries: vec![],
        })
        .unwrap();

        let ob_ws = stage.path().join("ob_ws");
        unpack_bytes_to_dir("charx", "ob", &ob_charx, &ob_ws).unwrap();
        assert!(ob_ws.join("onboarding/config.yaml").is_file());
        assert!(ob_ws.join("onboarding/index.html").is_file());
        assert!(ob_ws.join("onboarding/floating-button.html").is_file());

        let raw = read_raw_sidecar(&ob_ws);
        assert!(raw.present_keys.contains("card.risuai.onboarding"));
        assert!(raw
            .card
            .as_ref()
            .and_then(|v| v.pointer("/data/extensions/risuai/onboarding"))
            .is_none());

        let doc = load_workspace(&ob_ws).unwrap();
        let ob = doc.onboarding.as_ref().expect("loaded onboarding");
        assert!(ob.enabled);
        assert_eq!(ob.mode, "form");
        assert_eq!(ob.title, "모험 시작 설정");
        assert!(ob.full_custom_html);
        assert!(ob.floating_button);
        assert_eq!(ob.questions.len(), 2);
        assert_eq!(ob.questions[0].var_name, "hero_class");
        assert_eq!(ob.questions[0].extra.get("xQuestionFlag"), Some(&json!(42)));
        assert_eq!(
            ob.questions[0].options[0].extra.get("icon"),
            Some(&json!("sword"))
        );
        assert_eq!(
            ob.extra.get("vendorTheme"),
            Some(&json!({ "accent": "#f59e0b" }))
        );

        let inspected = crate::ops::execute_diagnose_op(crate::ops::DiagnoseOpRequest {
            action: "inspect".into(),
            workspace_dir: Some(ob_ws.to_string_lossy().to_string()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(inspected["counts"]["onboarding_questions"], 2);
        assert_eq!(inspected["onboarding"]["enabled"], true);

        let dr = crate::doctor::verify_archive_bytes_roundtrip("charx", "ob.charx", &ob_charx)
            .unwrap();
        assert!(dr.ok, "onboarding roundtrip drifts: {:?}", dr.drifts);

        // 3. Clearing html removes onboarding/index.html and does not resurrect on repack.
        let mut edited = doc.clone();
        edited.onboarding.as_mut().unwrap().html.clear();
        save_workspace(&ob_ws, &edited).unwrap();
        assert!(!ob_ws.join("onboarding/index.html").exists());
        assert!(ob_ws.join("onboarding/floating-button.html").is_file());
        let (_, _, repacked_bytes) = pack_to_bytes(&ob_ws).unwrap();
        let repacked = crate::codec_charx::parse_charx_bytes(&repacked_bytes).unwrap();
        assert_eq!(
            repacked
                .card
                .pointer("/data/extensions/risuai/onboarding/html"),
            Some(&Value::String(String::new()))
        );
        assert_eq!(
            repacked
                .card
                .pointer("/data/extensions/risuai/onboarding/vendorTheme/accent"),
            Some(&json!("#f59e0b"))
        );

        // 4. Removing onboarding cleans up onboarding/ directory and strips card field on repack.
        edited.onboarding = None;
        save_workspace(&ob_ws, &edited).unwrap();
        assert!(!ob_ws.join("onboarding").exists());
        let (_, _, stripped_bytes) = pack_to_bytes(&ob_ws).unwrap();
        let stripped = crate::codec_charx::parse_charx_bytes(&stripped_bytes).unwrap();
        assert!(stripped
            .card
            .pointer("/data/extensions/risuai/onboarding")
            .is_none());

        // 5. Legacy workspace where onboarding remained in raw.json without present_keys marker.
        let legacy_ws = stage.path().join("legacy_ob_ws");
        init_workspace(&legacy_ws, ArtifactKind::Charx, "LegacyOb").unwrap();
        let raw_path = legacy_ws.join(".uifumi").join("raw.json");
        let mut legacy_raw: Value =
            serde_json::from_str(&fs::read_to_string(&raw_path).unwrap()).unwrap();
        legacy_raw["card"]["data"]["extensions"]["risuai"]["onboarding"] = json!({
            "enabled": true,
            "mode": "html",
            "html": "<div>Legacy</div>"
        });
        fs::write(&raw_path, serde_json::to_string_pretty(&legacy_raw).unwrap()).unwrap();
        let legacy_doc = load_workspace(&legacy_ws).unwrap();
        let legacy_ob = legacy_doc
            .onboarding
            .expect("legacy onboarding loaded from raw.json");
        assert_eq!(legacy_ob.mode, "html");
        assert_eq!(legacy_ob.html, "<div>Legacy</div>");
    }

    #[test]
    fn charx_default_embedded_module_name_follows_manifest_rename_while_custom_name_persists() {
        let stage = tempfile::tempdir().unwrap();

        // 1. Default "<name> Module" / "Module for <name>" is derived on pack and tracks renames.
        let default_charx =
            crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "Legacy Codename",
                    "description": "Body",
                    "first_mes": "Hello",
                    "extensions": { "risuai": {} }
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "Legacy Codename Module",
                    "description": "Module for Legacy Codename",
                    "id": "mod-default-1",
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

        let dr = crate::doctor::verify_archive_bytes_roundtrip(
            "charx",
            "default.charx",
            &default_charx,
        )
        .unwrap();
        assert!(dr.ok, "default module roundtrip drifts: {:?}", dr.drifts);

        let ws_default = stage.path().join("default_ws");
        unpack_bytes_to_dir("charx", "default", &default_charx, &ws_default).unwrap();
        let raw = read_raw_sidecar(&ws_default);
        assert!(raw.present_keys.contains("charx.module.default_name"));
        assert!(raw
            .present_keys
            .contains("charx.module.default_description"));
        assert!(raw
            .module_json
            .as_ref()
            .and_then(|v| v.pointer("/module/name"))
            .is_none());

        let mut doc = load_workspace(&ws_default).unwrap();
        doc.manifest.name = "Official Title".into();
        save_workspace(&ws_default, &doc).unwrap();

        let (_, _, renamed_bytes) = pack_to_bytes(&ws_default).unwrap();
        let repacked = crate::codec_charx::parse_charx_bytes(&renamed_bytes).unwrap();
        assert_eq!(
            repacked
                .module_json
                .as_ref()
                .and_then(|v| v.pointer("/module/name")),
            Some(&json!("Official Title Module"))
        );
        assert_eq!(
            repacked
                .module_json
                .as_ref()
                .and_then(|v| v.pointer("/module/description")),
            Some(&json!("Module for Official Title"))
        );
        let diag = crate::diagnose::diagnose_workspace(&ws_default).unwrap();
        assert!(
            !diag
                .findings
                .iter()
                .any(|f| f.code == "charx.stale_module_name"),
            "unexpected stale warning: {:?}",
            diag.findings
        );

        // 2. Custom non-default module name is preserved losslessly across renames without warning.
        let custom_charx =
            crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "Bot Alpha",
                    "description": "Body",
                    "first_mes": "Hello",
                    "extensions": { "risuai": {} }
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "Shared Combat Engine",
                    "description": "Custom engine description",
                    "id": "mod-custom-1",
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

        let ws_custom = stage.path().join("custom_ws");
        unpack_bytes_to_dir("charx", "custom", &custom_charx, &ws_custom).unwrap();
        let mut custom_doc = load_workspace(&ws_custom).unwrap();
        custom_doc.manifest.name = "Bot Beta".into();
        save_workspace(&ws_custom, &custom_doc).unwrap();
        let (_, _, custom_repacked) = pack_to_bytes(&ws_custom).unwrap();
        let custom_parsed = crate::codec_charx::parse_charx_bytes(&custom_repacked).unwrap();
        assert_eq!(
            custom_parsed
                .module_json
                .as_ref()
                .and_then(|v| v.pointer("/module/name")),
            Some(&json!("Shared Combat Engine"))
        );
        let custom_diag = crate::diagnose::diagnose_workspace(&ws_custom).unwrap();
        assert!(
            !custom_diag
                .findings
                .iter()
                .any(|f| f.code == "charx.stale_module_name"),
            "custom module name must not trigger stale warning: {:?}",
            custom_diag.findings
        );

        // 3. Legacy raw.json carrying stale "<Old> Module" emits charx.stale_module_name warning.
        let ws_stale = stage.path().join("stale_ws");
        init_workspace(&ws_stale, ArtifactKind::Charx, "New Official Name").unwrap();
        let raw_path = ws_stale.join(".uifumi").join("raw.json");
        let mut stale_raw: Value =
            serde_json::from_str(&fs::read_to_string(&raw_path).unwrap()).unwrap();
        stale_raw["module_json"] = json!({
            "type": "risuModule",
            "module": {
                "name": "Old Codename Module",
                "description": "Module for Old Codename"
            }
        });
        fs::write(&raw_path, serde_json::to_string_pretty(&stale_raw).unwrap()).unwrap();
        let stale_diag = crate::diagnose::diagnose_workspace(&ws_stale).unwrap();
        assert!(stale_diag.ok, "warning must not fail diagnose ok");
        assert!(
            stale_diag
                .findings
                .iter()
                .any(|f| f.code == "charx.stale_module_name"),
            "expected charx.stale_module_name warning, got: {:?}",
            stale_diag.findings
        );
    }
}
