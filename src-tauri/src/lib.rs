use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use uifumi_core::{
    assets::get_or_create_thumbnail,
    session::StudioSession,
    store::{studio_instance_info_path, StudioForwardPayload, StudioInstanceInfo},
    uimori::{parse_uifumi_uri, UimoriDeepLink},
    watcher::{
        canonical_or_raw, normalize_rel, run_debouncer_loop, SelfWriteGuard, SelfWriteTracker,
        DEFAULT_DEBOUNCE_MAX_WAIT, DEFAULT_DEBOUNCE_WINDOW,
    },
};
use uuid::Uuid;

struct ActiveWatcher {
    root_canon: PathBuf,
    _watcher: RecommendedWatcher,
}

struct WatcherState {
    watcher: Mutex<Option<ActiveWatcher>>,
    session: Arc<StudioSession>,
    self_writes: Arc<Mutex<SelfWriteTracker>>,
    pending_deep_link: Mutex<Option<UimoriDeepLink>>,
}

impl WatcherState {
    fn with_initial_deep_link(link: Option<UimoriDeepLink>) -> Self {
        Self {
            watcher: Mutex::new(None),
            session: Arc::new(StudioSession::new()),
            self_writes: Arc::new(Mutex::new(SelfWriteTracker::default())),
            pending_deep_link: Mutex::new(link),
        }
    }
}

impl Default for WatcherState {
    fn default() -> Self {
        Self::with_initial_deep_link(None)
    }
}

fn is_mutating_command(cmd: &str, params: &Value) -> bool {
    match cmd {
        "save_workspace"
        | "rename_variable"
        | "pull_from_uimori"
        | "open_archive_unpack"
        | "init_new_workspace" => true,
        "patch_workspace" => params
            .get("save")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        "manage_assets" => !matches!(
            params.get("action").and_then(|v| v.as_str()),
            Some("list" | "analyze_wizard")
        ),
        _ => false,
    }
}

fn stop_watching(state: &WatcherState) {
    let mut slot = state.watcher.lock().unwrap_or_else(|e| e.into_inner());
    *slot = None;
}

fn ensure_watching(app: &AppHandle, state: &WatcherState, workspace_dir: &str) {
    let root_canon = canonical_or_raw(Path::new(workspace_dir));
    let mut slot = state.watcher.lock().unwrap_or_else(|e| e.into_inner());

    if slot
        .as_ref()
        .is_some_and(|active| active.root_canon == root_canon)
    {
        return;
    }

    let _ = app
        .asset_protocol_scope()
        .allow_directory(Path::new(workspace_dir), true);

    let (tx, rx) = mpsc::channel::<Vec<String>>();
    let dir_owned = workspace_dir.to_string();
    let app_handle = app.clone();
    let self_writes = Arc::clone(&state.self_writes);

    thread::spawn(move || {
        run_debouncer_loop(
            rx,
            self_writes,
            DEFAULT_DEBOUNCE_WINDOW,
            DEFAULT_DEBOUNCE_MAX_WAIT,
            move |changed| {
                let _ = app_handle.emit(
                    "workspace:external-change",
                    json!({ "workspaceDir": dir_owned, "changedPaths": changed }),
                );
            },
        );
    });

    let watch_root = root_canon.clone();
    let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else { return };
        if !matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
        ) {
            return;
        }

        let normalized: Vec<String> = event
            .paths
            .iter()
            .filter_map(|p| normalize_rel(&watch_root, p))
            .collect();
        if !normalized.is_empty() {
            let _ = tx.send(normalized);
        }
    });

    if let Ok(mut watcher) = watcher_res {
        if watcher.watch(&root_canon, RecursiveMode::Recursive).is_ok() {
            *slot = Some(ActiveWatcher {
                root_canon,
                _watcher: watcher,
            });
        }
    }
}

fn resolve_cli_path() -> String {
    if let Some(candidate) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("uifumi.exe")))
    {
        if candidate.is_file() {
            return candidate.to_string_lossy().to_string();
        }
    }
    "uifumi.exe".to_string()
}

fn build_app_info() -> Value {
    let home_dir = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    let default_uimori_url = uifumi_core::uimori::resolve_uimori_url(None);
    let has_env_uimori_token = uifumi_core::uimori::resolve_uimori_token(None, None).is_some();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cli_path": resolve_cli_path(),
        "home_dir": home_dir,
        "default_uimori_url": default_uimori_url,
        "has_env_uimori_token": has_env_uimori_token
    })
}

