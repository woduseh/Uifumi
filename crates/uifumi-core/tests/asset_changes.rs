use serde_json::json;
use std::fs;
use tempfile::{tempdir, TempDir};
use uifumi_core::{
    assets::{
        delete_workspace_assets_batch, import_asset_bytes, optimize_assets_webp,
        plan_asset_deletes, plan_asset_renames, preview_optimize_assets_webp,
        rename_workspace_asset, rename_workspace_assets_batch, UploadedAssetBytes,
    },
    ops::execute_assets_op,
    workspace::{init_workspace, pack_to_bytes, read_raw_sidecar, write_raw_sidecar, ArtifactKind},
};

#[test]
fn deeply_nested_module_assets_stay_in_the_scan_and_export() {
    let dir = tempdir().unwrap();
    let ws = dir.path();
    init_workspace(ws, ArtifactKind::Risum, "Deep").unwrap();
    let item = UploadedAssetBytes {
        filename: "sprite.png".into(),
        data_base64: "YXNzZXQ=".into(),
    };
    let report = import_asset_bytes(ws, &[item], &"d/".repeat(33), false).unwrap();
    let assets = uifumi_core::workspace::scan_assets(ws).unwrap();
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].path, report.imported[0]);
    let bytes = pack_to_bytes(ws).unwrap().2;
    let archive = uifumi_core::codec_risum::parse_risum(&bytes).unwrap();
    assert_eq!(archive.module_json["module"]["assets"][0][0], "sprite");
    assert_eq!(archive.assets, [b"asset".to_vec()]);
}

fn fixture() -> TempDir {
    let dir = tempdir().unwrap();
    let ws = dir.path();
    init_workspace(ws, ArtifactKind::Charx, "assets").unwrap();
    fs::create_dir_all(ws.join("assets/other")).unwrap();
    for name in ["alpha", "beta", "taken"] {
        fs::write(ws.join(format!("assets/other/{name}.png")), name).unwrap();
    }
    fs::write(ws.join("description.md"), "{{img::alpha}} {{img::beta}}").unwrap();
    let mut raw = read_raw_sidecar(ws);
    raw.card = Some(json!({"data": {"assets": [
        {"name": "alpha", "uri": "embeded://assets/other/alpha.png", "ext": "png"},
        {"name": "smile", "uri": "embedded://assets/other/alpha.png", "ext": "png", "x": 8}
    ]}}));
    write_raw_sidecar(ws, &raw).unwrap();
    dir
}

#[test]
fn dry_run_and_apply_reject_the_same_conflicts_without_partial_renames() {
    let dir = fixture();
    let ws = dir.path();
    let original = fs::read(ws.join(".uifumi/raw.json")).unwrap();
    for (second_source, second_name) in [
        ("beta", "taken"),
        ("beta", "Moved"),
        ("alpha", "other"),
        ("missing", "other"),
        ("beta", "---"),
    ] {
        for dry_run in [true, false] {
            let args = json!({
                "action": "rename", "workspace_dir": ws, "dry_run": dry_run,
                "renames": [
                    {"rel_path": "assets/other/alpha.png", "new_name": "moved"},
                    {"rel_path": format!("assets/other/{second_source}.png"), "new_name": second_name}
                ]
            });
            assert!(execute_assets_op(serde_json::from_value(args).unwrap()).is_err());
            assert_eq!(
                fs::read(ws.join("assets/other/alpha.png")).unwrap(),
                b"alpha"
            );
            assert_eq!(fs::read(ws.join("assets/other/beta.png")).unwrap(), b"beta");
            assert_eq!(
                fs::read(ws.join("assets/other/taken.png")).unwrap(),
                b"taken"
            );
            assert!(!ws.join("assets/other/moved.png").exists());
            assert_eq!(fs::read(ws.join(".uifumi/raw.json")).unwrap(), original);
            assert_eq!(
                fs::read_to_string(ws.join("description.md")).unwrap(),
                "{{img::alpha}} {{img::beta}}"
            );
        }
    }
}

#[test]
fn rename_optimize_and_delete_follow_the_metadata_for_every_alias() {
    let dir = fixture();
    let ws = dir.path();
    let image = image::RgbImage::from_pixel(256, 256, image::Rgb([34, 102, 221]));
    image.save(ws.join("assets/other/alpha.png")).unwrap();
    fs::write(
        ws.join("description.md"),
        concat!(
            "{{img::alpha}} {{img::smile}} {{img::smile.png}} ",
            "embeded://assets/other/alpha.png embedded://assets/other/alpha.png"
        ),
    )
    .unwrap();
    let moves = vec![("assets/other/alpha.png".to_owned(), "happy".to_owned())];
    let planned = plan_asset_renames(ws, &moves).unwrap();
    let renamed = rename_workspace_assets_batch(ws, &moves).unwrap();
    assert_eq!(renamed.renamed, planned);
    assert_eq!(renamed.updated_files, ["description.md"]);

    let raw = read_raw_sidecar(ws).card.unwrap();
    let entries = &raw["data"]["assets"];
    assert_eq!(entries[0]["name"], "happy");
    assert_eq!(entries[1]["name"], "smile");
    assert_eq!(entries[1]["x"], 8);
    assert_eq!(entries[1]["uri"], "embedded://assets/other/happy.png");
    assert_eq!(
        preview_optimize_assets_webp(ws, false).unwrap(),
        ["assets/other/happy.png"]
    );
    assert!(ws.join("assets/other/happy.png").exists());

    let report = optimize_assets_webp(ws).unwrap();
    assert_eq!(report.converted, 1);
    assert_eq!(
        fs::read_to_string(ws.join("description.md")).unwrap(),
        concat!(
            "{{img::happy}} {{img::smile}} {{img::smile.webp}} ",
            "embeded://assets/other/happy.webp embedded://assets/other/happy.webp"
        )
    );
    let raw = read_raw_sidecar(ws).card.unwrap();
    assert_eq!(raw["data"]["assets"][1]["ext"], "webp");
    assert_eq!(
        raw["data"]["assets"][1]["uri"],
        "embedded://assets/other/happy.webp"
    );
    delete_workspace_assets_batch(ws, &["assets/other/happy.webp".into()]).unwrap();
    assert_eq!(
        read_raw_sidecar(ws).card.unwrap()["data"]["assets"],
        json!([])
    );
}

