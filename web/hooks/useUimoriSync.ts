import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { getUimoriLink, previewPushToUimori, pullFromUimori, pushToUimori } from '../lib/api';
import type {
  UimoriConfig,
  UimoriLibraryItem,
  UimoriLinkState,
  UimoriPushOptions,
  UimoriPushPreview,
  UimoriPushResult,
  WorkspaceDocument,
} from '../lib/types';
import { liveLinkBlockReason } from '../lib/uimori';

const UIMORI_KEY = 'uifumi.uimori.v1';

function hasStoredUimoriConfig(): boolean {
  try {
    return Boolean(localStorage.getItem(UIMORI_KEY));
  } catch {
    return false;
  }
}

function readUimoriConfig(): UimoriConfig {
  try {
    const raw = localStorage.getItem(UIMORI_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<UimoriConfig>;
      return {
        url: parsed.url || 'http://127.0.0.1:4310',
        accessToken: parsed.accessToken || '',
        createChat: parsed.createChat ?? true,
      };
    }
  } catch {
    // ignore storage errors
  }
  return { url: 'http://127.0.0.1:4310', accessToken: '', createChat: true };
}

function writeUimoriConfig(cfg: UimoriConfig) {
  try {
    localStorage.setItem(UIMORI_KEY, JSON.stringify(cfg));
  } catch {
    // ignore storage quota errors
  }
}

interface UseUimoriSyncOptions {
  showToast: (text: string) => void;
  showNotice: (text: string, isError?: boolean) => void;
  clearError: () => void;
  setBusy: (busy: boolean) => void;
}

