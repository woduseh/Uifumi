import { AlertTriangle, X } from 'lucide-react';
import {
  Suspense,
  lazy,
  startTransition,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { CommandPalette, type PaletteEntry } from './components/CommandPalette';
import { ConflictModal } from './components/ConflictModal';
import { EmptyWelcome } from './components/EmptyWelcome';
import { ErrorBoundary } from './components/ErrorBoundary';
import { PackModal } from './components/PackModal';
import { SectionRail } from './components/SectionRail';
import { StudioHeader } from './components/StudioHeader';
import { UimoriModal } from './components/UimoriModal';
import { UimoriPushNotice } from './components/UimoriPushNotice';
import { useItemSelection } from './hooks/useItemSelection';
import { useUimoriSync } from './hooks/useUimoriSync';
import { useWorkspaceSession } from './hooks/useWorkspaceSession';
import {
  consumePendingDeepLink,
  findLinkedWorkspace,
  getAppInfo,
  importAssetFiles,
  inspectDroppedPath,
  isTauriRuntime,
  openInOs,
  subscribeDeepLink,
  subscribeDragDrop,
} from './lib/api';
import { filterFindingsForFile } from './lib/cm-diagnostics';
import type {
  ArtifactKind,
  FocusRequest,
  InspectorTab,
  PreviewMode,
  StudioSection,
  ThemeMode,
  UimoriDeepLink,
} from './lib/types';

const CodeEditor = lazy(() =>
  import('./components/CodeEditor').then((m) => ({ default: m.CodeEditor })),
);
const OverviewEditor = lazy(() =>
  import('./components/OverviewEditor').then((m) => ({ default: m.OverviewEditor })),
);
const GreetingsStudio = lazy(() =>
  import('./components/GreetingsStudio').then((m) => ({ default: m.GreetingsStudio })),
);
const CharacterOnboardingStudio = lazy(() =>
  import('./components/CharacterOnboardingStudio').then((m) => ({
    default: m.CharacterOnboardingStudio,
  })),
);
const LorebookStudio = lazy(() =>
  import('./components/LorebookStudio').then((m) => ({ default: m.LorebookStudio })),
);
const ScriptsStudio = lazy(() =>
  import('./components/ScriptsStudio').then((m) => ({ default: m.ScriptsStudio })),
);
const AssetsStudio = lazy(() =>
  import('./components/AssetsStudio').then((m) => ({ default: m.AssetsStudio })),
);
const RisupStudio = lazy(() =>
  import('./components/RisupStudio').then((m) => ({ default: m.RisupStudio })),
);
const InspectorDock = lazy(() =>
  import('./components/InspectorDock').then((m) => ({ default: m.InspectorDock })),
);
const DiagnosticsWorkspace = lazy(() =>
  import('./components/DiagnosticsWorkspace').then((m) => ({ default: m.DiagnosticsWorkspace })),
);
const PreviewWorkspace = lazy(() =>
  import('./components/PreviewWorkspace').then((m) => ({ default: m.PreviewWorkspace })),
);
const DiffModal = lazy(() =>
  import('./components/DiffModal').then((m) => ({ default: m.DiffModal })),
);
const OnboardingView = lazy(() =>
  import('./components/OnboardingView').then((m) => ({ default: m.OnboardingView })),
);

const THEME_KEY = 'uifumi.theme.v1';
const ONBOARDED_KEY = 'uifumi.onboarded.v1';

function defaultSectionForKind(kind: ArtifactKind): StudioSection {
  if (kind === 'risup') return 'prompts';
  return 'overview';
}

export function App() {
  const [theme, setTheme] = useState<ThemeMode>(() => {
    const saved = localStorage.getItem(THEME_KEY);
    return saved === 'dark' ? 'dark' : 'light';
  });
  const [section, setSection] = useState<StudioSection>('overview');
  const [focusRequest, setFocusRequest] = useState<FocusRequest | null>(null);
  const [previewMode, setPreviewMode] = useState<PreviewMode>('closed');
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>('preview');
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [diffModalOpen, setDiffModalOpen] = useState(false);
  const [convertWebpOnImport, setConvertWebpOnImport] = useState(true);
  const [webpLossless, setWebpLossless] = useState(false);
  const [assetImportSubdir, setAssetImportSubdir] = useState('other');
  const [packModalOpen, setPackModalOpen] = useState(false);

  const [showFirstRunBanner, setShowFirstRunBanner] = useState(
    () => localStorage.getItem(ONBOARDED_KEY) !== '1',
  );
  const [appInfo, setAppInfo] = useState<{
    version: string;
    cli_path: string;
    home_dir: string;
    default_uimori_url?: string;
    has_env_uimori_token?: boolean;
  }>({
    version: '',
    cli_path: '',
    home_dir: '',
  });
  const [dragging, setDragging] = useState(false);
  const [prefillUnpack, setPrefillUnpack] = useState<{
    sourcePath: string;
    targetDir: string;
  } | null>(null);
  const [prefillPull, setPrefillPull] = useState<UimoriDeepLink | null>(null);

  const [toast, setToast] = useState<{ text: string; onUndo?: () => void } | null>(null);
  const [errorAlert, setErrorAlert] = useState<string | null>(null);

  const toastTimerRef = useRef<number | null>(null);
  const focusNonceRef = useRef(0);
  const sectionRef = useRef<StudioSection>(section);
  const convertWebpRef = useRef<boolean>(convertWebpOnImport);
  const webpLosslessRef = useRef<boolean>(webpLossless);
  const assetImportSubdirRef = useRef<string>(assetImportSubdir);
  const scheduleLiveLinkRef = useRef<(dir: string) => void>(() => {});
  const refreshUimoriLinkRef = useRef<(dir: string) => void>(() => {});
  const resetUimoriLinkRef = useRef<() => void>(() => {});

  sectionRef.current = section;
  convertWebpRef.current = convertWebpOnImport;
  webpLosslessRef.current = webpLossless;
  assetImportSubdirRef.current = assetImportSubdir;

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
    };
  }, []);

  const showToast = useCallback((text: string) => {
    setToast({ text });
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 3600);
  }, []);

  const showUndoToast = useCallback((text: string, onUndo: () => void) => {
    setToast({ text, onUndo });
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 6000);
  }, []);

  const showNotice = useCallback(
    (text: string, isError = false) => {
      if (isError) {
        setErrorAlert(text);
      } else {
        showToast(text);
      }
    },
    [showToast],
  );

  const clearError = useCallback(() => setErrorAlert(null), []);

  const session = useWorkspaceSession({
    showToast,
    showNotice,
    clearError,
    onWorkspaceOpened: (loaded) => {
      resetUimoriLinkRef.current();
      setOnboardingOpen(false);
      setDiagnosticsOpen(false);
      setPreviewMode('closed');
      selectGreeting();
      setFocusRequest(null);
      setSection(defaultSectionForKind(loaded.kind));
      refreshUimoriLinkRef.current(loaded.workspace_dir);
    },
    onWorkspaceClosed: () => {
      resetUimoriLinkRef.current();
      setToast(null);
      if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
      setPreviewMode('closed');
      selectGreeting();
      setFocusRequest(null);
      setDiagnosticsOpen(false);
      setOnboardingOpen(false);
    },
    onAfterSave: (dir) => {
      scheduleLiveLinkRef.current(dir);
    },
  });

  const uimori = useUimoriSync({
    showToast,
    showNotice,
    clearError,
    setBusy: session.setBusy,
  });

  scheduleLiveLinkRef.current = uimori.scheduleLiveLinkSync;
  refreshUimoriLinkRef.current = uimori.refreshUimoriLink;
  resetUimoriLinkRef.current = uimori.resetUimoriLink;

  const {
    doc,
    docRef,
    diagnosis,
    saveState,
    conflicts,
    conflictReview,
    closeConflictReview,
    busy,
    recent,
    packPath,
    setPackPath,
    refreshDiagnosis,
    openWorkspaceDir,
    closeWorkspace,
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
  } = session;

  const [activeGreetingIdx, selectGreeting, greetingKey] = useItemSelection(doc?.greetings ?? []);
  const setActiveGreetingIdx = useCallback(
    (idx: number) => selectGreeting(docRef.current?.greetings[idx]),
    [docRef, selectGreeting],
  );

  const pushUimoriRef = useRef(uimori.runPushToUimori);
  pushUimoriRef.current = uimori.runPushToUimori;
  const recentRef = useRef(recent);
  recentRef.current = recent;
  const homeDirRef = useRef(appInfo.home_dir);
  homeDirRef.current = appInfo.home_dir;

  const handleDeepLink = useCallback(
    async (link: UimoriDeepLink) => {
      const roots = recentRef.current.map((r) => r.workspace_dir);
      const home = homeDirRef.current;
      if (home) {
        const sep = home.includes('/') && !home.includes('\\') ? '/' : '\\';
        roots.push(`${home.replace(/[\\/]+$/, '')}${sep}uifumi-workspaces`);
      }
      try {
        const linkedDir = await findLinkedWorkspace(
          roots,
          link.base_url,
          link.resource_kind,
          link.target_id,
        );
        if (linkedDir) {
          if (!(await openWorkspaceDir(linkedDir))) return;
          showToast(`연결된 로컬 공방을 열었습니다: ${link.title || link.target_id}`);
          return;
        }
      } catch {
        // fall back to pull form prefill
      }
      if (!(await closeWorkspace())) return;
      setPrefillPull(link);
      showToast(`Uimori 항목 '${link.title || link.target_id}'을(를) 가져올 준비가 되었습니다.`);
    },
    [closeWorkspace, openWorkspaceDir, showToast],
  );

  useLayoutEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem(THEME_KEY, theme);
  }, [theme]);

  const applyEnvDefaultUrlRef = useRef(uimori.applyEnvDefaultUrl);
  applyEnvDefaultUrlRef.current = uimori.applyEnvDefaultUrl;

  useEffect(() => {
    void getAppInfo()
      .then((info) => {
        homeDirRef.current = info.home_dir;
        setAppInfo(info);
        applyEnvDefaultUrlRef.current(info.default_uimori_url);
        return consumePendingDeepLink();
      })
      .then((pending) => {
        if (pending) void handleDeepLink(pending);
      })
      .catch(() => {});
  }, [handleDeepLink]);

  useEffect(() => {
    let cancelled = false;
    let cleanup: (() => void) | null = null;
    void subscribeDeepLink((link) => {
      if (!cancelled) void handleDeepLink(link);
    }).then((fn) => {
      if (cancelled) {
        fn();
      } else {
        cleanup = fn;
      }
    });
    return () => {
      cancelled = true;
      cleanup?.();
    };
  }, [handleDeepLink]);

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const ws = params.get('workspace');
    if (ws) {
      void openWorkspaceDir(ws);
    }
    if (params.get('view') === 'onboarding') {
      setOnboardingOpen(true);
    }
  }, [openWorkspaceDir]);

  useEffect(() => {
    let cancelled = false;
    let cleanup: (() => void) | null = null;
    void subscribeDragDrop(
      (paths) => {
        if (cancelled || !paths.length) return;
        const currentDoc = docRef.current;
        void Promise.all(paths.map((p) => inspectDroppedPath(p)))
          .then(async (infos) => {
            if (cancelled) return;
            const first = infos[0];
            if (!first) return;

            const inAssets = sectionRef.current === 'assets';
            const allPureImages = infos.every((i) => i.kind === 'image');
            if (currentDoc && (inAssets || allPureImages)) {
              const imagePaths = infos
                .filter((i) => i.kind === 'image' || (inAssets && i.also_image))
                .map((i) => i.path);
              if (imagePaths.length > 0) {
                const saved = await flushSave(false);
                if (!saved) {
                  showNotice(
                    '미저장 변경 또는 외부 편집 충돌을 먼저 해결한 뒤 에셋을 입고해 주세요.',
                    true,
                  );
                  return;
                }
                const report = await importAssetFiles(
                  currentDoc.workspace_dir,
                  imagePaths,
                  convertWebpRef.current,
                  assetImportSubdirRef.current,
                  webpLosslessRef.current,
                );
                await syncBackendDocument(report.document);
                showToast(`에셋 ${report.imported.length}개를 공방에 입고했습니다.`);
                return;
              }
            }

            if (first.kind === 'workspace') {
              void openWorkspaceDir(first.path);
            } else if (first.kind === 'archive' && first.suggested_target_dir) {
              if (!(await closeWorkspace())) return;
              setPrefillUnpack({
                sourcePath: first.path,
                targetDir: first.suggested_target_dir,
              });
              showToast('아카이브가 준비되었습니다. 해체하고 열기를 눌러 진행하세요.');
            } else {
              showNotice('지원하지 않는 파일 또는 공방 폴더가 아닙니다.', true);
            }
          })
          .catch((err) => {
            if (!cancelled) {
              showNotice(err instanceof Error ? err.message : String(err), true);
            }
          });
      },
      (hovering) => {
        if (!cancelled) setDragging(hovering);
      },
    ).then((fn) => {
      if (cancelled) {
        fn();
      } else {
        cleanup = fn;
      }
    });
    return () => {
      cancelled = true;
      cleanup?.();
    };
  }, [
    closeWorkspace,
    docRef,
    flushSave,
    openWorkspaceDir,
    showNotice,
    showToast,
    syncBackendDocument,
  ]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!docRef.current) return;
      const key = e.key.toLowerCase();
      if (e.key === 'F5') {
        e.preventDefault();
        setDiagnosticsOpen(false);
        setOnboardingOpen(false);
        setPreviewMode((m) => (m === 'closed' ? 'fullscreen' : 'closed'));
      } else if (e.key === 'F6') {
        e.preventDefault();
        setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
        setDiagnosticsOpen((v) => !v);
      } else if ((e.ctrlKey || e.metaKey) && key === 'k') {
        e.preventDefault();
        setPaletteOpen((v) => !v);
      } else if ((e.ctrlKey || e.metaKey) && key === 's') {
        e.preventDefault();
        void flushSave(true).then((ok) => {
          if (ok) showToast('변경사항을 저장했습니다.');
        });
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && key === 'e') {
        e.preventDefault();
        void pushUimoriRef.current(docRef.current, flushSave);
      } else if ((e.ctrlKey || e.metaKey) && key === 'e') {
        e.preventDefault();
        setPackModalOpen(true);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [docRef, flushSave, showToast]);

  const handlePackSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const ok = await runPack();
    if (ok) setPackModalOpen(false);
  };

  const emitFocusFile = useCallback((file: string, line?: number) => {
    focusNonceRef.current += 1;
    setFocusRequest({ file, line, nonce: focusNonceRef.current });
  }, []);

  const handleJumpFile = useCallback(
    (file: string, line?: number) => {
      startTransition(() => {
        setDiagnosticsOpen(false);
        setOnboardingOpen(false);
        setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
        emitFocusFile(file, line);
        if (file.startsWith('lorebook/')) setSection('lorebook');
        else if (file === 'first-message.md') {
          selectGreeting();
          setSection('greetings');
        } else if (file.startsWith('greetings/')) {
          selectGreeting(docRef.current?.greetings.find((g) => g.file_path === file));
          setSection('greetings');
        } else if (file.startsWith('onboarding/')) setSection('onboarding');
        else if (file.startsWith('scripts/')) setSection('scripts');
        else if (file.startsWith('styles/')) setSection('styles');
        else if (file.startsWith('assets/')) setSection('assets');
        else if (file.startsWith('prompts/')) setSection('prompts');
        else if (file === 'toggles.txt') setSection('toggles');
        else if (file === 'variables.txt' && docRef.current?.kind === 'risup') {
          setSection('toggles');
        } else setSection('overview');
      });
    },
    [docRef, emitFocusFile, selectGreeting],
  );

  const handleSelectPalette = useCallback(
    (entry: PaletteEntry) => {
      setDiagnosticsOpen(false);
      setOnboardingOpen(false);
      setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
      if (entry.section === 'greetings' && entry.file) {
        selectGreeting(docRef.current?.greetings.find((g) => g.file_path === entry.file));
      }
      setSection(entry.section);
      if (entry.file) emitFocusFile(entry.file);
    },
    [docRef, emitFocusFile, selectGreeting],
  );

  const dismissOnboarding = () => {
    localStorage.setItem(ONBOARDED_KEY, '1');
    setShowFirstRunBanner(false);
    setOnboardingOpen(false);
  };

  const tauriFrameless = isTauriRuntime();
  const previewButtonActive =
    previewMode === 'fullscreen' || (previewMode === 'dock' && inspectorTab === 'preview');
  const diagnosticsButtonActive =
    diagnosticsOpen || (previewMode === 'dock' && inspectorTab === 'diagnostics');

  const previewModeRef = useRef(previewMode);
  const inspectorTabRef = useRef(inspectorTab);
  const diagnosticsOpenRef = useRef(diagnosticsOpen);
  const uimoriConfigRef = useRef(uimori.uimoriConfig);
  const setUimoriModalOpenRef = useRef(uimori.setUimoriModalOpen);
  previewModeRef.current = previewMode;
  inspectorTabRef.current = inspectorTab;
  diagnosticsOpenRef.current = diagnosticsOpen;
  uimoriConfigRef.current = uimori.uimoriConfig;
  setUimoriModalOpenRef.current = uimori.setUimoriModalOpen;

  const handleGoHome = useCallback(() => {
    void closeWorkspace();
  }, [closeWorkspace]);

  const handleRenameWork = useCallback(
    (name: string) => {
      mutateDoc((p) => ({ ...p, manifest: { ...p.manifest, name } }));
    },
    [mutateDoc],
  );

  const handleTogglePreview = useCallback(() => {
    startTransition(() => {
      setOnboardingOpen(false);
      setDiagnosticsOpen(false);
      if (previewModeRef.current === 'fullscreen') {
        setPreviewMode('closed');
      } else if (previewModeRef.current === 'dock' && inspectorTabRef.current === 'preview') {
        setPreviewMode('closed');
      } else {
        setInspectorTab('preview');
        setPreviewMode('dock');
      }
    });
  }, []);

  const handleToggleDiagnostics = useCallback(() => {
    startTransition(() => {
      setOnboardingOpen(false);
      if (diagnosticsOpenRef.current) {
        setDiagnosticsOpen(false);
      } else if (previewModeRef.current === 'dock' && inspectorTabRef.current === 'diagnostics') {
        setPreviewMode('closed');
      } else {
        setInspectorTab('diagnostics');
        setPreviewMode('dock');
      }
    });
  }, []);

  const handleToggleOnboarding = useCallback(() => {
    startTransition(() => {
      setDiagnosticsOpen(false);
      setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
      setOnboardingOpen((v) => !v);
    });
  }, []);

  const handleOpenPalette = useCallback(() => setPaletteOpen(true), []);
  const handleOpenDiff = useCallback(() => setDiffModalOpen(true), []);
  const handleOpenPack = useCallback(() => setPackModalOpen(true), []);
  const handleToggleTheme = useCallback(
    () => setTheme((t) => (t === 'light' ? 'dark' : 'light')),
    [],
  );
  const handleOpenUimoriSettings = useCallback(() => {
    setUimoriModalOpenRef.current(true);
  }, []);
  const handlePushUimoriHeader = useCallback(() => {
    void pushUimoriRef.current(docRef.current, flushSave, uimoriConfigRef.current);
  }, [docRef, flushSave]);
  const handleOpenExternal = useCallback(
    (target: 'explorer' | 'terminal' | 'antigravity') => {
      const cur = docRef.current;
      if (cur) void openInOs(cur.workspace_dir, target);
    },
    [docRef],
  );
  const handleSelectSection = useCallback((next: StudioSection) => {
    startTransition(() => setSection(next));
  }, []);

  const lorebookEntryCount = useMemo(
    () => (doc ? doc.lorebook.filter((l) => l.mode !== 'folder').length : 0),
    [doc],
  );

  return (
    <div
      className={`uifumi-shell${dragging ? ' dragging' : ''}${tauriFrameless ? ' tauri-frameless' : ''}`}
    >
      <StudioHeader
        hasDoc={Boolean(doc)}
        docName={doc?.manifest.name ?? ''}
        docKind={doc?.kind ?? null}
        saveState={saveState}
        theme={theme}
        previewOpen={previewButtonActive}
        diagnosticsOpen={diagnosticsButtonActive}
        onboardingOpen={onboardingOpen}
        pushingUimori={uimori.pushingUimori}
        uimoriLink={uimori.uimoriLink}
        liveLinkEnabled={uimori.liveLinkEnabled}
        errorCount={diagnosis?.error_count ?? 0}
        warningCount={diagnosis?.warning_count ?? 0}
        onGoHome={handleGoHome}
        onRename={handleRenameWork}
        onTogglePreview={handleTogglePreview}
        onToggleDiagnostics={handleToggleDiagnostics}
        onToggleOnboarding={handleToggleOnboarding}
        onOpenPalette={handleOpenPalette}
        onOpenDiff={handleOpenDiff}
        onPushUimori={handlePushUimoriHeader}
        onToggleLiveLink={uimori.toggleLiveLink}
        onOpenUimoriSettings={handleOpenUimoriSettings}
        onPack={handleOpenPack}
        onToggleTheme={handleToggleTheme}
        onOpenExternal={handleOpenExternal}
      />

      {conflicts.length > 0 && (
        <div className="notice-bar conflict-banner" role="alert">
          <span className="conflict-banner-msg">
            <AlertTriangle size={15} aria-hidden="true" />
            <span>
              외부 편집 충돌 {conflicts.length}건 감지 — 디스크 보호를 위해 자동 덮어쓰기를
              중단했습니다 (
              {conflicts
                .slice(0, 2)
                .map((c) => c.path)
                .join(', ')}
              {conflicts.length > 2 ? ` 외 ${conflicts.length - 2}건` : ''})
            </span>
          </span>
          <div className="header-cluster">
            <button
              type="button"
              className="btn-primary btn-compact"
              onClick={() => void reviewConflicts()}
            >
              충돌 해결하기
            </button>
          </div>
        </div>
      )}

      {errorAlert && (
        <div className="notice-bar error" role="alert">
          <span>{errorAlert}</span>
          <button
            type="button"
            className="btn-ghost btn-compact"
            onClick={() => setErrorAlert(null)}
          >
            닫기
          </button>
        </div>
      )}

      {uimori.pushNotice && (
        <UimoriPushNotice result={uimori.pushNotice} onDismiss={() => uimori.setPushNotice(null)} />
      )}

      <ErrorBoundary
        resetKey={`${doc?.workspace_dir ?? 'welcome'}:${onboardingOpen}:${diagnosticsOpen}:${previewMode}`}
      >
        <Suspense fallback={<div className="empty-state">화면을 불러오는 중...</div>}>
          {onboardingOpen ? (
            <OnboardingView
              cliPath={appInfo.cli_path}
              homeDir={appInfo.home_dir}
              onClose={dismissOnboarding}
              onNotify={showToast}
            />
          ) : !doc ? (
            <EmptyWelcome
              recent={recent}
              homeDir={appInfo.home_dir}
              uimoriConfig={uimori.uimoriConfig}
              hasEnvUimoriToken={appInfo.has_env_uimori_token}
              showFirstRunBanner={showFirstRunBanner}
              prefillUnpack={prefillUnpack}
              prefillPull={prefillPull}
              busy={busy}
              onOpenFolder={(dir) => void openWorkspaceDir(dir)}
              onUnpackArchive={(s, t) => void handleUnpack(s, t)}
              onCreateWorkspace={(d, k, n) => void handleCreate(d, k, n)}
              onPullFromUimori={(cfg, item, dir) =>
                void uimori.handlePullFromUimori(cfg, item, dir, openWorkspaceDir)
              }
              onRemoveRecent={removeRecent}
              onOpenOnboarding={() => {
                localStorage.setItem(ONBOARDED_KEY, '1');
                setShowFirstRunBanner(false);
                setOnboardingOpen(true);
              }}
              onDismissFirstRun={() => {
                localStorage.setItem(ONBOARDED_KEY, '1');
                setShowFirstRunBanner(false);
              }}
            />
          ) : diagnosticsOpen ? (
            <DiagnosticsWorkspace
              doc={doc}
              diagnosis={diagnosis}
              onClose={() => setDiagnosticsOpen(false)}
              onSwitchToDock={() => {
                startTransition(() => {
                  setDiagnosticsOpen(false);
                  setInspectorTab('diagnostics');
                  setPreviewMode('dock');
                });
              }}
              onRefreshDiagnosis={() => void refreshDiagnosis(doc.workspace_dir, doc)}
              onFlushSave={() => flushSave(false)}
              onSyncDocument={syncBackendDocument}
              onNotify={showNotice}
              onJumpFile={handleJumpFile}
            />
          ) : previewMode === 'fullscreen' ? (
            <PreviewWorkspace
              doc={doc}
              diagnosis={diagnosis}
              theme={theme}
              greetingIndex={activeGreetingIdx}
              onChangeGreetingIndex={setActiveGreetingIdx}
              onEditGreeting={(idx) => {
                setActiveGreetingIdx(idx);
                setSection('greetings');
                setPreviewMode('closed');
              }}
              onSwitchToDock={() => {
                startTransition(() => {
                  setInspectorTab('preview');
                  setPreviewMode('dock');
                });
              }}
              onClose={() => setPreviewMode('closed')}
            />
          ) : (
            <div className="studio-body">
              <SectionRail
                kind={doc.kind}
                greetingsCount={doc.greetings.length}
                onboardingCount={
                  doc.onboarding && doc.onboarding.questions.length > 0
                    ? doc.onboarding.questions.length
                    : undefined
                }
                lorebookCount={lorebookEntryCount}
                scriptsCount={doc.lua_triggers.length + doc.regex_scripts.length}
                regexCount={doc.regex_scripts.length}
                assetsCount={doc.assets.length}
                promptsCount={doc.prompts.length}
                active={section}
                onSelect={handleSelectSection}
              />

              <main className="studio-canvas">
                <ErrorBoundary resetKey={`${doc.workspace_dir}:${section}`}>
                  <Suspense
                    fallback={<div className="empty-state">편집 화면을 불러오는 중...</div>}
                  >
                    {section === 'overview' && (
                      <OverviewEditor
                        doc={doc}
                        focusRequest={focusRequest}
                        findings={diagnosis?.findings}
                        onChange={mutateDoc}
                        varReferences={diagnosis?.var_references}
                        onJumpFile={handleJumpFile}
                      />
                    )}
                    {section === 'greetings' && (
                      <GreetingsStudio
                        doc={doc}
                        selectedIdx={activeGreetingIdx}
                        selectedKey={greetingKey}
                        focusRequest={focusRequest}
                        findings={diagnosis?.findings}
                        onSelect={selectGreeting}
                        onOpenFullscreenPreview={(idx) => {
                          setActiveGreetingIdx(idx);
                          setDiagnosticsOpen(false);
                          setPreviewMode('fullscreen');
                        }}
                        onChange={mutateDoc}
                        varReferences={diagnosis?.var_references}
                        onJumpFile={handleJumpFile}
                        onNotifyUndo={showUndoToast}
                      />
                    )}
                    {section === 'onboarding' && (
                      <CharacterOnboardingStudio
                        doc={doc}
                        focusRequest={focusRequest}
                        findings={diagnosis?.findings}
                        onChange={mutateDoc}
                        varReferences={diagnosis?.var_references}
                        onJumpFile={handleJumpFile}
                        onNotifyUndo={showUndoToast}
                      />
                    )}
                    {section === 'lorebook' && (
                      <LorebookStudio
                        doc={doc}
                        focusRequest={focusRequest}
                        findings={diagnosis?.findings}
                        onChange={mutateDoc}
                        varReferences={diagnosis?.var_references}
                        onJumpFile={handleJumpFile}
                        onNotifyUndo={showUndoToast}
                      />
                    )}
                    {section === 'scripts' && (
                      <ScriptsStudio
                        doc={doc}
                        focusRequest={focusRequest}
                        findings={diagnosis?.findings}
                        onChange={mutateDoc}
                        varReferences={diagnosis?.var_references}
                        onJumpFile={handleJumpFile}
                        onNotifyUndo={showUndoToast}
                      />
                    )}
                    {section === 'styles' && (
                      <div className="detail-pane">
                        <div className="detail-header">
                          <div className="detail-header-title">
                            <h2>배경 HTML 및 CSS</h2>
                            <span className="field-filename">styles/background.html</span>
                          </div>
                        </div>
                        <CodeEditor
                          docKey={`${doc.workspace_dir}:styles`}
                          value={doc.background_html}
                          onChange={(val) => mutateDoc((p) => ({ ...p, background_html: val }))}
                          language="html"
                          filePath="styles/background.html"
                          varReferences={diagnosis?.var_references}
                          diagnostics={filterFindingsForFile(
                            diagnosis?.findings,
                            'styles/background.html',
                          )}
                          focusLine={
                            focusRequest?.file === 'styles/background.html' && focusRequest.line
                              ? { line: focusRequest.line, nonce: focusRequest.nonce }
                              : null
                          }
                          onJumpFile={handleJumpFile}
                        />
                      </div>
                    )}
                    {section === 'assets' && (
                      <AssetsStudio
                        doc={doc}
                        convertWebpOnImport={convertWebpOnImport}
                        webpLossless={webpLossless}
                        importSubdir={assetImportSubdir}
                        onChangeConvertWebp={setConvertWebpOnImport}
                        onChangeWebpLossless={setWebpLossless}
                        onChangeImportSubdir={setAssetImportSubdir}
                        onFlushSave={() => flushSave(false)}
                        onSyncDocument={syncBackendDocument}
                        onNotify={showNotice}
                      />
                    )}
                    {(section === 'prompts' || section === 'toggles') && (
                      <RisupStudio
                        key={section}
                        doc={doc}
                        mode={section}
                        focusRequest={focusRequest}
                        findings={diagnosis?.findings}
                        onChange={mutateDoc}
                        varReferences={diagnosis?.var_references}
                        onJumpFile={handleJumpFile}
                        onNotifyUndo={showUndoToast}
                      />
                    )}
                  </Suspense>
                </ErrorBoundary>
              </main>

              {previewMode === 'dock' && (
                <Suspense fallback={null}>
                  <InspectorDock
                    doc={doc}
                    diagnosis={diagnosis}
                    theme={theme}
                    activeTab={inspectorTab}
                    greetingIndex={activeGreetingIdx}
                    onChangeTab={setInspectorTab}
                    onChangeGreetingIndex={setActiveGreetingIdx}
                    onRefreshDiagnosis={() => void refreshDiagnosis(doc.workspace_dir, doc)}
                    onJumpFile={handleJumpFile}
                    onExpandPreview={() => {
                      startTransition(() => {
                        setDiagnosticsOpen(false);
                        setPreviewMode('fullscreen');
                      });
                    }}
                    onExpandDiagnostics={() => {
                      startTransition(() => {
                        setPreviewMode('closed');
                        setDiagnosticsOpen(true);
                      });
                    }}
                    onClose={() => setPreviewMode('closed')}
                  />
                </Suspense>
              )}
            </div>
          )}

          {diffModalOpen && (
            <DiffModal
              defaultLeftPath={doc?.workspace_dir ?? ''}
              onClose={() => setDiffModalOpen(false)}
            />
          )}
        </Suspense>
      </ErrorBoundary>

      {paletteOpen && doc && (
        <CommandPalette
          doc={doc}
          onSelect={handleSelectPalette}
          onOpenDiagnostics={() => setDiagnosticsOpen(true)}
          onClose={() => setPaletteOpen(false)}
        />
      )}

      {uimori.uimoriModalOpen && (
        <UimoriModal
          config={uimori.uimoriConfig}
          link={uimori.uimoriLink}
          liveLinkEnabled={uimori.liveLinkEnabled}
          hasEnvToken={appInfo.has_env_uimori_token}
          busy={uimori.pushingUimori}
          hasWorkspace={Boolean(doc)}
          docKind={doc?.kind}
          onToggleLiveLink={uimori.setLiveLinkEnabled}
          onPreviewPush={(next, options) =>
            uimori.runPreviewPushToUimori(docRef.current, flushSave, next, options)
          }
          onSave={(next) => {
            uimori.saveUimoriConfig(next);
            showToast('Uimori 연결 설정을 저장했습니다.');
          }}
          onSaveAndPush={(next, options) => {
            uimori.saveUimoriConfig(next);
            void uimori.runPushToUimori(docRef.current, flushSave, next, options);
          }}
          onClose={() => uimori.setUimoriModalOpen(false)}
        />
      )}

      {packModalOpen && doc && (
        <PackModal
          doc={doc}
          packPath={packPath}
          busy={busy}
          onChangePackPath={setPackPath}
          onSubmit={handlePackSubmit}
          onClose={() => setPackModalOpen(false)}
        />
      )}

      {conflictReview && (
        <ConflictModal
          conflicts={conflictReview}
          busy={busy}
          onKeepOurs={resolveKeepOurs}
          onAcceptDisk={resolveAcceptDisk}
          onClose={closeConflictReview}
        />
      )}

      {toast && (
        <output className="toast-floating">
          <span>{toast.text}</span>
          {toast.onUndo && (
            <button
              type="button"
              className="btn-subtle btn-compact"
              onClick={() => {
                const undo = toast.onUndo;
                setToast(null);
                undo?.();
              }}
            >
              되돌리기
            </button>
          )}
          <button
            type="button"
            className="icon-mini"
            aria-label="알림 닫기"
            onClick={() => setToast(null)}
          >
            <X size={14} />
          </button>
        </output>
      )}
    </div>
  );
}
