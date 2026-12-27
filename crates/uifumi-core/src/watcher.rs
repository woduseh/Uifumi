use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub const DEFAULT_DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);
pub const DEFAULT_DEBOUNCE_MAX_WAIT: Duration = Duration::from_millis(1500);
pub const SELF_WRITE_SETTLE: Duration = Duration::from_millis(50);
pub const SELF_WRITE_PATH_TTL: Duration = Duration::from_millis(800);

#[derive(Debug, PartialEq, Eq)]
pub enum FlushDecision {
    Defer(Duration),
    Ready(Vec<String>),
}

#[derive(Default)]
pub struct SelfWriteTracker {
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

    pub fn begin_op(&mut self) {
        self.active_ops += 1;
    }

    pub fn record_recent(&mut self, paths: Vec<String>, now: Instant) {
        let path_until = now + SELF_WRITE_PATH_TTL;
        for rel in paths {
            self.recent_paths
                .insert(Self::normalize_key(&rel), path_until);
        }
    }

    pub fn finish_op(&mut self, paths: Vec<String>, now: Instant) {
        self.active_ops = self.active_ops.saturating_sub(1);
        self.record_recent(paths, now);
        if self.active_ops == 0 {
            self.settle_until = Some(now + SELF_WRITE_SETTLE);
        }
    }

    pub fn evaluate_pending<I>(&mut self, now: Instant, pending: I) -> FlushDecision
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

pub struct SelfWriteGuard {
    tracker: Arc<Mutex<SelfWriteTracker>>,
    written: Vec<String>,
}

impl SelfWriteGuard {
    pub fn acquire(tracker: Arc<Mutex<SelfWriteTracker>>) -> Self {
        if let Ok(mut guard) = tracker.lock() {
            guard.begin_op();
        }
        Self {
            tracker,
            written: Vec::new(),
        }
    }

    pub fn record_paths(&mut self, paths: Vec<String>) {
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

pub fn canonical_or_raw(path: &Path) -> PathBuf {
    if path.as_os_str().is_empty() {
        return path.to_path_buf();
    }
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        return path.to_path_buf();
    };
    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if let Ok(canon) = fs::canonicalize(&normalized) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while let Some(parent) = cur.parent() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        if let Ok(mut canon) = fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cur = parent;
    }
    normalized
}

pub fn normalize_path_for_prefix(path: &Path) -> String {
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

pub fn is_ignored_rel_path(rel: &str) -> bool {
    rel.is_empty()
        || rel == ".uifumi"
        || rel.starts_with(".uifumi/")
        || rel.contains("/.uifumi/")
        || rel == ".git"
        || rel.starts_with(".git/")
        || rel.contains("/.git/")
        || rel.ends_with(".tmp")
}

pub fn normalize_rel(root_canon: &Path, path: &Path) -> Option<String> {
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
    if is_ignored_rel_path(rel) {
        return None;
    }
    Some(rel.to_string())
}

pub fn run_debouncer_loop<F>(
    rx: mpsc::Receiver<Vec<String>>,
    self_writes: Arc<Mutex<SelfWriteTracker>>,
    debounce_window: Duration,
    debounce_max_wait: Duration,
    emit: F,
) where
    F: FnMut(Vec<String>),
{
    run_debouncer_loop_checked(
        rx,
        self_writes,
        debounce_window,
        debounce_max_wait,
        |_| true,
        emit,
    );
}

pub(crate) fn run_debouncer_loop_checked(
    rx: mpsc::Receiver<Vec<String>>,
    self_writes: Arc<Mutex<SelfWriteTracker>>,
    debounce_window: Duration,
    debounce_max_wait: Duration,
    mut still_ours: impl FnMut(&str) -> bool,
    mut emit: impl FnMut(Vec<String>),
) {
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
                    FlushDecision::Ready(mut changed) => {
                        // A single notification batch can contain our write and an
                        // external edit to the same path. Check only the suppressed
                        // paths, outside the tracker lock. Both lists are sorted.
                        if changed.len() != pending.len() {
                            changed = std::mem::take(&mut pending)
                                .into_iter()
                                .filter(|p| changed.binary_search(p).is_ok() || !still_ours(p))
                                .collect();
                        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn normalize_rel_handles_verbatim_prefix_and_internal_filters() {
        let root = Path::new(r"\\?\C:\Work\MyBot");
        assert_eq!(
            normalize_rel(root, Path::new(r"C:\Work\MyBot\lorebook\Alpha.md")).as_deref(),
            Some("lorebook/Alpha.md")
        );
        assert_eq!(
            normalize_rel(
                root,
                Path::new(r"\\?\c:\work\mybot\scripts\lua\main.lua")
            )
            .as_deref(),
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
            normalize_rel(root, Path::new(r"C:\Work\MyBot\.git\HEAD")),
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
