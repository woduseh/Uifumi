import { useCallback, useEffect, useRef, useState } from 'react';
import {
  diagnoseWorkspace,
  initWorkspace,
  isTauriRuntime,
  loadWorkspace,
  packWorkspace,
  saveWorkspace,
  subscribeExternalChanges,
  unpackArchive,
} from '../lib/api';
import { mergeExternalWorkspace } from '../lib/merge-doc';
import type {
  ArtifactKind,
  DiagnosisReport,
  RecentWorkspace,
  SaveState,
  WorkspaceDocument,
} from '../lib/types';

const RECENT_KEY = 'uifumi.recent.v1';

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

function patchResolvedPaths(
  curr: WorkspaceDocument,
  resolved: WorkspaceDocument,
): WorkspaceDocument {
  if (curr.workspace_dir !== resolved.workspace_dir) return curr;
  const patchPaths = <T extends { id?: string; file_path: string }>(curArr: T[], resArr: T[]) => {
    const byId = new Map<string, string>();
    for (const item of resArr) {
      if (item.id && item.file_path) byId.set(item.id, item.file_path);
    }
    let changed = false;
    const next = curArr.map((item) => {
      const resolvedPath = item.id ? byId.get(item.id) : undefined;
      if (resolvedPath && item.file_path !== resolvedPath) {
        changed = true;
        return { ...item, file_path: resolvedPath };
      }
      return item;
    });
    return changed ? next : curArr;
  };
  const greetings = patchPaths(curr.greetings, resolved.greetings);
  const lorebook = patchPaths(curr.lorebook, resolved.lorebook);
  const lua_triggers = patchPaths(curr.lua_triggers, resolved.lua_triggers);
  const regex_scripts = patchPaths(curr.regex_scripts, resolved.regex_scripts);
  const prompts = patchPaths(curr.prompts, resolved.prompts);
  if (
    greetings === curr.greetings &&
    lorebook === curr.lorebook &&
    lua_triggers === curr.lua_triggers &&
    regex_scripts === curr.regex_scripts &&
    prompts === curr.prompts
  ) {
    return curr;
  }
  return { ...curr, greetings, lorebook, lua_triggers, regex_scripts, prompts };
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
  const [busy, setBusy] = useState(false);
  const [recent, setRecent] = useState<RecentWorkspace[]>(readRecent);
  const [packPath, setPackPath] = useState('');

  const saveTimerRef = useRef<number | null>(null);
  const docRef = useRef<WorkspaceDocument | null>(null);
  const baseDocRef = useRef<WorkspaceDocument | null>(null);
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
    (force = false): Promise<boolean> => {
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
        if (!force && targetRev === savedRevRef.current) return true;

        setSaveState('saving');
        try {
          const res = await saveWorkspace(toSave.workspace_dir, toSave);
          if (
            sessionGenRef.current !== queuedGen ||
            docRef.current?.workspace_dir !== toSave.workspace_dir
          ) {
            return false;
          }

          const savedDoc = res.document ?? toSave;
          baseDocRef.current = savedDoc;
          savedRevRef.current = targetRev;

          if (res.document) {
            const resolved = res.document;
            const latest = docRef.current;
            if (latest) {
              const patched = patchResolvedPaths(latest, resolved);
              if (patched !== latest) {
                docRef.current = patched;
                setDoc(patched);
              }
            }
          }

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
            setSaveState('dirty');
            showNotice(err instanceof Error ? err.message : String(err), true);
          }
          return false;
        }
      };

      const nextPromise = saveChainRef.current.then(run, run);
      saveChainRef.current = nextPromise;
      return nextPromise;
    },
    [refreshDiagnosis, showNotice],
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
        docRevRef.current !== savedRevRef.current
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
            if (docRef.current && docRevRef.current !== savedRevRef.current) {
              event.preventDefault();
              closing = true;
              try {
                await flushSave(false);
              } finally {
                await win.destroy();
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
  }, [flushSave]);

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
    async (dir: string) => {
      if (docRef.current && docRevRef.current !== savedRevRef.current) {
        await flushSave(false);
      }
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const gen = sessionGenRef.current + 1;
      sessionGenRef.current = gen;
      setBusy(true);
      clearError();
      try {
        const loaded = await loadWorkspace(dir);
        if (sessionGenRef.current !== gen) return;
        baseDocRef.current = loaded;
        docRef.current = loaded;
        docRevRef.current += 1;
        savedRevRef.current = docRevRef.current;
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
      } catch (err) {
        if (sessionGenRef.current === gen) {
          showNotice(err instanceof Error ? err.message : String(err), true);
        }
      } finally {
        if (sessionGenRef.current === gen) {
          setBusy(false);
        }
      }
    },
    [clearError, flushSave, pushRecent, refreshDiagnosis, showNotice],
  );

  const closeWorkspace = useCallback(async () => {
    if (docRef.current && docRevRef.current !== savedRevRef.current) {
      await flushSave(false);
    }
    sessionGenRef.current += 1;
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    docRef.current = null;
    baseDocRef.current = null;
    savedRevRef.current = docRevRef.current;
    setDoc(null);
    setDiagnosis(null);
    setSaveState('saved');
    onWorkspaceClosedRef.current?.();
  }, [flushSave]);

  const applyBackendDocument = useCallback(
    (diskDoc: WorkspaceDocument, toastOnExternal = false) => {
      const gen = sessionGenRef.current;
      const current = docRef.current;
      if (!current || current.workspace_dir !== diskDoc.workspace_dir) {
        baseDocRef.current = diskDoc;
        docRef.current = diskDoc;
        docRevRef.current += 1;
        savedRevRef.current = docRevRef.current;
        setDoc(diskDoc);
        void refreshDiagnosis(diskDoc.workspace_dir, diskDoc, gen);
        return;
      }
      const res = mergeExternalWorkspace(baseDocRef.current, current, diskDoc);
      baseDocRef.current = diskDoc;
      docRef.current = res.merged;
      if (docRevRef.current !== savedRevRef.current && res.updatedLabels.length > 0) {
        docRevRef.current += 1;
      }
      setDoc(res.merged);
      void refreshDiagnosis(diskDoc.workspace_dir, res.merged, gen);
      if (toastOnExternal && (res.updatedLabels.length > 0 || res.conflicts.length > 0)) {
        if (res.conflicts.length > 0) {
          showToast(
            `외부 변경 병합 완료 (편집 중 충돌 유지: ${res.conflicts.slice(0, 2).join(', ')})`,
          );
        } else {
          showToast(`외부 변경사항을 실시간 반영했습니다 (${res.updatedLabels.join(', ')})`);
        }
      }
    },
    [refreshDiagnosis, showToast],
  );

  const reloadWorkspaceFromDisk = useCallback(async () => {
    const gen = sessionGenRef.current;
    const current = docRef.current;
    if (!current) return;
    const fresh = await loadWorkspace(current.workspace_dir);
    if (sessionGenRef.current !== gen) return;
    applyBackendDocument(fresh, false);
  }, [applyBackendDocument]);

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

  useEffect(() => {
    let active = true;
    let cleanup = () => {};
    subscribeExternalChanges((changedDir) => {
      if (!active || !docRef.current) return;
      if (docRef.current.workspace_dir !== changedDir) return;
      const gen = sessionGenRef.current;
      void loadWorkspace(changedDir)
        .then((diskDoc) => {
          if (!active || sessionGenRef.current !== gen || !docRef.current) return;
          applyBackendDocument(diskDoc, true);
        })
        .catch(() => {});
    }).then((fn) => {
      cleanup = fn;
    });
    return () => {
      active = false;
      cleanup();
    };
  }, [applyBackendDocument]);

  const mutateDoc = useCallback(
    (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => {
      const current = docRef.current;
      if (!current) return;
      const next = updater(current);
      if (next === current) return;
      docRef.current = next;
      docRevRef.current += 1;
      setDoc(next);
      setSaveState('dirty');
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = window.setTimeout(() => {
        saveTimerRef.current = null;
        void flushSave(false);
      }, 650);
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
    removeRecent,
    mutateDoc,
    flushSave,
    handleUnpack,
    handleCreate,
    runPack,
  };
}
