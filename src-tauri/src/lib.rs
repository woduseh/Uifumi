use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};
use uifumi_core::session::StudioSession;

struct WatcherState {
    watcher: Mutex<Option<RecommendedWatcher>>,
    session: StudioSession,
    self_writes: Arc<Mutex<HashMap<String, Instant>>>,
}

impl Default for WatcherState {
    fn default() -> Self {
        Self {
            watcher: Mutex::new(None),
            session: StudioSession::new(),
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

fn build_app_info() -> Value {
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
fn rpc_dispatch(
    app: AppHandle,
    state: State<WatcherState>,
    cmd: String,
    params: Value,
) -> Result<Value, String> {
    if cmd == "get_app_info" {
        return Ok(build_app_info());
    }

    let outcome = state.session.dispatch_with_meta(&cmd, params)?;

    if let Some(dir) = outcome.opened_workspace {
        let _ = app
            .asset_protocol_scope()
            .allow_directory(Path::new(&dir), true);
        start_watching(&app, &state, &dir);
    }

    if !outcome.self_written_paths.is_empty() {
        let now = Instant::now();
        if let Ok(mut sw) = state.self_writes.lock() {
            for rel in outcome.self_written_paths {
                sw.insert(rel, now);
            }
        }
    }

    Ok(outcome.value)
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
            &[
                "png", "jpg", "jpeg", "webp", "gif", "avif", "bmp", "mp3", "ogg", "mp4",
            ],
        )
        .pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect()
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
            rpc_dispatch,
            pick_path_cmd,
            pick_asset_files_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("Uifumi 데스크톱 실행 중 오류가 발생했습니다.");
}
