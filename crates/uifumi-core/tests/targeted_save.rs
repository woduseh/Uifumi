use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};
use uifumi_core::{
    refactor::rename_workspace_variable,
    session::StudioSession,
    store::WorkspaceStore,
    workspace::{
        init_workspace, load_workspace, save_workspace, save_workspace_incremental, ArtifactKind,
        GreetingItem, LorebookItem, WorkspacePatch,
    },
};

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut dirs = vec![root.to_path_buf()];
    let mut files = BTreeMap::new();
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/");
                files.insert(rel, fs::read(p).unwrap());
            }
        }
    }
    files
}

#[test]
fn rename_changes_only_the_reported_file_in_a_hand_authored_workspace() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    put(
        dir,
        "uifumi.yaml",
        "# keep\r\nkind: charx\r\nformat_version: 2\r\nname: Test\r\nprivate: true\r\n",
    );
    put(dir, "description.md", "{{getvar::hp}}");
    put(
        dir,
        "lorebook/depths/notes/17-a.md",
        "---\ncomment: unrelated\n---\nunchanged",
    );
    put(
        dir,
        "scripts/regex/custom.yml",
        "# keep\ncomment: other name\nin: x\nout: y\n",
    );
    put(dir, "greetings/draft/extra.md", "unpublished draft");
    put(dir, "global-note.md", "");
    put(dir, "translation-guide.json", "{\"version\":1}\n");

    let mut expected = snapshot(dir);
    expected.insert("description.md".to_string(), b"{{getvar::life}}".to_vec());
    let report = rename_workspace_variable(dir, "hp", "life").unwrap();
    assert_eq!(report.updated_files, ["description.md"]);
    assert_eq!(snapshot(dir), expected);
}

#[test]
fn reuse_of_a_raw_snapshot_does_not_normalize_other_files() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    let yaml = "# personal note\nkind: charx\nname: Test\nformat_version: 2\n";
    put(dir, "uifumi.yaml", yaml);
    put(dir, "description.md", "original");
    put(dir, "first-message.md", "first");
    put(dir, "global-note.md", "");
    let doc = load_workspace(dir).unwrap();
    let initial = save_workspace_incremental(dir, None, &doc).unwrap();
    let mut next = initial.document;
    next.description = "updated".into();
    put(dir, "first-message.md", "edited elsewhere");
    let saved = save_workspace_incremental(dir, Some(&initial.snapshot), &next).unwrap();
    assert_eq!(saved.written, ["description.md"]);
    assert!(saved.deleted.is_empty());
    assert_eq!(fs::read_to_string(dir.join("uifumi.yaml")).unwrap(), yaml);
    assert_eq!(
        fs::read_to_string(dir.join("first-message.md")).unwrap(),
        "edited elsewhere"
    );
}

#[test]
fn studio_edits_keep_the_paths_of_renamed_and_nested_entries() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    let ws = dir.to_str().unwrap();
    init_workspace(dir, ArtifactKind::Charx, "test").unwrap();
    let lore = "lorebook/depths/notes/17-a.md";
    let regex = "scripts/regex/custom.yml";
    put(
        dir,
        lore,
        "---\ncomment: original\nkeys: example\n---\ntext",
    );
    put(dir, regex, "comment: original\nin: x\nout: y\n");
    put(dir, "greetings/draft/extra.md", "do not delete");
    let store = WorkspaceStore::new();
    let mut doc = store.load_into_store(ws).unwrap();
    let before = snapshot(dir);
    doc.lorebook[0].comment = "new title".into();
    doc.regex_scripts[0].comment = "new title".into();
    let saved = store.save_document(ws, Some(doc), vec![]).unwrap();
    assert_eq!(saved.written, [lore, regex]);
    assert!(saved.deleted.is_empty());
    assert_eq!(
        snapshot(dir).keys().collect::<Vec<_>>(),
        before.keys().collect::<Vec<_>>()
    );
    let reloaded = load_workspace(dir).unwrap();
    assert_eq!(reloaded.lorebook[0].comment, "new title");
    assert_eq!(reloaded.regex_scripts[0].comment, "new title");
    let removed = store
        .apply_patches(
            ws,
            vec![WorkspacePatch::SetLorebook { lorebook: vec![] }],
            true,
            vec![],
        )
        .unwrap();
    assert_eq!(removed.deleted, [lore]);
    assert!(load_workspace(dir).unwrap().lorebook.is_empty());
    assert!(dir.join("greetings/draft/extra.md").is_file());
}

