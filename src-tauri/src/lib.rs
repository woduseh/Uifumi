use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use uifumi_core::session::StudioSession;

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
const DEBOUNCE_MAX_WAIT: Duration = Duration::from_millis(1500);
const SELF_WRITE_SETTLE: Duration = Duration::from_millis(50);
const SELF_WRITE_PATH_TTL: Duration = Duration::from_millis(800);

struct ActiveWatcher {
    root_canon: PathBuf,
    _watcher: RecommendedWatcher,
}

#[derive(Debug, PartialEq, Eq)]
enum FlushDecision {
    Defer(Duration),
    Ready(Vec<String>),
}

#[derive(Default)]
struct SelfWriteTracker {
    active_ops: usize,
    settle_until: Option<Instant>,
    recent_paths: HashMap<String, Instant>,
}

impl SelfWriteTracker {
    fn normalize_key(rel: &str) -> String {
        let norm = rel.replace('\\', "/");
        if cfg!(windows) {
            norm.to_ascii_lowercase()
        } else {
            norm
        }
    }

    fn begin_op(&mut self) {
        self.active_ops += 1;
    }

    fn record_recent(&mut self, paths: Vec<String>, now: Instant) {
        let path_until = now + SELF_WRITE_PATH_TTL;
        for rel in paths {
            self.recent_paths
                .insert(Self::normalize_key(&rel), path_until);
        }
    }

    fn finish_op(&mut self, paths: Vec<String>, now: Instant) {
        self.active_ops = self.active_ops.saturating_sub(1);
        self.record_recent(paths, now);
        if self.active_ops == 0 {
            self.settle_until = Some(now + SELF_WRITE_SETTLE);
        }
    }

    fn evaluate_pending<I>(&mut self, now: Instant, pending: I) -> FlushDecision
    where
        I: IntoIterator<Item = String>,
    {
        self.recent_paths.retain(|_, until| *until > now);
        if self.active_ops > 0 {
            return FlushDecision::Defer(SELF_WRITE_SETTLE);
        }
        if let Some(until) = self.settle_until {
            if until > now {
                return FlushDecision::Defer(until.saturating_duration_since(now));
            }
            self.settle_until = None;
        }
        let external = pending
            .into_iter()
            .filter(|rel| !self.recent_paths.contains_key(&Self::normalize_key(rel)))
            .collect();
        FlushDecision::Ready(external)
    }
}

struct SelfWriteGuard {
    tracker: Arc<Mutex<SelfWriteTracker>>,
    written: Vec<String>,
}

impl SelfWriteGuard {
    fn acquire(tracker: Arc<Mutex<SelfWriteTracker>>) -> Self {
        if let Ok(mut guard) = tracker.lock() {
            guard.begin_op();
        }
        Self {
            tracker,
            written: Vec::new(),
        }
    }

    fn record_paths(&mut self, paths: Vec<String>) {
        self.written.extend(paths);
    }
}

impl Drop for SelfWriteGuard {
    fn drop(&mut self) {
        let paths = std::mem::take(&mut self.written);
        if let Ok(mut guard) = self.tracker.lock() {
            guard.finish_op(paths, Instant::now());
        }
    }
}

struct WatcherState {
    watcher: Mutex<Option<ActiveWatcher>>,
    session: Arc<StudioSession>,
    self_writes: Arc<Mutex<SelfWriteTracker>>,
}

impl Default for WatcherState {
    fn default() -> Self {
        Self {
            watcher: Mutex::new(None),
            session: Arc::new(StudioSession::new()),
            self_writes: Arc::new(Mutex::new(SelfWriteTracker::default())),
        }
    }
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn normalize_path_for_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let stripped = if let Some(unc) = raw.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else if let Some(rest) = raw.strip_prefix("//?/") {
        rest.to_string()
    } else {
        raw
    };
    stripped.trim_end_matches('/').to_string()
}