export function useUimoriSync({
  showToast,
  showNotice,
  clearError,
  setBusy,
}: UseUimoriSyncOptions) {
  const [uimoriModalOpen, setUimoriModalOpen] = useState(false);
  const [uimoriConfig, setUimoriConfig] = useState<UimoriConfig>(readUimoriConfig);
  const [uimoriLink, setUimoriLink] = useState<UimoriLinkState | null>(null);
  const [pushNotice, setPushNotice] = useState<UimoriPushResult | null>(null);
  const [liveLinkEnabled, setLiveLinkState] = useState(false);
  const [pushingUimori, setPushingUimori] = useState(false);

  const liveSyncTimerRef = useRef<number | null>(null);
  const pendingLivePushRef = useRef<(() => void) | null>(null);
  const linkGenRef = useRef(0);
  const linkReadRef = useRef(0);
  const pushingRef = useRef(false);
  const liveFailuresRef = useRef(0);
  const liveLinkRef = useRef(liveLinkEnabled);
  const uimoriConfigRef = useRef(uimoriConfig);
  const uimoriLinkRef = useRef(uimoriLink);

  uimoriConfigRef.current = uimoriConfig;
  uimoriLinkRef.current = uimoriLink;

  const cancelLivePush = useCallback(() => {
    pendingLivePushRef.current = null;
    if (liveSyncTimerRef.current === null) return;
    window.clearTimeout(liveSyncTimerRef.current);
    liveSyncTimerRef.current = null;
  }, []);

  const finishPush = useCallback(() => {
    pushingRef.current = false;
    setPushingUimori(false);
    const next = pendingLivePushRef.current;
    pendingLivePushRef.current = null;
    next?.();
  }, []);

  const setLiveLinkEnabled = useCallback(
    (enabled: boolean) => {
      if (enabled && liveLinkBlockReason(uimoriLinkRef.current?.persona_sync)) return;
      if (!enabled) cancelLivePush();
      liveFailuresRef.current = 0;
      liveLinkRef.current = enabled;
      setLiveLinkState(enabled);
    },
    [cancelLivePush],
  );

  useEffect(() => {
    return () => {
      linkGenRef.current += 1;
      cancelLivePush();
    };
  }, [cancelLivePush]);

  const saveUimoriConfig = useCallback((next: UimoriConfig) => {
    setUimoriConfig(next);
    writeUimoriConfig(next);
  }, []);

  const applyEnvDefaultUrl = useCallback((defaultUrl?: string) => {
    const trimmed = defaultUrl?.trim();
    if (!trimmed || hasStoredUimoriConfig()) return;
    setUimoriConfig((prev) =>
      prev.url === 'http://127.0.0.1:4310' && prev.url !== trimmed
        ? { ...prev, url: trimmed }
        : prev,
    );
  }, []);

  const readLink = useCallback(
    (workspaceDir: string) => {
      // A delayed read from opening the workspace must not replace a newer registration.
      const gen = linkGenRef.current;
      const read = ++linkReadRef.current;
      const current = () => linkGenRef.current === gen && linkReadRef.current === read;
      void getUimoriLink(workspaceDir)
        .then((link) => {
          if (!current()) return;
          if (liveLinkBlockReason(link?.persona_sync)) setLiveLinkEnabled(false);
          if (link?.persona_sync === 'native') {
            setPushNotice((notice) =>
              notice?.target_id === link.target_id && notice.persona_sync === 'unknown'
                ? null
                : notice,
            );
          }
          setUimoriLink(link);
        })
        .catch(() => {
          if (current()) setUimoriLink(null);
        });
    },
    [setLiveLinkEnabled],
  );

  const refreshUimoriLink = useCallback(
    (workspaceDir: string) => {
      linkGenRef.current += 1;
      liveFailuresRef.current = 0;
      readLink(workspaceDir);
    },
    [readLink],
  );

  const resetUimoriLink = useCallback(() => {
    linkGenRef.current += 1;
    setUimoriLink(null);
    setPushNotice(null);
    setLiveLinkEnabled(false);
  }, [setLiveLinkEnabled]);

  const recordPush = useCallback(
    (workspaceDir: string, res: UimoriPushResult, live: boolean) => {
      liveFailuresRef.current = 0;
      // Cancel queued saves before finishPush can start them, even if reading the link takes time.
      if (liveLinkBlockReason(res.persona_sync)) setLiveLinkEnabled(false);
      readLink(workspaceDir);
      if (res.warnings?.length || res.unsupported_findings?.length) {
        setPushNotice(res);
        return;
      }
      if (live) {
        showToast(`Live Link 동기화 완료 (${res.title}${res.revision ? ` r${res.revision}` : ''})`);
        return;
      }
      setPushNotice(null);
      const modeLabel = res.synced_in_place
        ? `인플레이스 갱신 r${res.revision ?? ''}`
        : res.persona_sync === 'risu'
          ? 'Risu 페르소나 · 계속 동기화 가능'
          : `${(res.byte_size / 1024).toFixed(1)} KB`;
      showToast(`Uimori 서재에 '${res.title}'을(를) 반영했습니다 (${modeLabel}).`);
    },
    [readLink, setLiveLinkEnabled, showToast],
  );

  const scheduleLiveLinkSync = useCallback(
    (workspaceDir: string) => {
      if (!liveLinkRef.current || !uimoriLinkRef.current) return;
      const gen = linkGenRef.current;
      cancelLivePush();
      const pushLatest = () => {
        liveSyncTimerRef.current = null;
        if (!liveLinkRef.current || linkGenRef.current !== gen || !uimoriLinkRef.current) return;
        if (pushingRef.current) {
          pendingLivePushRef.current = pushLatest;
          return;
        }
        const cfg = uimoriConfigRef.current;
        if (
          cfg.url.trim().replace(/\/+$/, '') !==
          uimoriLinkRef.current.base_url.trim().replace(/\/+$/, '')
        ) {
          setLiveLinkEnabled(false);
          showNotice(
            '연결된 서재와 설정한 서버 주소가 달라 Live Link를 중지했습니다. Uimori 연결 설정을 확인해 주세요.',
            true,
          );
          return;
        }
        pushingRef.current = true;
        setPushingUimori(true);
        void pushToUimori(workspaceDir, {
          base_url: cfg.url,
          access_token: cfg.accessToken || undefined,
          create_chat: false,
        })
          .then((res) => {
            if (linkGenRef.current !== gen) return;
            recordPush(workspaceDir, res, true);
          })
          .catch((err) => {
            if (linkGenRef.current !== gen) return;
            liveFailuresRef.current += 1;
            const msg = err instanceof Error ? err.message : String(err);
            if (liveFailuresRef.current >= 3) {
              showNotice(
                `Live Link 연속 ${liveFailuresRef.current}회 실패로 자동 동기화를 일시 중지했습니다: ${msg}`,
                true,
              );
              setLiveLinkEnabled(false);
            } else {
              showNotice(`Live Link 동기화 실패: ${msg}`, true);
            }
          })
          .finally(finishPush);
      };
      liveSyncTimerRef.current = window.setTimeout(pushLatest, 450);
    },
    [cancelLivePush, finishPush, recordPush, setLiveLinkEnabled, showNotice],
  );

  const runPreviewPushToUimori = useCallback(
    async (
      current: WorkspaceDocument | null,
      flushSave: (force?: boolean) => Promise<boolean>,
      cfg: UimoriConfig = uimoriConfigRef.current,
      options?: UimoriPushOptions,
    ): Promise<UimoriPushPreview | null> => {
      if (!current) return null;
      const saved = await flushSave(false);
      if (!saved) {
        throw new Error(
          '미저장 변경 또는 외부 편집 충돌을 먼저 해결한 뒤 사전 점검을 실행해 주세요.',
        );
      }
      return previewPushToUimori(current.workspace_dir, {
        base_url: cfg.url,
        access_token: cfg.accessToken || undefined,
        create_chat: cfg.createChat,
        ...options,
      });
    },
    [],
  );

  const runPushToUimori = useCallback(
    async (
      current: WorkspaceDocument | null,
      flushSave: (force?: boolean) => Promise<boolean>,
      cfg: UimoriConfig = uimoriConfigRef.current,
      options?: UimoriPushOptions,
    ) => {
      if (!current || pushingRef.current) return;
      cancelLivePush();
      const gen = linkGenRef.current;
      pushingRef.current = true;
      setPushingUimori(true);
      clearError();
      try {
        const saved = await flushSave(false);
        if (!saved || linkGenRef.current !== gen) return;
        cancelLivePush();
        const res = await pushToUimori(current.workspace_dir, {
          base_url: cfg.url,
          access_token: cfg.accessToken || undefined,
          create_chat: cfg.createChat,
          ...options,
        });
        if (linkGenRef.current !== gen) return;
        recordPush(current.workspace_dir, res, false);
        setUimoriModalOpen(false);
      } catch (err) {
        if (linkGenRef.current !== gen) return;
        if (uimoriLinkRef.current?.persona_sync === 'unknown') readLink(current.workspace_dir);
        const msg = err instanceof Error ? err.message : String(err);
        showNotice(msg, true);
        if (msg.includes('401') || msg.includes('토큰') || msg.includes('연결하지 못했습니다')) {
          setUimoriModalOpen(true);
        }
      } finally {
        finishPush();
      }
    },
    [cancelLivePush, clearError, finishPush, readLink, recordPush, showNotice],
  );

  const handlePullFromUimori = useCallback(
    async (
      cfg: UimoriConfig,
      item: UimoriLibraryItem,
      targetDir: string,
      openWorkspaceDir: (dir: string) => Promise<boolean>,
    ) => {
      setBusy(true);
      clearError();
      try {
        saveUimoriConfig(cfg);
        const pulled = await pullFromUimori(
          {
            base_url: cfg.url,
            access_token: cfg.accessToken || undefined,
            resource_kind: item.resource_kind,
            target_id: item.id,
          },
          targetDir,
        );
        if (!(await openWorkspaceDir(targetDir))) return;
        showToast(
          `Uimori에서 '${pulled.title}'을(를) 가져와 연결했습니다 (r${pulled.revision ?? 1}).`,
        );
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    },
    [clearError, saveUimoriConfig, setBusy, showNotice, showToast],
  );

  const toggleLiveLink = useCallback(() => {
    if (liveLinkBlockReason(uimoriLinkRef.current?.persona_sync)) return;
    const next = !liveLinkRef.current;
    setLiveLinkEnabled(next);
    showToast(
      next
        ? 'Live Link 활성화: 저장 시 Uimori 서재에 즉시 인플레이스 반영됩니다.'
        : 'Live Link를 껐습니다.',
    );
  }, [setLiveLinkEnabled, showToast]);

  return useMemo(
    () => ({
      uimoriModalOpen,
      setUimoriModalOpen,
      uimoriConfig,
      saveUimoriConfig,
      applyEnvDefaultUrl,
      uimoriLink,
      pushNotice,
      setPushNotice,
      liveLinkEnabled,
      setLiveLinkEnabled,
      toggleLiveLink,
      pushingUimori,
      refreshUimoriLink,
      resetUimoriLink,
      scheduleLiveLinkSync,
      runPreviewPushToUimori,
      runPushToUimori,
      handlePullFromUimori,
    }),
    [
      uimoriModalOpen,
      uimoriConfig,
      saveUimoriConfig,
      applyEnvDefaultUrl,
      uimoriLink,
      pushNotice,
      liveLinkEnabled,
      setLiveLinkEnabled,
      toggleLiveLink,
      pushingUimori,
      refreshUimoriLink,
      resetUimoriLink,
      scheduleLiveLinkSync,
      runPreviewPushToUimori,
      runPushToUimori,
      handlePullFromUimori,
    ],
  );
}
