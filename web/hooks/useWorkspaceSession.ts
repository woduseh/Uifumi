import { useCallback, useEffect, useRef, useState } from 'react';
import {
  closeWorkspaceSession,
  diagnoseWorkspace,
  getConfirmedServerDoc,
  initWorkspace,
  isTauriRuntime,
  loadWorkspace,
  packWorkspace,
  patchWorkspace,
  recordConfirmedServerDoc,
  reloadWorkspacePaths,
  subscribeExternalChanges,
  unpackArchive,
} from '../lib/api';
import {
  applyResolvedPaths,
  computeDirtyPaths,
  computeWorkspacePatches,
  deepEq,
} from '../lib/doc-diff';
import { mergeAcceptedDiskPaths, mergeExternalWorkspace } from '../lib/merge-doc';
import type {
  ArtifactKind,
  DiagnosisReport,
  RecentWorkspace,
  SaveConflict,
  SaveState,
  WorkspaceDocument,
} from '../lib/types';

const RECENT_KEY = 'uifumi.recent.v1';

function normalizeWorkspacePath(dir: string): string {
  const norm = dir.replace(/\\/g, '/').replace(/\/+$/, '');
  return /^[A-Za-z]:\//.test(norm) ? norm.toLowerCase() : norm;
}

function sameWorkspaceDir(a: string, b: string): boolean {
  return normalizeWorkspacePath(a) === normalizeWorkspacePath(b);
}

function readRecent(): RecentWorkspace[] {
  try {
    const raw = localStorage.getItem(RECENT_KEY);
    return raw ? (JSON.parse(raw) as RecentWorkspace[]) : [];
  } catch {
    return [];
  }
}

function writeRecent(list: RecentWorkspace[]) {
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(list.slice(0, 12)));
  } catch {
    // ignore storage quota errors
  }
}

function joinOutputPath(workspaceDir: string, filename: string): string {
  const sep = workspaceDir.includes('/') && !workspaceDir.includes('\\') ? '/' : '\\';
  const trimmed = workspaceDir.replace(/[\\/]+$/, '');
  return `${trimmed}${sep}${filename}`;
}

interface UseWorkspaceSessionOptions {
  showToast: (text: string) => void;
  showNotice: (text: string, isError?: boolean) => void;
  clearError: () => void;
  onWorkspaceOpened?: (loaded: WorkspaceDocument) => void;
  onWorkspaceClosed?: () => void;
  onAfterSave?: (workspaceDir: string) => void;
}

