import { X } from 'lucide-react';
import {
  Suspense,
  lazy,
  startTransition,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { CommandPalette, type PaletteEntry } from './components/CommandPalette';
import { EmptyWelcome } from './components/EmptyWelcome';
import { PackModal } from './components/PackModal';
import { SectionRail } from './components/SectionRail';
import { StudioHeader } from './components/StudioHeader';
import { UimoriModal } from './components/UimoriModal';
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
  const [activeGreetingIdx, setActiveGreetingIdx] = useState<number>(-1);
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [diffModalOpen, setDiffModalOpen] = useState(false);
  const [convertWebpOnImport, setConvertWebpOnImport] = useState(true);
  const [webpLossless, setWebpLossless] = useState(false);
  const [packModalOpen, setPackModalOpen] = useState(false);

  const [showFirstRunBanner, setShowFirstRunBanner] = useState(
    () => localStorage.getItem(ONBOARDED_KEY) !== '1',
  );
  const [appInfo, setAppInfo] = useState<{ version: string; cli_path: string; home_dir: string }>({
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

  const [toast, setToast] = useState<string | null>(null);
  const [errorAlert, setErrorAlert] = useState<string | null>(null);

  const toastTimerRef = useRef<number | null>(null);
  const focusNonceRef = useRef(0);
  const sectionRef = useRef<StudioSection>(section);
  const convertWebpRef = useRef<boolean>(convertWebpOnImport);
  const webpLosslessRef = useRef<boolean>(webpLossless);
  const scheduleLiveLinkRef = useRef<(dir: string) => void>(() => {});
  const refreshUimoriLinkRef = useRef<(dir: string) => void>(() => {});
  const resetUimoriLinkRef = useRef<() => void>(() => {});

  sectionRef.current = section;
  convertWebpRef.current = convertWebpOnImport;
  webpLosslessRef.current = webpLossless;

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
    };
  }, []);

  const showToast = useCallback((text: string) => {
    setToast(text);
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      setToast(null);
      toastTimerRef.current = null;
    }, 3600);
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
      setActiveGreetingIdx(-1);
      setFocusRequest(null);
      setSection(defaultSectionForKind(loaded.kind));
      refreshUimoriLinkRef.current(loaded.workspace_dir);
    },
    onWorkspaceClosed: () => {
      resetUimoriLinkRef.current();
      setPreviewMode('closed');
      setActiveGreetingIdx(-1);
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
    busy,
    recent,
    packPath,
    setPackPath,
    refreshDiagnosis,
    openWorkspaceDir,
    closeWorkspace,
    syncBackendDocument,
    removeRecent,
    mutateDoc,
    flushSave,
    handleUnpack,
    handleCreate,
    runPack,
  } = session;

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
          await openWorkspaceDir(linkedDir);
          showToast(`연결된 로컬 공방을 열었습니다: ${link.title || link.target_id}`);
          return;
        }
      } catch {
        // fall back to pull form prefill
      }
      await closeWorkspace();
      setPrefillPull(link);
      showToast(`Uimori 항목 '${link.title || link.target_id}'을(를) 가져올 준비가 되었습니다.`);
    },
    [closeWorkspace, openWorkspaceDir, showToast],
  );

  useLayoutEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem(THEME_KEY, theme);
  }, [theme]);

  useEffect(() => {
    void getAppInfo()
      .then((info) => {
        homeDirRef.current = info.home_dir;
        setAppInfo(info);
        return consumePendingDeepLink();
      })
      .then((pending) => {
        if (pending) void handleDeepLink(pending);
      })
      .catch(() => {});
  }, [handleDeepLink]);

  useEffect(() => {
    let cleanup = () => {};
    void subscribeDeepLink((link) => {
      void handleDeepLink(link);
    }).then((fn) => {
      cleanup = fn;
    });
    return () => cleanup();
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
    let cleanup = () => {};
    subscribeDragDrop(
      (paths) => {
        if (!paths.length) return;
        const currentDoc = docRef.current;
        void Promise.all(paths.map((p) => inspectDroppedPath(p)))
          .then(async (infos) => {
            const first = infos[0];
            if (!first) return;

            const allImages = infos.every((i) => i.kind === 'image' || i.also_image);
            if (currentDoc && (sectionRef.current === 'assets' || allImages)) {
              const imagePaths = infos
                .filter((i) => i.kind === 'image' || i.also_image)
                .map((i) => i.path);
              if (imagePaths.length > 0) {
                const report = await importAssetFiles(
                  currentDoc.workspace_dir,
                  imagePaths,
                  convertWebpRef.current,
                  'other',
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
              await closeWorkspace();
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
            showNotice(err instanceof Error ? err.message : String(err), true);
          });
      },
      (hovering) => setDragging(hovering),
    ).then((fn) => {
      cleanup = fn;
    });
    return () => cleanup();
  }, [closeWorkspace, docRef, openWorkspaceDir, showNotice, showToast, syncBackendDocument]);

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
          setActiveGreetingIdx(-1);
          setSection('greetings');
        } else if (file.startsWith('greetings/')) {
          const idx = docRef.current?.greetings.findIndex((g) => g.file_path === file) ?? -1;
          setActiveGreetingIdx(idx);
          setSection('greetings');
        } else if (file.startsWith('scripts/')) setSection('scripts');
        else if (file.startsWith('styles/')) setSection('styles');
        else if (file.startsWith('prompts/')) setSection('prompts');
        else if (file === 'toggles.txt') setSection('toggles');
        else setSection('overview');
      });
    },
    [docRef, emitFocusFile],
  );

  const handleSelectPalette = useCallback(
    (entry: PaletteEntry) => {
      setDiagnosticsOpen(false);
      setOnboardingOpen(false);
      setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
      if (entry.section === 'greetings' && entry.file) {
        if (entry.file === 'first-message.md') {
          setActiveGreetingIdx(-1);
        } else {
          const idx = docRef.current?.greetings.findIndex((g) => g.file_path === entry.file) ?? -1;
          setActiveGreetingIdx(idx);
        }
      }
      setSection(entry.section);
      if (entry.file) emitFocusFile(entry.file);
    },
    [docRef, emitFocusFile],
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

  return (
    <div
      className={`uifumi-shell${dragging ? ' dragging' : ''}${tauriFrameless ? ' tauri-frameless' : ''}`}
    >
      <StudioHeader
        doc={doc}
        saveState={saveState}
        theme={theme}
        previewOpen={previewButtonActive}
        diagnosticsOpen={diagnosticsButtonActive}
        onboardingOpen={onboardingOpen}
        pushingUimori={uimori.pushingUimori}
        uimoriLink={uimori.uimoriLink}
        liveLinkEnabled={uimori.liveLinkEnabled}
        diagnosis={diagnosis}
        onGoHome={() => void closeWorkspace()}
        onRename={(name) => mutateDoc((p) => ({ ...p, manifest: { ...p.manifest, name } }))}
        onTogglePreview={() => {
          startTransition(() => {
            setOnboardingOpen(false);
            setDiagnosticsOpen(false);
            if (previewMode === 'fullscreen') {
              setPreviewMode('closed');
            } else if (previewMode === 'dock' && inspectorTab === 'preview') {
              setPreviewMode('closed');
            } else {
              setInspectorTab('preview');
              setPreviewMode('dock');
            }
          });
        }}
        onToggleDiagnostics={() => {
          startTransition(() => {
            setOnboardingOpen(false);
            if (diagnosticsOpen) {
              setDiagnosticsOpen(false);
            } else if (previewMode === 'dock' && inspectorTab === 'diagnostics') {
              setPreviewMode('closed');
            } else {
              setInspectorTab('diagnostics');
              setPreviewMode('dock');
            }
          });
        }}
        onToggleOnboarding={() => {
          startTransition(() => {
            setDiagnosticsOpen(false);
            setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
            setOnboardingOpen((v) => !v);
          });
        }}
        onOpenPalette={() => setPaletteOpen(true)}
        onOpenDiff={() => setDiffModalOpen(true)}
        onPushUimori={() =>
          void uimori.runPushToUimori(docRef.current, flushSave, uimori.uimoriConfig)
        }
        onToggleLiveLink={uimori.toggleLiveLink}
        onOpenUimoriSettings={() => uimori.setUimoriModalOpen(true)}
        onPack={() => setPackModalOpen(true)}
        onToggleTheme={() => setTheme((t) => (t === 'light' ? 'dark' : 'light'))}
        onOpenExternal={(target) => {
          if (doc) void openInOs(doc.workspace_dir, target);
        }}
      />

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
              doc={doc}
              active={section}
              onSelect={(next) => startTransition(() => setSection(next))}
            />

            <main className="studio-canvas">
              <Suspense fallback={<div className="empty-state">편집 화면을 불러오는 중...</div>}>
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
                    focusRequest={focusRequest}
                    findings={diagnosis?.findings}
                    onSelectIdx={setActiveGreetingIdx}
                    onOpenFullscreenPreview={(idx) => {
                      setActiveGreetingIdx(idx);
                      setDiagnosticsOpen(false);
                      setPreviewMode('fullscreen');
                    }}
                    onChange={mutateDoc}
                    varReferences={diagnosis?.var_references}
                    onJumpFile={handleJumpFile}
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
                    onChangeConvertWebp={setConvertWebpOnImport}
                    onChangeWebpLossless={setWebpLossless}
                    onSyncDocument={syncBackendDocument}
                    onNotify={showNotice}
                  />
                )}
                {(section === 'prompts' || section === 'toggles') && (
                  <RisupStudio
                    doc={doc}
                    mode={section}
                    focusRequest={focusRequest}
                    findings={diagnosis?.findings}
                    onChange={mutateDoc}
                    varReferences={diagnosis?.var_references}
                    onJumpFile={handleJumpFile}
                  />
                )}
              </Suspense>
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
          busy={uimori.pushingUimori}
          hasWorkspace={Boolean(doc)}
          onToggleLiveLink={uimori.setLiveLinkEnabled}
          onSave={(next) => {
            uimori.saveUimoriConfig(next);
            showToast('Uimori 연결 설정을 저장했습니다.');
          }}
          onSaveAndPush={(next) => {
            uimori.saveUimoriConfig(next);
            void uimori.runPushToUimori(docRef.current, flushSave, next);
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

      {toast && (
        <output className="toast-floating">
          <span>{toast}</span>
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