#[tauri::command]
async fn rpc_dispatch(
    app: AppHandle,
    state: State<'_, WatcherState>,
    cmd: String,
    params: Value,
) -> Result<Value, String> {
    if cmd == "get_app_info" {
        return Ok(build_app_info());
    }

    let session = Arc::clone(&state.session);
    let self_writes = Arc::clone(&state.self_writes);
    let is_mutating = is_mutating_command(&cmd, &params);
    let is_close = cmd == "close_workspace";

    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let mut self_write_guard = if is_mutating {
            Some(SelfWriteGuard::acquire(Arc::clone(&self_writes)))
        } else {
            None
        };

        let result = session.dispatch_with_meta(&cmd, params);
        if let Ok(ref out) = result {
            if !out.self_written_paths.is_empty() {
                if let Some(guard) = self_write_guard.as_mut() {
                    guard.record_paths(out.self_written_paths.clone());
                } else if let Ok(mut tracker) = self_writes.lock() {
                    tracker.record_recent(out.self_written_paths.clone(), Instant::now());
                }
            }
        }
        result
    })
    .await
    .map_err(|e| format!("백그라운드 작업 오류: {e}"))??;

    if is_close {
        stop_watching(&state);
    }

    if let Some(dir) = outcome.opened_workspace {
        ensure_watching(&app, &state, &dir);
    }

    Ok(outcome.value)
}

#[tauri::command]
async fn pick_path_cmd(
    window: WebviewWindow,
    directory: bool,
    save: Option<bool>,
    default_name: Option<String>,
) -> Option<String> {
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    if save.unwrap_or(false) {
        if let Some(name) = default_name {
            dialog = dialog.set_file_name(name);
        }
        return dialog
            .save_file()
            .await
            .map(|h| h.path().to_string_lossy().to_string());
    }
    if directory {
        return dialog
            .pick_folder()
            .await
            .map(|h| h.path().to_string_lossy().to_string());
    }
    dialog
        .add_filter(
            "RisuAI 아카이브",
            &["charx", "risum", "risup", "png", "json"],
        )
        .pick_file()
        .await
        .map(|h| h.path().to_string_lossy().to_string())
}

#[tauri::command]
async fn pick_asset_files_cmd(window: WebviewWindow) -> Vec<String> {
    rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter(
            "이미지 및 미디어 에셋",
            &[
                "png", "jpg", "jpeg", "webp", "gif", "avif", "bmp", "mp3", "ogg", "mp4",
            ],
        )
        .pick_files()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|h| h.path().to_string_lossy().to_string())
        .collect()
}

fn try_forward_to_existing_instance(deep_link: Option<&UimoriDeepLink>) -> bool {
    let Some(path) = studio_instance_info_path() else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<StudioInstanceInfo>(&raw) else {
        return false;
    };
    let addr = format!("127.0.0.1:{}", info.port);
    let Ok(mut stream) = TcpStream::connect_timeout(
        &addr.parse().expect("valid loopback addr"),
        Duration::from_millis(250),
    ) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let payload = StudioForwardPayload {
        nonce: info.nonce,
        deep_link: deep_link.cloned(),
        changed_workspace: None,
    };
    let Ok(line) = serde_json::to_string(&payload) else {
        return false;
    };
    if stream.write_all(format!("{line}\n").as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();
    let mut reply = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut reply).is_ok() && reply.trim() == "OK"
}

fn start_single_instance_listener(app: AppHandle) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let nonce = Uuid::new_v4().simple().to_string();
    if let Some(path) = studio_instance_info_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let info = StudioInstanceInfo {
            pid: std::process::id(),
            port: addr.port(),
            nonce: nonce.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&info) {
            let _ = fs::write(&path, bytes);
        }
    }

    thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut line = String::new();
            let read_ok = {
                let mut reader = BufReader::new((&stream).take(64 * 1024));
                reader.read_line(&mut line).is_ok()
            };
            if !read_ok {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<StudioForwardPayload>(line.trim()) else {
                continue;
            };
            if msg.nonce != nonce {
                continue;
            }
            let _ = stream.write_all(b"OK\n");
            let _ = stream.flush();

            if let Some(changed) = msg.changed_workspace {
                let _ = app.emit(
                    "workspace:external-change",
                    json!({
                        "workspaceDir": changed.workspace_dir,
                        "changedPaths": changed.changed_paths
                    }),
                );
                continue;
            }

            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
            if let Some(link) = msg.deep_link {
                let _ = app.emit("uifumi://deep-link", link);
            }
        }
    });
}