export function useWorkspaceSession({
  showToast,
  showNotice,
  clearError,
  onWorkspaceOpened,
  onWorkspaceClosed,
  onAfterSave,
}: UseWorkspaceSessionOptions) {
  const [doc, setDoc] = useState<WorkspaceDocument | null>(null);
  const [diagnosis, setDiagnosis] = useState<DiagnosisReport | null>(null);
  const [saveState, setSaveState] = useState<SaveState>('saved');
  const [conflicts, setConflictState] = useState<SaveConflict[]>([]);
  const [conflictReview, setConflictReview] = useState<SaveConflict[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [recent, setRecent] = useState<RecentWorkspace[]>(readRecent);
  const [packPath, setPackPath] = useState('');

  const saveTimerRef = useRef<number | null>(null);
  const docRef = useRef<WorkspaceDocument | null>(null);
  const baseDocRef = useRef<WorkspaceDocument | null>(null);
  const conflictsRef = useRef<SaveConflict[]>([]);
  const conflictPathsRef = useRef(new Set<string>());
  const docRevRef = useRef(0);
  const savedRevRef = useRef(0);
  const conflictRevRef = useRef(0);
  const sessionGenRef = useRef(0);
  const diagnosisRequestRef = useRef(0);
  const saveChainRef = useRef<Promise<boolean>>(Promise.resolve(true));

  const onWorkspaceOpenedRef = useRef(onWorkspaceOpened);
  const onWorkspaceClosedRef = useRef(onWorkspaceClosed);
  const onAfterSaveRef = useRef(onAfterSave);

  onWorkspaceOpenedRef.current = onWorkspaceOpened;
  onWorkspaceClosedRef.current = onWorkspaceClosed;
  onAfterSaveRef.current = onAfterSave;

  const setConflicts = useCallback((next: SaveConflict[]) => {
    conflictsRef.current = next;
    conflictRevRef.current = docRevRef.current;
    conflictPathsRef.current = new Set(next.map((conflict) => conflict.path));
    setConflictState(next);
    if (!next.length) setConflictReview(null);
  }, []);

  const enqueue = useCallback((run: () => Promise<boolean>) => {
    const next = saveChainRef.current.then(run, run);
    saveChainRef.current = next;
    return next;
  }, []);

  const cancelScheduledSave = useCallback(() => {
    if (saveTimerRef.current === null) return;
    window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = null;
  }, []);

  useEffect(() => {
    return () => {
      sessionGenRef.current += 1;
      cancelScheduledSave();
    };
  }, [cancelScheduledSave]);

  const refreshDiagnosis = useCallback(
    async (dir: string, inMemoryDoc?: WorkspaceDocument, expectedGen?: number) => {
      const gen = expectedGen ?? sessionGenRef.current;
      const snapshot = inMemoryDoc ?? docRef.current;
      const request = ++diagnosisRequestRef.current;
      try {
        const report = await diagnoseWorkspace(dir, inMemoryDoc);
        if (
          sessionGenRef.current !== gen ||
          docRef.current !== snapshot ||
          diagnosisRequestRef.current !== request
        )
          return;
        setDiagnosis(report);
      } catch {
        // ignore background diagnosis errors
      }
    },
    [],
  );

  const flushSave = useCallback(
    (force = false, approved?: SaveConflict[]): Promise<boolean> => {
      cancelScheduledSave();

      const queuedGen = sessionGenRef.current;
      const queuedRevision = docRevRef.current;
      const queuedDir = docRef.current?.workspace_dir;
      if (!queuedDir) return Promise.resolve(false);

      const run = async (): Promise<boolean> => {
        let override = queuedRevision === docRevRef.current ? approved : undefined;
        try {
          for (;;) {
            const snapshot = docRef.current;
            if (sessionGenRef.current !== queuedGen || snapshot?.workspace_dir !== queuedDir)
              return false;
            const revision = docRevRef.current;
            if (!force && !override?.length && revision === savedRevRef.current) return true;
            cancelScheduledSave();
            setSaveState('saving');
            const patches = computeWorkspacePatches(getConfirmedServerDoc(queuedDir), snapshot);
            const guards =
              conflictPathsRef.current.size || override?.length
                ? {
                    conflictPaths: [...conflictPathsRef.current],
                    forcePaths: override?.map((c) => c.path),
                    expectedDisk:
                      override &&
                      Object.fromEntries(
                        override.map((c) => [c.path, c.disk_deleted ? null : c.disk]),
                      ),
                  }
                : undefined;
            const res = await patchWorkspace(queuedDir, patches, true, guards);
            const latest: WorkspaceDocument | null = docRef.current;
            if (sessionGenRef.current !== queuedGen || latest?.workspace_dir !== queuedDir) {
              return false;
            }
            const savedDoc = applyResolvedPaths(snapshot, res.resolved_paths);
            const resolved =
              latest === snapshot
                ? savedDoc
                : applyResolvedPaths(latest, res.resolved_paths, snapshot);
            if (resolved !== latest) {
              docRef.current = resolved;
              setDoc(resolved);
            }
            recordConfirmedServerDoc(savedDoc);
            if (baseDocRef.current && override?.length && res.conflicts.length) {
              const accepted = override
                .map((c) => c.path)
                .filter((path) => !res.conflicts.some((c) => c.path === path));
              baseDocRef.current = mergeAcceptedDiskPaths(baseDocRef.current, savedDoc, accepted);
            }
            // A conflict override only covers the revision the user approved.
            override = undefined;
            if (res.conflicts.length && revision !== docRevRef.current) {
              for (const conflict of res.conflicts) conflictPathsRef.current.add(conflict.path);
              continue;
            }
            setConflicts(res.conflicts);
            if (res.conflicts.length > 0) {
              cancelScheduledSave();
              setSaveState('conflict');
              showToast(
                `외부 편집 충돌 ${res.conflicts.length}건이 감지되어 덮어쓰기를 중단했습니다.`,
              );
              return false;
            }
            baseDocRef.current = savedDoc;
            savedRevRef.current = revision;
            if (docRevRef.current !== revision) continue;
            setSaveState('saved');
            void refreshDiagnosis(queuedDir, savedDoc, queuedGen);
            onAfterSaveRef.current?.(queuedDir);
            return true;
          }
        } catch (err) {
          if (sessionGenRef.current === queuedGen) {
            setSaveState(conflictsRef.current.length > 0 ? 'conflict' : 'dirty');
            showNotice(err instanceof Error ? err.message : String(err), true);
          }
          return false;
        }
      };

      return enqueue(run);
    },
    [cancelScheduledSave, enqueue, refreshDiagnosis, setConflicts, showNotice, showToast],
  );

  useEffect(() => {
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      if (docRef.current && docRevRef.current !== savedRevRef.current) {
        void flushSave(false);
        e.preventDefault();
        e.returnValue = '';
      }
    };
    const onVisibilityChange = () => {
      if (
        document.visibilityState === 'hidden' &&
        docRef.current &&
        docRevRef.current !== savedRevRef.current &&
        conflictsRef.current.length === 0
      ) {
        void flushSave(false);
      }
    };
    window.addEventListener('beforeunload', onBeforeUnload);
    document.addEventListener('visibilitychange', onVisibilityChange);

    let unlistenClose: (() => void) | null = null;
    let cancelled = false;
    let closing = false;
    if (isTauriRuntime()) {
      void import('@tauri-apps/api/window')
        .then(async ({ getCurrentWindow }) => {
          const win = getCurrentWindow();
          const stop = await win.onCloseRequested(async (event) => {
            if (closing) {
              event.preventDefault();
              return;
            }
            if (docRef.current && conflictsRef.current.length > 0) {
              event.preventDefault();
              showNotice('미해결 편집 충돌이 있습니다. 충돌을 해결한 뒤 창을 닫아 주세요.', true);
              return;
            }
            if (docRef.current && docRevRef.current !== savedRevRef.current) {
              event.preventDefault();
              closing = true;
              try {
                const saved = await flushSave(false);
                if (!saved) {
                  closing = false;
                  showNotice(
                    '변경사항을 저장하지 못해 창 닫기를 중단했습니다. 충돌 또는 오류를 확인해 주세요.',
                    true,
                  );
                  return;
                }
                await win.destroy();
              } catch {
                closing = false;
              }
            }
          });
          if (cancelled) {
            stop();
          } else {
            unlistenClose = stop;
          }
        })
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      unlistenClose?.();
      window.removeEventListener('beforeunload', onBeforeUnload);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [flushSave, showNotice]);

  const pushRecent = useCallback((loaded: WorkspaceDocument) => {
    setRecent((prev) => {
      const next: RecentWorkspace[] = [
        {
          workspace_dir: loaded.workspace_dir,
          name: loaded.manifest.name || '이름 없음',
          kind: loaded.kind,
          opened_at: new Date().toISOString(),
        },
        ...prev.filter((r) => r.workspace_dir !== loaded.workspace_dir),
      ];
      writeRecent(next);
      return next;
    });
  }, []);

  const removeRecent = useCallback((dir: string) => {
    setRecent((prev) => {
      const next = prev.filter((r) => r.workspace_dir !== dir);
      writeRecent(next);
      return next;
    });
  }, []);

  const leaveWorkspace = useCallback(async (): Promise<number | null> => {
    if (docRef.current && conflictsRef.current.length > 0) {
      showNotice('미해결 편집 충돌이 있습니다. 충돌을 해결한 뒤 공방을 닫아 주세요.', true);
      return null;
    }
    if (docRef.current && docRevRef.current !== savedRevRef.current) {
      if (!(await flushSave(false))) return null;
    }
    const gen = sessionGenRef.current + 1;
    sessionGenRef.current = gen;
    const prevDir = docRef.current?.workspace_dir;
    if (!prevDir) return gen;

    cancelScheduledSave();
    docRef.current = null;
    baseDocRef.current = null;
    savedRevRef.current = docRevRef.current;
    setConflicts([]);
    setDoc(null);
    setDiagnosis(null);
    setSaveState('saved');
    onWorkspaceClosedRef.current?.();
    try {
      await closeWorkspaceSession(prevDir);
      return gen;
    } catch (err) {
      if (sessionGenRef.current === gen) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      }
      return null;
    }
  }, [cancelScheduledSave, flushSave, setConflicts, showNotice]);

  const openWorkspaceDir = useCallback(
    async (dir: string): Promise<boolean> => {
      const gen = await leaveWorkspace();
      if (gen === null || sessionGenRef.current !== gen) return false;
      setBusy(true);
      clearError();
      try {
        const loaded = await loadWorkspace(dir);
        if (sessionGenRef.current !== gen) return false;
        baseDocRef.current = loaded;
        docRef.current = loaded;
        docRevRef.current += 1;
        savedRevRef.current = docRevRef.current;
        setConflicts([]);
        setDoc(loaded);
        setSaveState('saved');
        setPackPath(
          joinOutputPath(
            loaded.workspace_dir,
            `${loaded.manifest.name || 'output'}.${loaded.kind}`,
          ),
        );
        pushRecent(loaded);
        onWorkspaceOpenedRef.current?.(loaded);
        void refreshDiagnosis(loaded.workspace_dir, loaded, gen);
        return true;
      } catch (err) {
        if (sessionGenRef.current === gen) {
          showNotice(err instanceof Error ? err.message : String(err), true);
        }
        return false;
      } finally {
        if (sessionGenRef.current === gen) {
          setBusy(false);
        }
      }
    },
    [clearError, leaveWorkspace, pushRecent, refreshDiagnosis, setConflicts, showNotice],
  );

  const closeWorkspace = useCallback(async (): Promise<boolean> => {
    const gen = await leaveWorkspace();
    if (gen === null || sessionGenRef.current !== gen) return false;
    setBusy(false);
    return true;
  }, [leaveWorkspace]);

  const applyBackendDocument = useCallback(
    (reported: WorkspaceDocument, toastOnExternal = false): boolean => {
      const gen = sessionGenRef.current;
      const current = docRef.current;
      if (!current || !sameWorkspaceDir(current.workspace_dir, reported.workspace_dir))
        return false;
      const buffered = conflictPathsRef.current.size
        ? getConfirmedServerDoc(reported.workspace_dir)
        : null;
      const res = mergeExternalWorkspace(baseDocRef.current, current, reported, buffered);
      recordConfirmedServerDoc(reported);
      baseDocRef.current = res.baseline;
      for (const path of res.conflictPaths) conflictPathsRef.current.add(path);
      docRef.current = res.merged;
      if (docRevRef.current !== savedRevRef.current && res.updatedLabels.length > 0) {
        docRevRef.current += 1;
      }
      setDoc(res.merged);
      void refreshDiagnosis(reported.workspace_dir, res.merged, gen);
      if (res.conflicts.length > 0) {
        cancelScheduledSave();
        void flushSave(false);
        if (toastOnExternal) {
          showToast(
            `외부 편집 충돌 감지 (${res.conflicts.slice(0, 2).join(', ')}) — 디스크 보호를 위해 자동 덮어쓰기를 중단합니다.`,
          );
        }
        return true;
      }
      if (toastOnExternal && res.updatedLabels.length > 0) {
        showToast(`외부 변경사항을 실시간 반영했습니다 (${res.updatedLabels.join(', ')})`);
      }
      return false;
    },
    [cancelScheduledSave, flushSave, refreshDiagnosis, showToast],
  );

  const reloadWorkspaceFromDisk = useCallback(
    async (changedPaths: string[] = [], notify = false, supplied?: WorkspaceDocument) => {
      const gen = sessionGenRef.current;
      const base = baseDocRef.current;
      await enqueue(async () => {
        const current = docRef.current;
        if (!current || sessionGenRef.current !== gen) return false;
        if (supplied && !sameWorkspaceDir(current.workspace_dir, supplied.workspace_dir))
          return false;
        const fresh =
          supplied && base === baseDocRef.current
            ? supplied
            : await reloadWorkspacePaths(
                current.workspace_dir,
                changedPaths,
                undefined,
                computeDirtyPaths(baseDocRef.current, current),
              );
        if (sessionGenRef.current !== gen) return false;
        const conflict = applyBackendDocument(fresh, notify);
        if (!conflict && changedPaths.some((path) => conflictPathsRef.current.has(path))) {
          void flushSave(false);
        }
        return true;
      });
    },
    [applyBackendDocument, enqueue, flushSave],
  );

  const syncBackendDocument = useCallback(
    (nextDoc?: WorkspaceDocument) => reloadWorkspaceFromDisk([], false, nextDoc),
    [reloadWorkspaceFromDisk],
  );

  const reviewConflicts = useCallback(async () => {
    if (conflictRevRef.current !== docRevRef.current) await flushSave(true);
    if (conflictRevRef.current === docRevRef.current && conflictsRef.current.length) {
      setConflictReview(conflictsRef.current);
    }
  }, [flushSave]);

  // The watcher can deliver another version between reading the diff and
  // clicking a button. Keep the displayed comparison and the decision together.
  const reviewIsCurrent = useCallback(() => {
    if (!conflictReview || deepEq(conflictReview, conflictsRef.current)) return true;
    setConflictReview(conflictsRef.current.length ? conflictsRef.current : null);
    showToast('검토 중 파일이 다시 바뀌었습니다. 최신 내용을 확인해 주세요.');
    return false;
  }, [conflictReview, showToast]);

  const finishResolution = useCallback(() => {
    const latest = conflictsRef.current;
    setConflictReview((open) => (open && latest.length ? latest : null));
    setBusy(false);
  }, []);

  const resolveKeepOurs = useCallback(
    async (paths: string[]) => {
      if (!docRef.current || paths.length === 0 || !reviewIsCurrent()) return;
      setBusy(true);
      try {
        const approved = (conflictReview ?? conflicts).filter((c) => paths.includes(c.path));
        if (approved.length !== paths.length) return;
        const ok = await flushSave(true, approved);
        if (ok) {
          showToast(`선택한 충돌 ${paths.length}건을 내 편집으로 저장했습니다.`);
        }
      } finally {
        finishResolution();
      }
    },
    [conflictReview, conflicts, finishResolution, flushSave, reviewIsCurrent, showToast],
  );

  const resolveAcceptDisk = useCallback(
    async (paths: string[]) => {
      const confirmed = docRef.current;
      if (!confirmed || paths.length === 0 || !reviewIsCurrent()) return;
      const gen = sessionGenRef.current;
      setBusy(true);
      try {
        const needsSave = await enqueue(async () => {
          const current = docRef.current;
          if (!current || sessionGenRef.current !== gen) return false;
          const remainingDirty = computeDirtyPaths(baseDocRef.current, current).filter(
            (path) => !paths.includes(path),
          );
          const fresh = await reloadWorkspacePaths(
            current.workspace_dir,
            paths,
            paths,
            remainingDirty,
          );
          const latest = docRef.current;
          if (!latest || sessionGenRef.current !== gen) return false;
          recordConfirmedServerDoc(fresh);

          // Closing the modal does not cancel the read. Keep any text entered
          // since the click and compare it again against the newly read disk.
          const edited = new Set(computeDirtyPaths(confirmed, latest));
          const accepted = paths.filter((path) => !edited.has(path));
          const remaining = conflictsRef.current.filter((c) => !accepted.includes(c.path));
          const merged = mergeAcceptedDiskPaths(latest, fresh, accepted);
          const nextBase = baseDocRef.current
            ? mergeAcceptedDiskPaths(baseDocRef.current, fresh, accepted)
            : fresh;
          baseDocRef.current = nextBase;
          docRef.current = merged;
          const dirty = computeDirtyPaths(nextBase, merged).length > 0;
          docRevRef.current += 1;
          if (!remaining.length && !dirty) savedRevRef.current = docRevRef.current;
          setSaveState(remaining.length ? 'conflict' : dirty ? 'dirty' : 'saved');
          setConflicts(remaining);
          setDoc(merged);
          if (accepted.length) {
            showToast(`선택한 충돌 ${accepted.length}건에 디스크 버전을 채택했습니다.`);
          }
          if (remaining.some((c) => edited.has(c.path)) || (!remaining.length && dirty))
            return true;
          void refreshDiagnosis(merged.workspace_dir, merged, gen);
          return false;
        });
        if (needsSave && sessionGenRef.current === gen) await flushSave(false);
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        finishResolution();
      }
    },
    [
      enqueue,
      finishResolution,
      flushSave,
      refreshDiagnosis,
      reviewIsCurrent,
      setConflicts,
      showNotice,
      showToast,
    ],
  );

  useEffect(() => {
    let active = true;
    let cleanup: (() => void) | null = null;
    void subscribeExternalChanges((changedDir, changedPaths) => {
      if (!active || !docRef.current) return;
      if (!sameWorkspaceDir(docRef.current.workspace_dir, changedDir)) return;
      void reloadWorkspaceFromDisk(changedPaths, true).catch(() => {
        // Ignore transient reload errors from external writes.
      });
    }).then((fn) => {
      if (!active) fn();
      else cleanup = fn;
    });
    return () => {
      active = false;
      cleanup?.();
    };
  }, [reloadWorkspaceFromDisk]);

  const mutateDoc = useCallback(
    (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => {
      const current = docRef.current;
      if (!current) return;
      const next = updater(current);
      if (next === current) return;
      docRef.current = next;
      docRevRef.current += 1;
      setDoc(next);
      setSaveState(conflictsRef.current.length > 0 ? 'conflict' : 'dirty');
      cancelScheduledSave();
      if (conflictsRef.current.length === 0) {
        saveTimerRef.current = window.setTimeout(() => {
          saveTimerRef.current = null;
          void flushSave(false);
        }, 650);
      }
    },
    [cancelScheduledSave, flushSave],
  );

  const handleUnpack = useCallback(
    async (sourcePath: string, targetDir: string) => {
      setBusy(true);
      clearError();
      try {
        const res = await unpackArchive(sourcePath, targetDir);
        if (!(await openWorkspaceDir(targetDir))) return;
        if (res.roundtrip && !res.roundtrip.ok) {
          showNotice(
            `해체 완료 (주의: 왕복 점검에서 드리프트 ${res.roundtrip.drifts.length}건이 감지되었습니다. 진단실에서 확인하세요.)`,
            true,
          );
        } else {
          showToast('아카이브를 평문 공방 폴더로 무손실 해체했습니다.');
        }
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    },
    [clearError, openWorkspaceDir, showNotice, showToast],
  );

  const handleCreate = useCallback(
    async (workspaceDir: string, kind: ArtifactKind, name: string) => {
      setBusy(true);
      clearError();
      try {
        await initWorkspace(workspaceDir, kind, name);
        if (!(await openWorkspaceDir(workspaceDir))) return;
        showToast('새 공방을 만들었습니다.');
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    },
    [clearError, openWorkspaceDir, showNotice, showToast],
  );

  const runPack = useCallback(async () => {
    const current = docRef.current;
    if (!current || !packPath.trim()) return false;
    setBusy(true);
    try {
      if (docRevRef.current !== savedRevRef.current) {
        const saved = await flushSave(false);
        if (!saved) return false;
      }
      const report = await packWorkspace(current.workspace_dir, packPath.trim());
      showToast(`제본을 마쳤습니다 (${(report.byte_size / 1024).toFixed(1)} KB).`);
      return true;
    } catch (err) {
      showNotice(err instanceof Error ? err.message : String(err), true);
      return false;
    } finally {
      setBusy(false);
    }
  }, [flushSave, packPath, showNotice, showToast]);

  return {
    doc,
    docRef,
    diagnosis,
    saveState,
    conflicts,
    conflictReview,
    closeConflictReview: () => setConflictReview(null),
    busy,
    setBusy,
    recent,
    packPath,
    setPackPath,
    refreshDiagnosis,
    openWorkspaceDir,
    closeWorkspace,
    applyBackendDocument,
    reloadWorkspaceFromDisk,
    syncBackendDocument,
    reviewConflicts,
    resolveKeepOurs,
    resolveAcceptDisk,
    removeRecent,
    mutateDoc,
    flushSave,
    handleUnpack,
    handleCreate,
    runPack,
  };
}
