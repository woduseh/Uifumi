use flate2::{write::GzEncoder, Compression};
use serde_json::json;
use std::{
    fs,
    io::{Cursor, Write},
};
use tempfile::tempdir;
use uifumi_core::{
    cbs::parse_cbs_cst,
    codec_charx::{parse_charx_bytes, sanitize_rel_path},
    codec_risum::build_risum,
    codec_risup::parse_risup,
    rpack,
    session::StudioSession,
    simulate::{simulate_document, SimulateRequest},
    store::WorkspaceStore,
    workspace::{
        init_workspace, load_workspace, unpack_to_dir, ArtifactKind, LuaTriggerItem, RootTextField,
        WorkspacePatch,
    },
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

#[test]
fn sanitize_rel_path_blocks_traversal_colons_and_windows_reserved_names() {
    assert!(sanitize_rel_path("assets/other/hero.png").is_ok());
    assert!(sanitize_rel_path("../escape.png").is_err());
    assert!(sanitize_rel_path("assets/../../escape.png").is_err());
    assert!(sanitize_rel_path("C:evil.png").is_err());
    assert!(sanitize_rel_path("assets/CON.png").is_err());
    assert!(sanitize_rel_path("assets/nul").is_err());
    assert!(sanitize_rel_path("assets/com1.txt").is_err());
    assert!(sanitize_rel_path("assets/trailing.").is_err());
    assert!(sanitize_rel_path("assets/trailing ").is_err());
    assert!(sanitize_rel_path("assets/bad*name.png").is_err());
}

#[test]
fn risum_unpack_sanitizes_traversal_asset_names_and_extensions() {
    let dir = tempdir().unwrap();
    let risum_path = dir.path().join("evil.risum");
    let out_dir = dir.path().join("unpacked");
    let module_json = json!({
        "type": "risuModule",
        "module": {
            "name": "TraversalTest",
            "id": "mod-1",
            "assets": [
                ["../../escaped_name", "", "png"],
                ["normal_name", "", "png/../../evil"]
            ]
        }
    });
    let assets = vec![b"PNGDATA1".to_vec(), b"PNGDATA2".to_vec()];
    let bytes = build_risum(&module_json, &assets).unwrap();
    fs::write(&risum_path, bytes).unwrap();

    unpack_to_dir(&risum_path, &out_dir).unwrap();
    let doc = load_workspace(&out_dir).unwrap();
    assert_eq!(doc.assets.len(), 2);
    assert!(!dir.path().join("escaped_name.png").exists());
    assert!(!dir.path().join("evil").exists());
    for asset in &doc.assets {
        assert!(
            asset.path.starts_with("assets/"),
            "asset path escaped assets/: {}",
            asset.path
        );
        assert!(!asset.path.contains(".."));
        assert!(out_dir.join(&asset.path).is_file());
    }
}

#[test]
fn charx_zip_bomb_entry_is_rejected_without_oom() {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("card.json", opts).unwrap();
        // Write 65 MiB of spaces (compresses to ~65 KiB) to exceed 64 MiB cap.
        let chunk = vec![b' '; 1024 * 1024];
        for _ in 0..65 {
            zip.write_all(&chunk).unwrap();
        }
        zip.finish().unwrap();
    }
    let err = parse_charx_bytes(&cursor.into_inner()).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("한도") || msg.contains("초과"),
        "unexpected error: {msg}"
    );
}

#[test]
fn risup_decompression_bomb_is_rejected_cleanly() {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..65 {
        gz.write_all(&zeros).unwrap();
    }
    let compressed = gz.finish().unwrap();
    let encoded = rpack::encode(&compressed);
    let err = parse_risup(&encoded).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("한도") || msg.contains("초과"),
        "unexpected error: {msg}"
    );
}

#[test]
fn lua_sandbox_blocks_dangerous_globals_bytecode_coroutines_and_heap_flood() {
    let dir = tempdir().unwrap();
    init_workspace(dir.path(), ArtifactKind::Charx, "LuaHardening").unwrap();
    let mut doc = load_workspace(dir.path()).unwrap();

    doc.lua_triggers = vec![LuaTriggerItem {
        id: "t1".into(),
        file_path: "scripts/lua/check.lua".into(),
        name: "check".into(),
        event: "output".into(),
        trigger_id: "t1".into(),
        low_level_access: false,
        conditions: Vec::new(),
        extra: Default::default(),
        content: r#"
function onOutput(triggerId)
    assert(dofile == nil, "dofile should be nil")
    assert(loadfile == nil, "loadfile should be nil")
    assert(collectgarbage == nil, "collectgarbage should be nil")
    assert(warn == nil, "warn should be nil")
    local fn, err = load("\27LuaQ", "bin", "b")
    assert(fn == nil, "binary load must fail")
    setChatVar(triggerId, "sandbox_ok", "yes")
end
"#
        .into(),
    }];
    let res = simulate_document(
        &doc,
        &SimulateRequest {
            message: "hi".into(),
            mode: "output".into(),
            run_lua: true,
            ..SimulateRequest::default()
        },
    );
    assert!(
        res.lua_error.is_none(),
        "unexpected lua_error: {:?}",
        res.lua_error
    );
    assert_eq!(
        res.resolved_variables.get("sandbox_ok").map(String::as_str),
        Some("yes")
    );

    doc.lua_triggers[0].content = r#"
function onOutput(triggerId)
    local co = coroutine.create(function()
        while true do end
    end)
    local ok, err = coroutine.resume(co)
    if not ok then error(err) end
end
"#
    .into();
    let res = simulate_document(
        &doc,
        &SimulateRequest {
            message: "hi".into(),
            mode: "output".into(),
            run_lua: true,
            ..SimulateRequest::default()
        },
    );
    assert!(
        res.lua_error.is_some(),
        "infinite loop in coroutine must abort with lua_error"
    );

    doc.lua_triggers[0].content = r#"
function onOutput(triggerId)
    local big = string.rep("A", 4096)
    for i = 1, 2000 do
        print(big)
    end
end
"#
    .into();
    let res = simulate_document(
        &doc,
        &SimulateRequest {
            message: "hi".into(),
            mode: "output".into(),
            run_lua: true,
            ..SimulateRequest::default()
        },
    );
    assert!(
        res.lua_logs.len() <= 1000,
        "lua_logs exceeded cap: {}",
        res.lua_logs.len()
    );
}

