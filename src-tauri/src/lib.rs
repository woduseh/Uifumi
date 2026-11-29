use base64::{engine::general_purpose::STANDARD as B64, Engine};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};
use uifumi_core::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset, import_asset_bytes,
        import_asset_files, list_workspace_assets, optimize_assets_webp, rename_workspace_asset,
        UploadedAssetBytes,
    },
    codec_charx::parse_png_card,
    danbooru::{search_tags, validate_tags},
    diagnose::diagnose_workspace,
    diff::diff_targets,
    simulate::{simulate_workspace, SimulateRequest},
    uimori::{push_to_uimori, UimoriPushRequest},
    workspace::{
        init_workspace, load_workspace, materialize_workspace_files, pack_from_dir,
        save_workspace_incremental, unpack_to_dir, ArtifactKind, WorkspaceDocument,
    },
};

struct WatcherState {
    watcher: Mutex<Option<RecommendedWatcher>>,
    snapshots: Mutex<HashMap<String, BTreeMap<String, Vec<u8>>>>,
    self_writes: Arc<Mutex<HashMap<String, Instant>>>,
}

impl Default for WatcherState {
    fn default() -> Self {
        Self {
            watcher: Mutex::new(None),
            snapshots: Mutex::new(HashMap::new()),
            self_writes: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

fn normalize_rel(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let norm = rel.to_string_lossy().replace('\\', "/");
    if norm.is_empty() || norm.contains(".uifumi") || norm.ends_with(".tmp") {
        return None;
    }
    Some(norm)
}

fn record_snapshot(state: &WatcherState, workspace_dir: &str, doc: &WorkspaceDocument) {
    if let Ok(snap) = materialize_workspace_files(doc) {
        if let Ok(mut guard) = state.snapshots.lock() {
            guard.insert(workspace_dir.to_string(), snap);
        }
    }
}

fn start_watching(app: &AppHandle, state: &WatcherState, workspace_dir: &str) {
    let dir_owned = workspace_dir.to_string();
    let root_path = PathBuf::from(workspace_dir);
    let app_handle = app.clone();
    let self_writes = Arc::clone(&state.self_writes);
    let last_emit = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10)));

    let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else { return };
        let now = Instant::now();
        let mut external_paths: Vec<String> = Vec::new();

        if let Ok(mut sw) = self_writes.lock() {
            sw.retain(|_, ts| now.duration_since(*ts) < Duration::from_millis(800));
            for p in &event.paths {
                let Some(rel) = normalize_rel(&root_path, p) else {
                    continue;
                };
                if let Some(ts) = sw.get(&rel) {
                    if now.duration_since(*ts) < Duration::from_millis(600) {
                        continue;
                    }
                }
                external_paths.push(rel);
            }
        }

        if external_paths.is_empty() {
            return;
        }
        if let Ok(mut emitted_at) = last_emit.lock() {
            if emitted_at.elapsed() < Duration::from_millis(180) {
                return;
            }
            *emitted_at = Instant::now();
        }
        let _ = app_handle.emit(
            "workspace:external-change",
            json!({ "workspaceDir": dir_owned, "changedPaths": external_paths }),
        );
    });

    if let Ok(mut watcher) = watcher_res {
        let _ = watcher.watch(Path::new(workspace_dir), RecursiveMode::Recursive);
        if let Ok(mut slot) = state.watcher.lock() {
            *slot = Some(watcher);
        }
    }
}

#[tauri::command]
fn open_archive_unpack(
    app: AppHandle,
    state: State<WatcherState>,
    source_path: String,
    target_dir: String,
) -> Result<Value, String> {
    let summary =
        unpack_to_dir(Path::new(&source_path), Path::new(&target_dir)).map_err(|e| e.to_string())?;
    if let Ok(doc) = load_workspace(Path::new(&target_dir)) {
        record_snapshot(&state, &target_dir, &doc);
    }
    start_watching(&app, &state, &target_dir);
    serde_json::to_value(summary).map_err(|e| e.to_string())
}

#[tauri::command]
fn init_new_workspace(
    app: AppHandle,
    state: State<WatcherState>,
    workspace_dir: String,
    kind: String,
    name: String,
) -> Result<Value, String> {
    let k = match kind.as_str() {
        "risum" => ArtifactKind::Risum,
        "risup" => ArtifactKind::Risup,
        _ => ArtifactKind::Charx,
    };
    let doc = init_workspace(Path::new(&workspace_dir), k, &name).map_err(|e| e.to_string())?;
    record_snapshot(&state, &workspace_dir, &doc);
    start_watching(&app, &state, &workspace_dir);
    serde_json::to_value(doc).map_err(|e| e.to_string())
}