#[test]
fn invalid_inputs_do_not_drop_files_or_leave_earlier_uploads() {
    let dir = fixture();
    let ws = dir.path();
    for second in ["assets/other/alpha.png", "assets/other/missing.png"] {
        let paths = ["assets/other/alpha.png".into(), second.to_owned()];
        assert!(plan_asset_deletes(ws, &paths).is_err());
        assert!(delete_workspace_assets_batch(ws, &paths).is_err());
        assert!(ws.join("assets/other/alpha.png").exists());
    }
    let uploads = [
        UploadedAssetBytes {
            filename: "new.png".into(),
            data_base64: "YQ==".into(),
        },
        UploadedAssetBytes {
            filename: "broken.png".into(),
            data_base64: "%%".into(),
        },
    ];
    assert!(import_asset_bytes(ws, &uploads, "other", false).is_err());
    assert!(!ws.join("assets/other/new.png").exists());

    fs::write(ws.join(".uifumi/raw.json"), "{").unwrap();
    assert!(plan_asset_deletes(ws, &["assets/other/alpha.png".into()]).is_err());
    assert!(plan_asset_renames(ws, &[("assets/other/alpha.png".into(), "moved".into())]).is_err());
    assert!(delete_workspace_assets_batch(ws, &["assets/other/alpha.png".into()]).is_err());
    assert!(rename_workspace_asset(ws, "assets/other/alpha.png", "moved").is_err());
    assert!(ws.join("assets/other/alpha.png").exists());
    assert_eq!(fs::read(ws.join(".uifumi/raw.json")).unwrap(), b"{");
}

#[cfg(windows)]
#[test]
fn locked_second_source_restores_the_first_rename() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = fixture();
    let ws = dir.path();
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(ws.join("assets/other/beta.png"))
        .unwrap();
    let renames = [
        ("assets/other/alpha.png".into(), "first".into()),
        ("assets/other/beta.png".into(), "second".into()),
    ];
    assert!(plan_asset_renames(ws, &renames).is_ok());
    assert!(rename_workspace_assets_batch(ws, &renames).is_err());
    assert_eq!(
        fs::read(ws.join("assets/other/alpha.png")).unwrap(),
        b"alpha"
    );
    assert_eq!(fs::read(ws.join("assets/other/beta.png")).unwrap(), b"beta");
    assert!(!ws.join("assets/other/first.png").exists());
    assert!(!ws.join("assets/other/second.png").exists());
}

#[cfg(windows)]
#[test]
fn locked_sidecar_rolls_back_deletes_and_webp_conversion() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = fixture();
    let ws = dir.path();
    let path = ws.join("assets/other/alpha.png");
    image::RgbImage::from_pixel(256, 256, image::Rgb([34, 102, 221]))
        .save(&path)
        .unwrap();
    let before = fs::read(&path).unwrap();
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(ws.join(".uifumi/raw.json"))
        .unwrap();
    assert!(delete_workspace_assets_batch(
        ws,
        &[
            "assets/other/beta.png".into(),
            "assets/other/alpha.png".into()
        ]
    )
    .is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(ws.join("assets/other/beta.png")).unwrap(), b"beta");
    assert!(optimize_assets_webp(ws).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!ws.join("assets/other/alpha.webp").exists());
}

#[cfg(windows)]
#[test]
fn late_text_save_failure_restores_original_names_and_sidecar() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = fixture();
    let ws = dir.path();
    let orig = fs::read(ws.join(".uifumi/raw.json")).unwrap();
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(ws.join("description.md"))
        .unwrap();
    for name in ["renamed", "ALPHA"] {
        assert!(rename_workspace_asset(ws, "assets/other/alpha.png", name).is_err());
        assert_eq!(
            fs::read(ws.join("assets/other/alpha.png")).unwrap(),
            b"alpha"
        );
        assert!(!ws.join("assets/other/renamed.png").exists());
        assert_eq!(fs::read(ws.join(".uifumi/raw.json")).unwrap(), orig);
        assert_eq!(
            fs::read_to_string(ws.join("description.md")).unwrap(),
            "{{img::alpha}} {{img::beta}}"
        );
    }
}
