import { useCallback, useEffect, useRef, useState } from 'react';
import {
  diagnoseWorkspace,
  initWorkspace,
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
  const [saveState, setSaveState] = useState<'saved' | 'saving' | 'dirty'>('saved');
  const [busy, setBusy] = useState(false);
  const [recent, setRecent] = useState<RecentWorkspace[]>(readRecent);
  const [packPath, setPackPath] = useState('');

  const saveTimerRef = useRef<number | null>(null);
  const docRef = useRef<WorkspaceDocument | null>(null);
  const baseDocRef = useRef<WorkspaceDocument | null>(null);
  const onWorkspaceOpenedRef = useRef(onWorkspaceOpened);
  const onWorkspaceClosedRef = useRef(onWorkspaceClosed);
  const onAfterSaveRef = useRef(onAfterSave);

  docRef.current = doc;
  onWorkspaceOpenedRef.current = onWorkspaceOpened;
  onWorkspaceClosedRef.current = onWorkspaceClosed;
  onAfterSaveRef.current = onAfterSave;

  const refreshDiagnosis = useCallback(async (dir: string, inMemoryDoc?: WorkspaceDocument) => {
    try {
      const report = await diagnoseWorkspace(dir, inMemoryDoc);
      setDiagnosis(report);
    } catch {
      // ignore background diagnosis errors
    }
  }, []);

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
      setBusy(true);
      clearError();
      try {
        const loaded = await loadWorkspace(dir);
        baseDocRef.current = loaded;
        setDoc(loaded);
        setSaveState('saved');
        setPackPath(`${loaded.workspace_dir}\\${loaded.manifest.name || 'output'}.${loaded.kind}`);
        pushRecent(loaded);
        onWorkspaceOpenedRef.current?.(loaded);
        void refreshDiagnosis(loaded.workspace_dir, loaded);
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    },
    [clearError, pushRecent, refreshDiagnosis, showNotice],
  );

  const closeWorkspace = useCallback(() => {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    setDoc(null);
    baseDocRef.current = null;
    setDiagnosis(null);
    setSaveState('saved');
    onWorkspaceClosedRef.current?.();
  }, []);

  const applyBackendDocument = useCallback(
    (diskDoc: WorkspaceDocument, toastOnExternal = false) => {
      const current = docRef.current;
      if (!current || current.workspace_dir !== diskDoc.workspace_dir) {
        baseDocRef.current = diskDoc;
        setDoc(diskDoc);
        void refreshDiagnosis(diskDoc.workspace_dir, diskDoc);
        return;
      }
      const res = mergeExternalWorkspace(baseDocRef.current, current, diskDoc);
      baseDocRef.current = diskDoc;
      setDoc(res.merged);
      void refreshDiagnosis(diskDoc.workspace_dir, res.merged);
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
    const current = docRef.current;
    if (!current) return;
    const fresh = await loadWorkspace(current.workspace_dir);
    applyBackendDocument(fresh, false);
  }, [applyBackendDocument]);

  // 3-way external hot-merge: never clobber user typing, immediately adopt agent edits on other files
  useEffect(() => {
    let active = true;
    let cleanup = () => {};
    subscribeExternalChanges((changedDir) => {
      if (!active || !docRef.current) return;
      if (docRef.current.workspace_dir !== changedDir) return;
      void loadWorkspace(changedDir)
        .then((diskDoc) => {
          if (!active || !docRef.current) return;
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

  const flushSave = useCallback(
    async (targetDoc?: WorkspaceDocument) => {
      const toSave = targetDoc ?? docRef.current;
      if (!toSave) return;
      if (saveTimerRef.current !== null) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      setSaveState('saving');
      try {
        const res = await saveWorkspace(toSave.workspace_dir, toSave);
        const savedDoc = res.document ?? toSave;
        baseDocRef.current = savedDoc;
        if (res.document) {
          const resolved = res.document;
          setDoc((curr) => {
            if (!curr || curr.workspace_dir !== resolved.workspace_dir) return curr;
            const patchPaths = <T extends { id?: string; file_path: string }>(
              curArr: T[],
              resArr: T[],
            ) => {
              const byId = new Map<string, string>();
              for (const item of resArr) {
                if (item.id && item.file_path) byId.set(item.id, item.file_path);
              }
              let changed = false;
              const next = curArr.map((item) => {
                const resolvedPath = item.id ? byId.get(item.id) : undefined;
                if (!item.file_path && resolvedPath) {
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
          });
        }
        setSaveState('saved');
        void refreshDiagnosis(toSave.workspace_dir, savedDoc);
        onAfterSaveRef.current?.(toSave.workspace_dir);
      } catch (err) {
        setSaveState('dirty');
        showNotice(err instanceof Error ? err.message : String(err), true);
      }
    },
    [refreshDiagnosis, showNotice],
  );

  const mutateDoc = useCallback(
    (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => {
      setDoc((prev) => {
        if (!prev) return prev;
        const next = updater(prev);
        setSaveState('dirty');
        if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = window.setTimeout(() => {
          void flushSave(next);
        }, 650);
        return next;
      });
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
      if (saveState !== 'saved') {
        await flushSave(current);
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
  }, [flushSave, packPath, saveState, showNotice, showToast]);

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
    removeRecent,
    mutateDoc,
    flushSave,
    handleUnpack,
    handleCreate,
    runPack,
  };
}
