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
import { applyResolvedPaths, computeDirtyPaths, computeWorkspacePatches } from '../lib/doc-diff';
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
  const [conflicts, setConflicts] = useState<SaveConflict[]>([]);
  const [busy, setBusy] = useState(false);
  const [recent, setRecent] = useState<RecentWorkspace[]>(readRecent);
  const [packPath, setPackPath] = useState('');

  const saveTimerRef = useRef<number | null>(null);
  const docRef = useRef<WorkspaceDocument | null>(null);
  const baseDocRef = useRef<WorkspaceDocument | null>(null);
  const conflictsRef = useRef<SaveConflict[]>([]);
  const docRevRef = useRef(0);
  const savedRevRef = useRef(0);
  const sessionGenRef = useRef(0);
  const saveChainRef = useRef<Promise<boolean>>(Promise.resolve(true));

  const onWorkspaceOpenedRef = useRef(onWorkspaceOpened);
  const onWorkspaceClosedRef = useRef(onWorkspaceClosed);
  const onAfterSaveRef = useRef(onAfterSave);

  onWorkspaceOpenedRef.current = onWorkspaceOpened;
  onWorkspaceClosedRef.current = onWorkspaceClosed;
  onAfterSaveRef.current = onAfterSave;
  conflictsRef.current = conflicts;

  useEffect(() => {
    return () => {
      sessionGenRef.current += 1;
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
    };
  }, []);

  const refreshDiagnosis = useCallback(
    async (dir: string, inMemoryDoc?: WorkspaceDocument, expectedGen?: number) => {
      const gen = expectedGen ?? sessionGenRef.current;
      try {
        const report = await diagnoseWorkspace(dir, inMemoryDoc);
        if (sessionGenRef.current !== gen) return;
        setDiagnosis(report);
      } catch {
        // ignore background diagnosis errors
      }
    },
    [],
  );

  const flushSave = useCallback(
    (force = false, forcePaths?: string[]): Promise<boolean> => {
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }

      const queuedGen = sessionGenRef.current;
      const queuedDir = docRef.current?.workspace_dir;
      if (!queuedDir) return Promise.resolve(false);

      const run = async (): Promise<boolean> => {
        if (sessionGenRef.current !== queuedGen) return false;
        const toSave = docRef.current;
        if (!toSave || toSave.workspace_dir !== queuedDir) return false;
        const targetRev = docRevRef.current;
        const hasForcePaths = Boolean(forcePaths && forcePaths.length > 0);
        if (!force && !hasForcePaths && targetRev === savedRevRef.current) return true;

        setSaveState('saving');
        try {
          const synced = getConfirmedServerDoc(toSave.workspace_dir);
          const patches = computeWorkspacePatches(synced, toSave);
          const res = await patchWorkspace(toSave.workspace_dir, patches, true, forcePaths);
          if (
            sessionGenRef.current !== queuedGen ||
            docRef.current?.workspace_dir !== toSave.workspace_dir
          ) {
            return false;
          }

          let savedDoc = toSave;
          if (res.resolved_paths.length > 0) {
            savedDoc = applyResolvedPaths(toSave, res.resolved_paths);
            const latest = docRef.current;
            if (latest) {
              const patched = applyResolvedPaths(latest, res.resolved_paths);
              if (patched !== latest) {
                docRef.current = patched;
                setDoc(patched);
              }
            }
          }
          recordConfirmedServerDoc(savedDoc);

          if (res.conflicts.length > 0) {
            setConflicts(res.conflicts);
            setSaveState('conflict');
            showToast(
              `외부 편집 충돌 ${res.conflicts.length}건이 감지되어 덮어쓰기를 중단했습니다.`,
            );
            return false;
          }

          setConflicts([]);
          baseDocRef.current = savedDoc;
          savedRevRef.current = targetRev;

          if (docRevRef.current === targetRev) {
            setSaveState('saved');
            void refreshDiagnosis(toSave.workspace_dir, docRef.current ?? savedDoc, queuedGen);
            onAfterSaveRef.current?.(toSave.workspace_dir);
            return true;
          }

          setSaveState('dirty');
          if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
          saveTimerRef.current = window.setTimeout(() => {
            saveTimerRef.current = null;
            void flushSave(false);
          }, 250);
          return true;
        } catch (err) {
          if (sessionGenRef.current === queuedGen) {
            setSaveState(conflictsRef.current.length > 0 ? 'conflict' : 'dirty');
            showNotice(err instanceof Error ? err.message : String(err), true);
          }
          return false;
        }
      };

      const nextPromise = saveChainRef.current.then(run, run);
      saveChainRef.current = nextPromise;
      return nextPromise;
    },
    [refreshDiagnosis, showNotice, showToast],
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

  const openWorkspaceDir = useCallback(
    async (dir: string): Promise<boolean> => {
      if (docRef.current && conflictsRef.current.length > 0) {
        showNotice('미해결 편집 충돌이 있습니다. 충돌을 해결한 뒤 다른 공방을 열어 주세요.', true);
        return false;
      }
      if (docRef.current && docRevRef.current !== savedRevRef.current) {
        const saved = await flushSave(false);
        if (!saved) {
          showNotice('미저장 변경을 저장하지 못해 공방 전환을 중단했습니다.', true);
          return false;
        }
      }
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const prevDir = docRef.current?.workspace_dir;
      const gen = sessionGenRef.current + 1;
      sessionGenRef.current = gen;
      setBusy(true);
      clearError();
      try {
        if (prevDir && !sameWorkspaceDir(prevDir, dir)) {
          await closeWorkspaceSession(prevDir).catch(() => {});
        }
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
    [clearError, flushSave, pushRecent, refreshDiagnosis, showNotice],
  );

  const closeWorkspace = useCallback(async (): Promise<boolean> => {
    if (docRef.current && conflictsRef.current.length > 0) {
      showNotice('미해결 편집 충돌이 있습니다. 충돌을 해결한 뒤 공방을 닫아 주세요.', true);
      return false;
    }
    if (docRef.current && docRevRef.current !== savedRevRef.current) {
      const saved = await flushSave(false);
      if (!saved) {
        showNotice('미저장 변경을 저장하지 못해 공방 닫기를 중단했습니다.', true);
        return false;
      }
    }
    sessionGenRef.current += 1;
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const prevDir = docRef.current?.workspace_dir;
    if (prevDir) {
      void closeWorkspaceSession(prevDir).catch(() => {});
    } else {
      recordConfirmedServerDoc(null, prevDir);
    }
    docRef.current = null;
    baseDocRef.current = null;
    savedRevRef.current = docRevRef.current;
    setConflicts([]);
    setDoc(null);
    setDiagnosis(null);
    setSaveState('saved');
    onWorkspaceClosedRef.current?.();
    return true;
  }, [flushSave, showNotice]);

  const applyBackendDocument = useCallback(
    (diskDoc: WorkspaceDocument, toastOnExternal = false): boolean => {
      const gen = sessionGenRef.current;
      const current = docRef.current;
      recordConfirmedServerDoc(diskDoc);
      if (!current || !sameWorkspaceDir(current.workspace_dir, diskDoc.workspace_dir)) {
        baseDocRef.current = diskDoc;
        docRef.current = diskDoc;
        docRevRef.current += 1;
        savedRevRef.current = docRevRef.current;
        setDoc(diskDoc);
        void refreshDiagnosis(diskDoc.workspace_dir, diskDoc, gen);
        return false;
      }
      const res = mergeExternalWorkspace(baseDocRef.current, current, diskDoc);
      if (res.conflicts.length === 0) {
        baseDocRef.current = diskDoc;
      }
      docRef.current = res.merged;
      if (docRevRef.current !== savedRevRef.current && res.updatedLabels.length > 0) {
        docRevRef.current += 1;
      }
      setDoc(res.merged);
      void refreshDiagnosis(diskDoc.workspace_dir, res.merged, gen);
      if (res.conflicts.length > 0) {
        if (saveTimerRef.current !== null) {
          window.clearTimeout(saveTimerRef.current);
          saveTimerRef.current = null;
        }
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
    [refreshDiagnosis, showToast],
  );

  const reloadWorkspaceFromDisk = useCallback(
    async (changedPaths?: string[]) => {
      const gen = sessionGenRef.current;
      const current = docRef.current;
      if (!current) return;
      const dirtyPaths = computeDirtyPaths(baseDocRef.current, current);
      const fresh = await reloadWorkspacePaths(
        current.workspace_dir,
        changedPaths ?? [],
        undefined,
        dirtyPaths,
      );
      if (sessionGenRef.current !== gen) return;
      const hasConflicts = applyBackendDocument(fresh, false);
      if (hasConflicts) {
        void flushSave(false);
      }
    },
    [applyBackendDocument, flushSave],
  );

  const syncBackendDocument = useCallback(
    async (nextDoc?: WorkspaceDocument) => {
      if (nextDoc) {
        applyBackendDocument(nextDoc, false);
      } else {
        await reloadWorkspaceFromDisk();
      }
    },
    [applyBackendDocument, reloadWorkspaceFromDisk],
  );

  const resolveKeepOurs = useCallback(
    async (paths: string[]) => {
      if (!docRef.current || paths.length === 0) return;
      setBusy(true);
      try {
        const ok = await flushSave(true, paths);
        if (ok) {
          showToast(`선택한 충돌 ${paths.length}건을 내 편집으로 저장했습니다.`);
        }
      } finally {
        setBusy(false);
      }
    },
    [flushSave, showToast],
  );

  const resolveAcceptDisk = useCallback(
    async (paths: string[]) => {
      const current = docRef.current;
      if (!current || paths.length === 0) return;
      const gen = sessionGenRef.current;
      setBusy(true);
      try {
        const accepted = new Set(paths.map((p) => p.replace(/\\/g, '/').replace(/^\/+/, '')));
        const remainingDirty = computeDirtyPaths(baseDocRef.current, current).filter(
          (p) => !accepted.has(p),
        );
        const fresh = await reloadWorkspacePaths(
          current.workspace_dir,
          paths,
          paths,
          remainingDirty,
        );
        if (sessionGenRef.current !== gen) return;
        const remaining = conflictsRef.current.filter((c) => !accepted.has(c.path));
        const merged = mergeAcceptedDiskPaths(current, fresh, paths);
        const nextBase = baseDocRef.current
          ? mergeAcceptedDiskPaths(baseDocRef.current, fresh, paths)
          : fresh;
        baseDocRef.current = nextBase;
        docRef.current = merged;
        recordConfirmedServerDoc(fresh);
        const stillDirty = computeDirtyPaths(nextBase, merged).length > 0;
        if (remaining.length > 0) {
          setSaveState('conflict');
        } else if (stillDirty) {
          docRevRef.current += 1;
          setSaveState('dirty');
        } else {
          docRevRef.current += 1;
          savedRevRef.current = docRevRef.current;
          setSaveState('saved');
        }
        setConflicts(remaining);
        setDoc(merged);
        void refreshDiagnosis(merged.workspace_dir, merged, gen);
        showToast(`선택한 충돌 ${paths.length}건에 디스크 버전을 채택했습니다.`);
        if (remaining.length === 0 && stillDirty) {
          void flushSave(false);
        }
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    },
    [flushSave, refreshDiagnosis, showNotice, showToast],
  );

  useEffect(() => {
    let active = true;
    let cleanup: (() => void) | null = null;
    void subscribeExternalChanges((changedDir, changedPaths) => {
      if (!active || !docRef.current) return;
      if (!sameWorkspaceDir(docRef.current.workspace_dir, changedDir)) return;
      const gen = sessionGenRef.current;
      const runReload = async (): Promise<boolean> => {
        if (!active || sessionGenRef.current !== gen || !docRef.current) return true;
        const current = docRef.current;
        if (!sameWorkspaceDir(current.workspace_dir, changedDir)) return true;
        const dirtyPaths = computeDirtyPaths(baseDocRef.current, current);
        try {
          const diskDoc = await reloadWorkspacePaths(
            current.workspace_dir,
            changedPaths ?? [],
            undefined,
            dirtyPaths,
          );
          if (!active || sessionGenRef.current !== gen || !docRef.current) return true;
          const hasConflicts = applyBackendDocument(diskDoc, true);
          if (hasConflicts) {
            void flushSave(false);
          }
        } catch {
          // ignore transient reload errors from external writes
        }
        return true;
      };
      const nextPromise = saveChainRef.current.then(runReload, runReload);
      saveChainRef.current = nextPromise;
    }).then((fn) => {
      if (!active) {
        fn();
      } else {
        cleanup = fn;
      }
    });
    return () => {
      active = false;
      cleanup?.();
    };
  }, [applyBackendDocument, flushSave]);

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
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      if (conflictsRef.current.length === 0) {
        saveTimerRef.current = window.setTimeout(() => {
          saveTimerRef.current = null;
          void flushSave(false);
        }, 650);
      }
    },
    [flushSave],
  );

  const handleUnpack = useCallback(
    async (sourcePath: string, targetDir: string) => {
      setBusy(true);
      clearError();
      try {
        const res = await unpackArchive(sourcePath, targetDir);
        await openWorkspaceDir(targetDir);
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
        await openWorkspaceDir(workspaceDir);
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