#[test]
fn cbs_deep_nesting_and_extreme_randint_do_not_panic() {
    let deep = "{{".repeat(200) + "x" + &"}}".repeat(200);
    let _ = parse_cbs_cst(&deep);

    let dir = tempdir().unwrap();
    init_workspace(dir.path(), ArtifactKind::Charx, "CbsHardening").unwrap();
    let doc = load_workspace(dir.path()).unwrap();
    let res = simulate_document(
        &doc,
        &SimulateRequest {
            message: format!(
                "{} {{{{randint::9223372036854775807::-9223372036854775808}}}}",
                deep
            ),
            mode: "output".into(),
            run_lua: false,
            ..SimulateRequest::default()
        },
    );
    assert!(!res.after_cbs.is_empty());
}

#[test]
fn cas_save_is_two_phase_atomic_and_respects_skip_baseline_paths() {
    let dir = tempdir().unwrap();
    init_workspace(dir.path(), ArtifactKind::Charx, "CasAtomicity").unwrap();
    let ws = dir.path().to_string_lossy().to_string();

    let store = WorkspaceStore::new();
    let _ = store.load_into_store(&ws).unwrap();

    let fm_path = dir.path().join("first-message.md");
    let desc_path = dir.path().join("description.md");
    let orig_desc = fs::read_to_string(&desc_path).unwrap();
    fs::write(&fm_path, "external agent edit").unwrap();

    let _ = store
        .reload_paths(
            &ws,
            vec!["first-message.md".into()],
            vec![],
            vec!["first-message.md".into()],
        )
        .unwrap();

    let res = store
        .apply_patches(
            &ws,
            vec![
                WorkspacePatch::SetRootField {
                    field: RootTextField::Description,
                    value: "studio new desc".into(),
                },
                WorkspacePatch::SetRootField {
                    field: RootTextField::FirstMessage,
                    value: "studio edit".into(),
                },
            ],
            true,
            vec![],
        )
        .unwrap();

    assert_eq!(res.conflicts.len(), 1);
    assert_eq!(res.conflicts[0].path, "first-message.md");
    assert!(
        res.written.is_empty(),
        "two-phase CAS must write 0 files on conflict"
    );
    assert_eq!(fs::read_to_string(&desc_path).unwrap(), orig_desc);
    assert_eq!(fs::read_to_string(&fm_path).unwrap(), "external agent edit");
}

#[test]
fn asset_optimize_webp_preflight_cas_blocks_before_mutating_disk_assets() {
    let dir = tempdir().unwrap();
    init_workspace(dir.path(), ArtifactKind::Charx, "AssetCas").unwrap();
    let ws = dir.path().to_string_lossy().to_string();

    let other_dir = dir.path().join("assets").join("other");
    fs::create_dir_all(&other_dir).unwrap();
    let png_path = other_dir.join("sample.png");
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    img.save(&png_path).unwrap();

    let session = StudioSession::new();
    session
        .dispatch_with_meta("load_workspace", json!({ "workspaceDir": ws }))
        .unwrap();

    fs::write(dir.path().join("description.md"), "agent edited externally").unwrap();

    let err = session
        .dispatch_with_meta(
            "manage_assets",
            json!({
                "workspaceDir": ws,
                "action": "optimize_webp",
                "lossless": false
            }),
        )
        .unwrap_err();
    assert!(
        err.contains("외부에서 변경") || err.contains("충돌"),
        "expected preflight CAS error, got: {err}"
    );
    assert!(png_path.is_file());
    assert!(!other_dir.join("sample.webp").exists());
}

#[test]
fn open_in_os_rejects_unopened_workspace_and_unc_paths() {
    let dir = tempdir().unwrap();
    let session = StudioSession::new();

    let err1 = session
        .dispatch_with_meta(
            "open_in_os",
            json!({
                "workspaceDir": dir.path().to_string_lossy(),
                "target": "explorer"
            }),
        )
        .unwrap_err();
    assert!(
        err1.contains("열려 있는 공방 폴더만"),
        "expected unopened-root rejection, got: {err1}"
    );

    let err2 = session
        .dispatch_with_meta(
            "open_in_os",
            json!({
                "workspaceDir": r"\\evil-server\share",
                "target": "explorer"
            }),
        )
        .unwrap_err();
    assert!(
        err2.contains("네트워크(UNC)") || err2.contains("열려 있지 않은"),
        "expected UNC rejection, got: {err2}"
    );
}
