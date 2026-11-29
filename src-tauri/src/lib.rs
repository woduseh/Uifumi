use base64::{engine::general_purpose::STANDARD as B64, Engine};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};
use uifumi_core::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, list_workspace_assets, optimize_assets_webp,
    },
    danbooru::{search_tags, validate_tags},
    diagnose::diagnose_workspace,
    simulate::{simulate_workspace, SimulateRequest},
    workspace::{
        init_workspace, load_workspace, pack_from_dir, save_workspace, unpack_to_dir,
        ArtifactKind, WorkspaceDocument,
    },
};

struct WatcherState {
    watcher: Mutex<Option<RecommendedWatcher>>,
    last_internal_save: Arc<Mutex<Instant>>,
}

impl Default for WatcherState {
    fn default() -> Self {
        Self {
            watcher: Mutex::new(None),
            last_internal_save: Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10))),
        }
    }
}

fn start_watching(app: &AppHandle, state: &WatcherState, workspace_dir: &str) {
    let dir_owned = workspace_dir.to_string();
    let app_handle = app.clone();
    let last_save = Arc::clone(&state.last_internal_save);
    let last_emit = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10)));

    let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else { return };
        let relevant = event.paths.iter().any(|p| {
            let s = p.to_string_lossy();
            !s.contains(".uifumi") && !s.ends_with(".tmp")
        });
        if !relevant {
            return;
        }
        if let Ok(saved_at) = last_save.lock() {
            if saved_at.elapsed() < Duration::from_millis(400) {
                return;
            }
        }
        if let Ok(mut emitted_at) = last_emit.lock() {
            if emitted_at.elapsed() < Duration::from_millis(200) {
                return;
            }
            *emitted_at = Instant::now();
        }
        let _ = app_handle.emit("workspace:external-change", json!({ "workspaceDir": dir_owned }));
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
    start_watching(&app, &state, &workspace_dir);
    serde_json::to_value(doc).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_workspace_cmd(
    state: State<WatcherState>,
    workspace_dir: String,
    document: WorkspaceDocument,
) -> Result<Value, String> {
    if let Ok(mut saved_at) = state.last_internal_save.lock() {
        *saved_at = Instant::now();
    }
    save_workspace(Path::new(&workspace_dir), &document).map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
fn pack_workspace_cmd(workspace_dir: String, output_path: String) -> Result<Value, String> {
    let report =
        pack_from_dir(Path::new(&workspace_dir), Path::new(&output_path)).map_err(|e| e.to_string())?;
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
fn manage_assets_cmd(
    workspace_dir: String,
    action: String,
    target: Option<String>,
    custom_block: Option<String>,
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
        if matches!(ext.as_str(), "charx" | "risum" | "risup" | "png" | "json") {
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
            diagnose_workspace_cmd,
            simulate_workspace_cmd,
            manage_assets_cmd,
            search_danbooru_cmd,
            read_asset_data_url,
            get_app_info_cmd,
            inspect_dropped_path_cmd,
            pick_path_cmd,
            open_in_os,
        ])
        .run(tauri::generate_context!())
        .expect("Uifumi 데스크톱 실행 중 오류가 발생했습니다.");
}