#[test]
fn inserting_an_item_cannot_take_the_existing_file_of_a_later_item() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    init_workspace(dir, ArtifactKind::Charx, "test").unwrap();
    put(dir, "greetings/Intro.md", "existing");
    let mut doc = load_workspace(dir).unwrap();
    doc.greetings.insert(
        0,
        GreetingItem {
            id: "new".into(),
            title: "intro".into(),
            content: "new".into(),
            ..Default::default()
        },
    );
    save_workspace(dir, &doc).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("greetings/Intro.md")).unwrap(),
        "existing"
    );
    let reloaded = load_workspace(dir).unwrap();
    assert_eq!(reloaded.greetings[0].content, "new");
    assert_eq!(reloaded.greetings[1].file_path, "greetings/Intro.md");
}

#[test]
fn moving_a_lore_entry_preserves_the_leaf_and_removes_only_the_old_path() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    init_workspace(dir, ArtifactKind::Charx, "test").unwrap();
    put(
        dir,
        "lorebook/authored-name.md",
        "---\ncomment: Label\n---\ntext",
    );
    let mut doc = load_workspace(dir).unwrap();
    doc.lorebook.push(LorebookItem {
        id: "folder".into(),
        keys: "folder".into(),
        mode: "folder".into(),
        comment: "Destination".into(),
        ..Default::default()
    });
    doc.lorebook[0].folder_id = Some("folder".into());
    save_workspace(dir, &doc).unwrap();
    assert!(!dir.join("lorebook/authored-name.md").exists());
    assert!(dir.join("lorebook/Destination/authored-name.md").is_file());
    let mut doc = load_workspace(dir).unwrap();
    doc.lorebook[0].folder_id = None;
    save_workspace(dir, &doc).unwrap();
    assert!(dir.join("lorebook/authored-name.md").is_file());
    assert!(!dir.join("lorebook/Destination/authored-name.md").exists());
    assert!(dir.join("lorebook/Destination").is_dir());
}

#[test]
fn order_reload_does_not_accept_external_edits_to_dirty_files() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    let ws = dir.to_str().unwrap();
    init_workspace(dir, ArtifactKind::Charx, "test").unwrap();
    let rel = "greetings/Intro.md";
    put(dir, rel, "base");
    let store = WorkspaceStore::new();
    let mut doc = store.load_into_store(ws).unwrap();
    doc.greetings[0].content = "ours".into();
    put(dir, rel, "theirs");
    put(dir, "greetings/_order.yaml", "items: []");
    store
        .reload_paths(
            ws,
            vec!["greetings/_order.yaml".into(), rel.into()],
            vec![],
            vec![rel.into()],
        )
        .unwrap();
    let result = store.save_document(ws, Some(doc), vec![]).unwrap();
    assert_eq!(result.conflicts.len(), 1);
    assert_eq!(result.conflicts[0].baseline, "base");
    assert_eq!(fs::read_to_string(dir.join(rel)).unwrap(), "theirs");
}

#[test]
fn typing_during_reload_keeps_both_versions_until_the_reviewed_disk_text_is_confirmed() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    let ws = dir.to_str().unwrap();
    init_workspace(dir, ArtifactKind::Charx, "Test").unwrap();
    put(dir, "description.md", "base");
    let session = StudioSession::new();
    let call = |cmd, params| session.dispatch_with_meta(cmd, params).unwrap().value;
    call("load_workspace", json!({ "workspaceDir": ws }));

    // The editor was clean when it sent this request, but the user started
    // typing before Studio received the new document.
    put(dir, "description.md", "external\r\n");
    call(
        "reload_workspace_paths",
        json!({ "workspaceDir": ws, "changedPaths": ["description.md"] }),
    );
    let before = snapshot(dir);
    let result = call(
        "patch_workspace",
        json!({
            "workspaceDir": ws, "save": true,
            "patches": [
                { "op": "set_root_field", "field": "description", "value": "ours" },
                { "op": "set_root_field", "field": "first_message", "value": "new greeting" }
            ],
            "conflictPaths": ["description.md"]
        }),
    );
    assert_eq!(result["conflicts"][0]["ours"], "ours");
    assert_eq!(result["conflicts"][0]["disk"], "external\n");
    assert_eq!(snapshot(dir), before);

    let keep = |disk| {
        call(
            "patch_workspace",
            json!({
                "workspaceDir": ws, "save": true,
                "forcePaths": ["description.md"],
                "expectedDisk": { "description.md": disk }
            }),
        )
    };
    put(dir, "description.md", "changed after review");
    let stale = keep("external\n");
    assert_eq!(stale["conflicts"][0]["disk"], "changed after review");
    assert_eq!(stale["written"], json!([]));
    assert_eq!(
        fs::read_to_string(dir.join("description.md")).unwrap(),
        "changed after review"
    );
    assert_eq!(keep("changed after review")["ok"], true);
    assert_eq!(
        fs::read_to_string(dir.join("description.md")).unwrap(),
        "ours"
    );
    assert_eq!(
        fs::read_to_string(dir.join("first-message.md")).unwrap(),
        "new greeting"
    );
}