fn normalize_rel(root_canon: &Path, path: &Path) -> Option<String> {
    let root_norm = normalize_path_for_prefix(root_canon);
    let path_norm = normalize_path_for_prefix(path);

    let matches_prefix = if cfg!(windows) {
        path_norm.len() > root_norm.len()
            && path_norm.as_bytes()[root_norm.len()] == b'/'
            && path_norm[..root_norm.len()].eq_ignore_ascii_case(&root_norm)
    } else {
        path_norm.len() > root_norm.len()
            && path_norm.as_bytes()[root_norm.len()] == b'/'
            && path_norm.starts_with(&root_norm)
    };

    if !matches_prefix {
        return None;
    }

    let rel = &path_norm[root_norm.len() + 1..];
    if rel.is_empty()
        || rel == ".uifumi"
        || rel.starts_with(".uifumi/")
        || rel.contains("/.uifumi/")
        || rel.ends_with(".tmp")
    {
        return None;
    }
    Some(rel.to_string())
}

fn is_mutating_command(cmd: &str, params: &Value) -> bool {
    match cmd {
        "save_workspace"
        | "rename_variable"
        | "pull_from_uimori"
        | "open_archive_unpack"
        | "init_new_workspace"
        | "import_asset_files"
        | "import_asset_bytes"
        | "rename_asset"
        | "delete_asset"
        | "optimize_webp"
        | "apply_asset_wizard" => true,
        "manage_assets" => !matches!(
            params.get("action").and_then(|v| v.as_str()),
            Some("list" | "analyze_wizard")
        ),
        _ => false,
    }
}

