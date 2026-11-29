mod fs_store;
mod model;
mod project;
mod slug;
mod triggers;

pub use fs_store::{
    load_workspace, materialize_workspace_files, materialize_workspace_with_doc, read_raw_sidecar,
    save_workspace, save_workspace_incremental, scan_assets, write_raw_sidecar,
};
pub use model::{
    ArtifactKind, AssetEntry, GreetingItem, IncrementalSaveReport, LorebookItem, LuaTriggerItem,
    PackReport, PromptBlockItem, RawSidecar, RegexItem, RisumAssetRecord, WorkspaceDocument,
    WorkspaceManifest, WorkspaceSummary, RESIDUAL_FORMAT_VERSION, WORKSPACE_FORMAT_VERSION,
};
pub use project::{
    build_charx_doc_values, build_risum_doc_value, build_risup_doc_value, init_workspace,
    pack_from_dir, pack_to_bytes, summarize, unpack_bytes_to_dir, unpack_to_dir,
};
pub use slug::sanitize_slug;
pub(crate) use slug::write_atomic;
pub use triggers::rebuild_triggers;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec_risum::build_risum;
    use serde_json::{json, Value};
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn incremental_save_preserves_external_agent_edits() {
        let dir = std::env::temp_dir().join(format!("uifumi_inc_test_{}", Uuid::new_v4()));
        init_workspace(&dir, ArtifactKind::Charx, "TestBot").unwrap();

        let mut doc = load_workspace(&dir).unwrap();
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
        save_workspace(&dir, &doc).unwrap();

        let loaded = load_workspace(&dir).unwrap();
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
        let report = save_workspace_incremental(&dir, Some(&baseline), &gui_doc).unwrap();
        assert_eq!(report.written, vec!["first-message.md".to_string()]);
        assert!(report.deleted.is_empty());

        let reloaded = load_workspace(&dir).unwrap();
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

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reordering_items_keeps_stable_filenames_and_only_updates_order_file() {
        let dir = std::env::temp_dir().join(format!("uifumi_stable_test_{}", Uuid::new_v4()));
        init_workspace(&dir, ArtifactKind::Charx, "StableBot").unwrap();

        let mut doc = load_workspace(&dir).unwrap();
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
        let first_save = save_workspace_incremental(&dir, None, &doc).unwrap();
        let mut reordered = first_save.document.clone();
        assert_eq!(reordered.lorebook[0].file_path, "lorebook/Alpha.md");
        assert_eq!(reordered.lorebook[1].file_path, "lorebook/Beta.md");

        reordered.lorebook.swap(0, 1);
        let second_save =
            save_workspace_incremental(&dir, Some(&first_save.snapshot), &reordered).unwrap();
        assert_eq!(second_save.written, vec!["lorebook/_order.yaml".to_string()]);
        assert!(second_save.deleted.is_empty());
        assert_eq!(second_save.document.lorebook[0].file_path, "lorebook/Beta.md");
        assert_eq!(second_save.document.lorebook[1].file_path, "lorebook/Alpha.md");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn case_insensitive_slug_collisions_preserve_all_prompts_on_windows() {
        let dir = std::env::temp_dir().join(format!("uifumi_ci_slug_{}", Uuid::new_v4()));
        init_workspace(&dir, ArtifactKind::Risup, "CaseBot").unwrap();

        let mut doc = load_workspace(&dir).unwrap();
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
        save_workspace(&dir, &doc).unwrap();

        let loaded = load_workspace(&dir).unwrap();
        assert_eq!(loaded.prompts.len(), 2);
        assert_ne!(
            loaded.prompts[0].file_path.to_lowercase(),
            loaded.prompts[1].file_path.to_lowercase()
        );
        assert_eq!(loaded.prompts[0].text, "FIRST BLOCK");
        assert_eq!(loaded.prompts[1].text, "SECOND BLOCK");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn residual_sidecar_strips_promoted_fields_and_cleared_fields_do_not_resurrect() {
        let dir = std::env::temp_dir().join(format!("uifumi_residual_{}", Uuid::new_v4()));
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
        unpack_bytes_to_dir("risum", "zg", &risum_bytes, &dir).unwrap();

        // Verify raw.json stripped promoted keys and preserved unknownVendorFlag
        let raw = read_raw_sidecar(&dir);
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

        // Clear toggles & background_html and verify they do NOT resurrect on pack
        let mut doc = load_workspace(&dir).unwrap();
        assert!(doc.lorebook[0].always_active);
        assert_eq!(doc.lorebook[0].id, "uuid-folder-1");
        doc.toggles.clear();
        doc.background_html.clear();
        save_workspace(&dir, &doc).unwrap();

        let (_, _, repacked) = pack_to_bytes(&dir).unwrap();
        let reparsed = crate::codec_risum::parse_risum(&repacked).unwrap();
        let m = &reparsed.module_json["module"];
        assert_eq!(m["customModuleToggle"], Value::String(String::new()));
        assert_eq!(m["backgroundEmbedding"], Value::String(String::new()));
        assert_eq!(m["unknownVendorFlag"]["keep"], 777);
        assert_eq!(m["lorebook"][0]["alwaysActive"], Value::Bool(true));
        assert_eq!(m["lorebook"][0]["id"], "uuid-folder-1");

        let _ = fs::remove_dir_all(&dir);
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
            "일반 한글 텍스트",
            "---",
            "line with trailing space \nsecond line",
            "emoji 🌏🔥 and : colons # hash",
            "",
        ];

        for case in 0..16 {
            let dir = std::env::temp_dir().join(format!("uifumi_fuzz_{case}_{}", Uuid::new_v4()));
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
                compression_mode: crate::codec_risup::RisupCompressionMode::Gzip,
            })
            .unwrap();
            let rep = crate::doctor::verify_archive_bytes_roundtrip(
                "risup",
                &format!("fuzz_{case}.risup"),
                &risup_bytes,
            )
            .unwrap();
            assert!(rep.ok, "fuzz case {case} drifted: {:?}", rep.drifts);
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