#[test]
fn partial_review_keeps_changed_and_recreated_files_pending() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    let ws = dir.to_str().unwrap();
    init_workspace(dir, ArtifactKind::Charx, "Test").unwrap();
    put(dir, "description.md", "base");
    put(dir, "first-message.md", "base hello");
    let session = StudioSession::new();
    let call = |cmd, params| session.dispatch_with_meta(cmd, params).unwrap().value;
    call("load_workspace", json!({ "workspaceDir": ws }));
    put(dir, "description.md", "external");
    fs::remove_file(dir.join("first-message.md")).unwrap();
    let initial = call(
        "patch_workspace",
        json!({
            "workspaceDir": ws, "save": true,
            "patches": [
                { "op": "set_root_field", "field": "description", "value": "ours" },
                { "op": "set_root_field", "field": "first_message", "value": "ours hello" }
            ]
        }),
    );
    assert_eq!(initial["conflicts"].as_array().unwrap().len(), 2);
    assert_eq!(initial["conflicts"][1]["disk_deleted"], true);

    // An empty file created after the dialog opened is distinct from a deletion.
    put(dir, "first-message.md", "");
    let partial = call(
        "patch_workspace",
        json!({
            "workspaceDir": ws, "save": true,
            "forcePaths": ["description.md", "first-message.md"],
            "expectedDisk": { "description.md": "external", "first-message.md": null }
        }),
    );
    assert_eq!(partial["written"], json!(["description.md"]));
    assert_eq!(partial["conflicts"][0]["path"], "first-message.md");
    assert_eq!(partial["conflicts"][0]["disk_deleted"], false);
    assert_eq!(
        fs::read_to_string(dir.join("first-message.md")).unwrap(),
        ""
    );
    put(dir, "description.md", "new external");
    let retried = call(
        "patch_workspace",
        json!({
            "workspaceDir": ws, "save": true,
            "forcePaths": ["first-message.md"],
            "expectedDisk": { "first-message.md": "" }
        }),
    );
    assert_eq!(retried["written"], json!(["first-message.md"]));
    assert_eq!(
        fs::read_to_string(dir.join("first-message.md")).unwrap(),
        "ours hello"
    );
    assert_eq!(
        fs::read_to_string(dir.join("description.md")).unwrap(),
        "new external"
    );
}

#[test]
fn onboarding_targeted_save_preserves_hand_authored_config_comments() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    let ws = dir.to_str().unwrap();
    init_workspace(dir, ArtifactKind::Charx, "OnboardingTargeted").unwrap();

    let raw_config = "# custom creator comment\nenabled: true\nmode: html\ntitle: Intro\n";
    put(dir, "onboarding/config.yaml", raw_config);
    put(dir, "onboarding/index.html", "<div>v1</div>");

    let store = WorkspaceStore::new();
    let mut doc = store.load_into_store(ws).unwrap();
    assert_eq!(
        doc.onboarding.as_ref().map(|o| o.html.as_str()),
        Some("<div>v1</div>")
    );

    // Editing only HTML must write only onboarding/index.html and leave config.yaml comments intact.
    doc.onboarding.as_mut().unwrap().html = "<div>v2</div>".into();
    let res = store
        .apply_patches(
            ws,
            vec![WorkspacePatch::SetOnboarding {
                onboarding: doc.onboarding.clone(),
            }],
            true,
            vec![],
        )
        .unwrap();
    assert!(res.conflicts.is_empty());
    assert_eq!(res.written, vec!["onboarding/index.html".to_string()]);
    assert_eq!(
        fs::read_to_string(dir.join("onboarding/config.yaml")).unwrap(),
        raw_config
    );
    assert_eq!(
        fs::read_to_string(dir.join("onboarding/index.html")).unwrap(),
        "<div>v2</div>"
    );

    // Editing description.md must not rewrite onboarding files.
    let res2 = store
        .apply_patches(
            ws,
            vec![WorkspacePatch::SetRootField {
                field: uifumi_core::workspace::RootTextField::Description,
                value: "Updated desc".into(),
            }],
            true,
            vec![],
        )
        .unwrap();
    assert_eq!(res2.written, vec!["description.md".to_string()]);
    assert_eq!(
        fs::read_to_string(dir.join("onboarding/config.yaml")).unwrap(),
        raw_config
    );
}