fn run_debouncer_loop<F>(
    rx: mpsc::Receiver<Vec<String>>,
    self_writes: Arc<Mutex<SelfWriteTracker>>,
    debounce_window: Duration,
    debounce_max_wait: Duration,
    mut emit: F,
) where
    F: FnMut(Vec<String>),
{
    let mut pending: BTreeSet<String> = BTreeSet::new();
    let mut deadline: Option<Instant> = None;
    let mut first_queued: Option<Instant> = None;
    let mut deferred_until: Option<Instant> = None;

    loop {
        if pending.is_empty() {
            match rx.recv() {
                Ok(paths) => {
                    let now = Instant::now();
                    pending.extend(paths);
                    if !pending.is_empty() {
                        first_queued = Some(now);
                        deadline = Some(now + debounce_window);
                        deferred_until = None;
                    }
                }
                Err(_) => break,
            }
            continue;
        }

        let now = Instant::now();
        let wait = if let Some(defer) = deferred_until {
            defer.saturating_duration_since(now)
        } else {
            let max_deadline = first_queued
                .map(|t| t + debounce_max_wait)
                .unwrap_or(now);
            let next_flush = deadline.unwrap_or(now).min(max_deadline);
            next_flush.saturating_duration_since(now)
        };

        match rx.recv_timeout(wait) {
            Ok(paths) => {
                pending.extend(paths);
                deadline = Some(Instant::now() + debounce_window);
                deferred_until = None;
            }
            Err(RecvTimeoutError::Timeout) => {
                let decision = match self_writes.lock() {
                    Ok(mut tracker) => {
                        tracker.evaluate_pending(Instant::now(), pending.iter().cloned())
                    }
                    Err(_) => FlushDecision::Ready(pending.iter().cloned().collect()),
                };
                match decision {
                    FlushDecision::Defer(delay) => {
                        deferred_until = Some(Instant::now() + delay);
                    }
                    FlushDecision::Ready(changed) => {
                        pending.clear();
                        deadline = None;
                        first_queued = None;
                        deferred_until = None;
                        if !changed.is_empty() {
                            emit(changed);
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn ensure_watching(app: &AppHandle, state: &WatcherState, workspace_dir: &str) {
    let root_canon = canonical_or_raw(Path::new(workspace_dir));
    let mut slot = match state.watcher.lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };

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
            DEBOUNCE_WINDOW,
            DEBOUNCE_MAX_WAIT,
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
        if watcher
            .watch(&root_canon, RecursiveMode::Recursive)
            .is_ok()
        {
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
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cli_path": resolve_cli_path(),
        "home_dir": home_dir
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

pub fn run() {
    tauri::Builder::default()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rel_handles_verbatim_prefix_and_internal_filters() {
        let root = Path::new(r"\\?\C:\Work\MyBot");
        assert_eq!(
            normalize_rel(root, Path::new(r"C:\Work\MyBot\lorebook\Alpha.md")).as_deref(),
            Some("lorebook/Alpha.md")
        );
        assert_eq!(
            normalize_rel(root, Path::new(r"\\?\c:\work\mybot\scripts\lua\main.lua")).as_deref(),
            if cfg!(windows) {
                Some("scripts/lua/main.lua")
            } else {
                None
            }
        );
        assert_eq!(
            normalize_rel(root, Path::new(r"C:\Work\MyBot\.uifumi\raw.json")),
            None
        );
        assert_eq!(
            normalize_rel(root, Path::new(r"C:\Work\MyBot\lorebook\draft.md.tmp")),
            None
        );
        assert_eq!(
            normalize_rel(root, Path::new(r"C:\Work\MyBot2\lorebook\Alpha.md")),
            None
        );
    }

    #[test]
    fn self_write_tracker_defers_during_op_and_filters_only_self_written_paths() {
        let mut tracker = SelfWriteTracker::default();
        let t0 = Instant::now();

        tracker.begin_op();
        assert_eq!(
            tracker.evaluate_pending(
                t0,
                vec!["lorebook/GuiFile.md".into(), "lorebook/AgentFile.md".into()],
            ),
            FlushDecision::Defer(SELF_WRITE_SETTLE)
        );

        tracker.finish_op(vec!["lorebook/GuiFile.md".into()], t0);
        assert!(matches!(
            tracker.evaluate_pending(
                t0 + Duration::from_millis(10),
                vec!["lorebook/GuiFile.md".into(), "lorebook/AgentFile.md".into()],
            ),
            FlushDecision::Defer(_)
        ));

        let after_settle = t0 + SELF_WRITE_SETTLE + Duration::from_millis(5);
        assert_eq!(
            tracker.evaluate_pending(
                after_settle,
                vec!["lorebook/GuiFile.md".into(), "lorebook/AgentFile.md".into()],
            ),
            FlushDecision::Ready(vec!["lorebook/AgentFile.md".into()])
        );

        let after_ttl = t0 + SELF_WRITE_PATH_TTL + Duration::from_millis(20);
        assert_eq!(
            tracker.evaluate_pending(after_ttl, vec!["lorebook/GuiFile.md".into()]),
            FlushDecision::Ready(vec!["lorebook/GuiFile.md".into()])
        );
    }

    #[test]
    fn debouncer_preserves_external_edit_arriving_during_in_flight_gui_save() {
        let tracker = Arc::new(Mutex::new(SelfWriteTracker::default()));
        let (tx, rx) = mpsc::channel::<Vec<String>>();
        let (emitted_tx, emitted_rx) = mpsc::channel::<Vec<String>>();

        let tracker_for_loop = Arc::clone(&tracker);
        let handle = thread::spawn(move || {
            run_debouncer_loop(
                rx,
                tracker_for_loop,
                Duration::from_millis(20),
                Duration::from_millis(500),
                move |paths| {
                    let _ = emitted_tx.send(paths);
                },
            );
        });

        tracker.lock().unwrap().begin_op();
        tx.send(vec!["lorebook/GuiFile.md".into()]).unwrap();
        tx.send(vec!["lorebook/AgentFile.md".into()]).unwrap();

        assert!(emitted_rx
            .recv_timeout(Duration::from_millis(60))
            .is_err());

        tracker
            .lock()
            .unwrap()
            .finish_op(vec!["lorebook/GuiFile.md".into()], Instant::now());

        let emitted = emitted_rx
            .recv_timeout(Duration::from_millis(500))
            .expect("external edit during in-flight save must not be dropped");
        assert_eq!(emitted, vec!["lorebook/AgentFile.md".to_string()]);

        drop(tx);
        handle.join().unwrap();
    }
}