#[tauri::command]
fn load_workspace_cmd(
    app: AppHandle,
    state: State<WatcherState>,
    workspace_dir: String,
) -> Result<Value, String> {
    let doc = load_workspace(Path::new(&workspace_dir)).map_err(|e| e.to_string())?;
    record_snapshot(&state, &workspace_dir, &doc);
    start_watching(&app, &state, &workspace_dir);
    serde_json::to_value(doc).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_workspace_cmd(
    state: State<WatcherState>,
    workspace_dir: String,
    document: WorkspaceDocument,
) -> Result<Value, String> {
    let baseline = state
        .snapshots
        .lock()
        .ok()
        .and_then(|g| g.get(&workspace_dir).cloned());

    let report =
        save_workspace_incremental(Path::new(&workspace_dir), baseline.as_ref(), &document)
            .map_err(|e| e.to_string())?;

    let now = Instant::now();
    if let Ok(mut sw) = state.self_writes.lock() {
        for rel in report.written.iter().chain(report.deleted.iter()) {
            sw.insert(rel.clone(), now);
        }
    }
    if let Ok(mut snaps) = state.snapshots.lock() {
        snaps.insert(workspace_dir, report.snapshot);
    }
    Ok(json!({
        "ok": true,
        "written": report.written,
        "deleted": report.deleted
    }))
}

#[tauri::command]
fn pack_workspace_cmd(workspace_dir: String, output_path: String) -> Result<Value, String> {
    let report =
        pack_from_dir(Path::new(&workspace_dir), Path::new(&output_path)).map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

#[tauri::command]
fn push_to_uimori_cmd(workspace_dir: String, request: UimoriPushRequest) -> Result<Value, String> {
    let out = push_to_uimori(Path::new(&workspace_dir), &request).map_err(|e| e.to_string())?;
    serde_json::to_value(out).map_err(|e| e.to_string())
}

#[tauri::command]
fn diff_targets_cmd(left_path: String, right_path: String) -> Result<Value, String> {
    let report =
        diff_targets(Path::new(&left_path), Path::new(&right_path)).map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

#[tauri::command]
fn diagnose_workspace_cmd(workspace_dir: String) -> Result<Value, String> {
    let report = diagnose_workspace(Path::new(&workspace_dir)).map_err(|e| e.to_string())?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

#[tauri::command]
fn simulate_workspace_cmd(workspace_dir: String, request: SimulateRequest) -> Result<Value, String> {
    let out = simulate_workspace(Path::new(&workspace_dir), &request).map_err(|e| e.to_string())?;
    serde_json::to_value(out).map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn manage_assets_cmd(
    workspace_dir: String,
    action: String,
    target: Option<String>,
    custom_block: Option<String>,
    source_paths: Option<Vec<String>>,
    items: Option<Vec<UploadedAssetBytes>>,
    convert_webp: Option<bool>,
    subdir: Option<String>,
    rel_path: Option<String>,
    new_name: Option<String>,
) -> Result<Value, String> {
    let p = Path::new(&workspace_dir);
    match action.as_str() {
        "list" => serde_json::to_value(list_workspace_assets(p).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string()),
        "optimize_webp" => {
            serde_json::to_value(optimize_assets_webp(p).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())
        }
        "analyze_wizard" => {
            serde_json::to_value(analyze_asset_wizard(p).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())
        }
        "apply_wizard" => {
            let t = target.as_deref().unwrap_or("global_note");
            let block = apply_asset_wizard(p, t, custom_block.as_deref())
                .map_err(|e| e.to_string())?;
            Ok(json!({ "block": block }))
        }
        "import_files" => {
            let paths = source_paths.unwrap_or_default();
            let sub = subdir.as_deref().unwrap_or("other");
            serde_json::to_value(
                import_asset_files(p, &paths, sub, convert_webp.unwrap_or(false))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
        }
        "import_bytes" => {
            let list = items.unwrap_or_default();
            let sub = subdir.as_deref().unwrap_or("other");
            serde_json::to_value(
                import_asset_bytes(p, &list, sub, convert_webp.unwrap_or(false))
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())
        }
        "rename" => {
            let rel = rel_path.ok_or_else(|| "rel_path가 필요합니다.".to_string())?;
            let next = new_name.ok_or_else(|| "new_name이 필요합니다.".to_string())?;
            let path = rename_workspace_asset(p, &rel, &next).map_err(|e| e.to_string())?;
            Ok(json!({ "path": path }))
        }
        "delete" => {
            let rel = rel_path.ok_or_else(|| "rel_path가 필요합니다.".to_string())?;
            delete_workspace_asset(p, &rel).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        other => Err(format!("지원하지 않는 에셋 작업입니다: {other}")),
    }
}

#[tauri::command]
fn search_danbooru_cmd(
    query: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
    validate_tags_list: Option<Vec<String>>,
) -> Result<Value, String> {
    if let Some(tags) = validate_tags_list {
        return serde_json::to_value(validate_tags(&tags)).map_err(|e| e.to_string());
    }
    let hits = search_tags(query.as_deref().unwrap_or(""), category.as_deref(), limit.unwrap_or(25));
    serde_json::to_value(hits).map_err(|e| e.to_string())
}

#[tauri::command]
fn read_asset_data_url(workspace_dir: String, rel_path: String) -> Result<String, String> {
    if rel_path.contains("..") {
        return Err("잘못된 에셋 경로입니다.".into());
    }
    let full = Path::new(&workspace_dir).join(rel_path.replace('/', std::path::MAIN_SEPARATOR_STR));
    let bytes = fs::read(&full).map_err(|e| e.to_string())?;
    let mime = match full
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    };
    Ok(format!("data:{mime};base64,{}", B64.encode(bytes)))
}

#[tauri::command]
fn get_app_info_cmd() -> Value {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let cli_path = exe_dir
        .map(|d| d.join("uifumi.exe"))
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "uifumi.exe".to_string());
    let home_dir = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cli_path": cli_path,
        "home_dir": home_dir
    })
}

#[tauri::command]
fn inspect_dropped_path_cmd(path: String) -> Value {
    let p = Path::new(&path);
    if p.is_dir() {
        if p.join("uifumi.yaml").exists() {
            return json!({ "kind": "workspace", "path": path });
        }
        return json!({ "kind": "folder", "path": path });
    }
    if p.is_file() {
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "charx" | "risum" | "risup" | "json") {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace");
            let parent = p.parent().unwrap_or_else(|| Path::new("."));
            let suggested = parent.join(format!("{stem}-workspace"));
            return json!({
                "kind": "archive",
                "path": path,
                "suggested_target_dir": suggested.to_string_lossy().to_string()
            });
        }
        if ext == "png" {
            if let Ok(bytes) = fs::read(p) {
                if parse_png_card(&bytes).is_ok() {
                    let stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace");
                    let parent = p.parent().unwrap_or_else(|| Path::new("."));
                    let suggested = parent.join(format!("{stem}-workspace"));
                    return json!({
                        "kind": "archive",
                        "also_image": true,
                        "path": path,
                        "suggested_target_dir": suggested.to_string_lossy().to_string()
                    });
                }
            }
            return json!({ "kind": "image", "path": path });
        }
        if matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" | "mp3" | "ogg" | "mp4"
        ) {
            return json!({ "kind": "image", "path": path });
        }
    }
    json!({ "kind": "unknown", "path": path })
}

#[tauri::command]
fn pick_path_cmd(
    directory: bool,
    save: Option<bool>,
    default_name: Option<String>,
) -> Option<String> {
    if save.unwrap_or(false) {
        let mut dialog = rfd::FileDialog::new();
        if let Some(name) = default_name {
            dialog = dialog.set_file_name(name);
        }
        return dialog
            .save_file()
            .map(|p| p.to_string_lossy().to_string());
    }
    if directory {
        return rfd::FileDialog::new()
            .pick_folder()
            .map(|p| p.to_string_lossy().to_string());
    }
    rfd::FileDialog::new()
        .add_filter(
            "RisuAI 아카이브",
            &["charx", "risum", "risup", "png", "json"],
        )
        .pick_file()
        .map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
fn pick_asset_files_cmd() -> Vec<String> {
    rfd::FileDialog::new()
        .add_filter(
            "이미지 및 미디어 에셋",
            &["png", "jpg", "jpeg", "webp", "gif", "avif", "bmp", "mp3", "ogg", "mp4"],
        )
        .pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

#[tauri::command]
fn open_in_os(workspace_dir: String, target: String) -> Result<Value, String> {
    match target.as_str() {
        "explorer" => {
            let _ = Command::new("explorer.exe").arg(&workspace_dir).spawn();
        }
        "terminal" => {
            let _ = Command::new("wt.exe")
                .args(["-d", &workspace_dir])
                .spawn()
                .or_else(|_| {
                    Command::new("powershell.exe")
                        .args([
                            "-NoExit",
                            "-Command",
                            &format!("Set-Location '{workspace_dir}'"),
                        ])
                        .spawn()
                });
        }
        "antigravity" => {
            let _ = Command::new("agy").arg(&workspace_dir).spawn();
        }
        _ => {}
    }
    Ok(json!({ "ok": true }))
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(WatcherState::default())
        .setup(|app| {
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_archive_unpack,
            init_new_workspace,
            load_workspace_cmd,
            save_workspace_cmd,
            pack_workspace_cmd,
            push_to_uimori_cmd,
            diff_targets_cmd,
            diagnose_workspace_cmd,
            simulate_workspace_cmd,
            manage_assets_cmd,
            search_danbooru_cmd,
            read_asset_data_url,
            get_app_info_cmd,
            inspect_dropped_path_cmd,
            pick_path_cmd,
            pick_asset_files_cmd,
            open_in_os,
        ])
        .run(tauri::generate_context!())
        .expect("Uifumi 데스크톱 실행 중 오류가 발생했습니다.");
}