#[cfg(windows)]
fn ensure_windows_protocol_registered() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_name = exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !exe_name.starts_with("uifumi-studio") {
        return;
    }
    let expected_cmd = format!("\"{}\" \"%1\"", exe.display());

    let existing = Command::new("reg.exe")
        .args([
            "query",
            r"HKCU\Software\Classes\uifumi\shell\open\command",
            "/ve",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .and_then(|out| {
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        });

    if existing
        .as_deref()
        .is_some_and(|stdout| stdout.contains(&expected_cmd))
    {
        return;
    }

    let _ = Command::new("reg.exe")
        .args([
            "add",
            r"HKCU\Software\Classes\uifumi",
            "/ve",
            "/d",
            "URL:Uifumi Protocol",
            "/f",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = Command::new("reg.exe")
        .args([
            "add",
            r"HKCU\Software\Classes\uifumi",
            "/v",
            "URL Protocol",
            "/t",
            "REG_SZ",
            "/d",
            "",
            "/f",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = Command::new("reg.exe")
        .args([
            "add",
            r"HKCU\Software\Classes\uifumi\shell\open\command",
            "/ve",
            "/d",
            &expected_cmd,
            "/f",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[tauri::command]
fn consume_pending_deep_link(state: State<'_, WatcherState>) -> Option<UimoriDeepLink> {
    state
        .pending_deep_link
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(s) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(s, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_thumb_protocol_path(uri_path: &str) -> PathBuf {
    let stripped = uri_path.strip_prefix('/').unwrap_or(uri_path);
    let decoded = percent_decode_path(stripped);
    if cfg!(windows) {
        let trimmed = decoded.strip_prefix('/').unwrap_or(&decoded);
        PathBuf::from(trimmed)
    } else if decoded.starts_with('/') {
        PathBuf::from(decoded)
    } else {
        PathBuf::from(format!("/{decoded}"))
    }
}

pub fn run() {
    let initial_deep_link = std::env::args()
        .skip(1)
        .find_map(|arg| parse_uifumi_uri(&arg));

    if try_forward_to_existing_instance(initial_deep_link.as_ref()) {
        return;
    }

    #[cfg(windows)]
    ensure_windows_protocol_registered();

    tauri::Builder::default()
        .manage(WatcherState::with_initial_deep_link(initial_deep_link))
        .register_asynchronous_uri_scheme_protocol("uifumi-thumb", |ctx, request, responder| {
            let session = Arc::clone(&ctx.app_handle().state::<WatcherState>().session);
            let uri_path = request.uri().path().to_string();
            tauri::async_runtime::spawn_blocking(move || {
                let target_path = decode_thumb_protocol_path(&uri_path);
                let Some((ws_root, rel_path)) = session.resolve_opened_asset_path(&target_path)
                else {
                    let resp = tauri::http::Response::builder()
                        .status(403)
                        .body(Vec::new())
                        .unwrap_or_default();
                    responder.respond(resp);
                    return;
                };
                match get_or_create_thumbnail(&ws_root, &rel_path) {
                    Ok((bytes, mime)) => {
                        let resp = tauri::http::Response::builder()
                            .status(200)
                            .header("Content-Type", mime)
                            .header("Cache-Control", "public, max-age=3600")
                            .header("X-Content-Type-Options", "nosniff")
                            .header("Content-Security-Policy", "default-src 'none'; sandbox")
                            .body(bytes)
                            .unwrap_or_default();
                        responder.respond(resp);
                    }
                    Err(_) => {
                        let resp = tauri::http::Response::builder()
                            .status(404)
                            .body(Vec::new())
                            .unwrap_or_default();
                        responder.respond(resp);
                    }
                }
            });
        })
        .setup(|app| {
            let _ = app.get_webview_window("main");
            start_single_instance_listener(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            rpc_dispatch,
            pick_path_cmd,
            pick_asset_files_cmd,
            consume_pending_deep_link,
        ])
        .run(tauri::generate_context!())
        .expect("Uifumi 데스크톱 실행 중 오류가 발생했습니다.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_protocol_path_decoding_handles_percent_encoding_and_is_mutating_patch() {
        let decoded =
            decode_thumb_protocol_path("/C%3A%2FWork%2FMy%20Bot%2Fassets%2Fother%2Fhi.png");
        let as_str = decoded.to_string_lossy().replace('\\', "/");
        assert!(as_str.ends_with("Work/My Bot/assets/other/hi.png"));

        assert!(!is_mutating_command(
            "patch_workspace",
            &json!({ "save": false })
        ));
        assert!(is_mutating_command(
            "patch_workspace",
            &json!({ "save": true })
        ));
    }
}
