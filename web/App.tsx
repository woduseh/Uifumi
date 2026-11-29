import { X } from 'lucide-react';
import { Suspense, lazy, useCallback, useEffect, useRef, useState } from 'react';
import { AssetsStudio } from './components/AssetsStudio';
import { CodeEditor } from './components/CodeEditor';
import { CommandPalette, type PaletteEntry } from './components/CommandPalette';
import { EmptyWelcome } from './components/EmptyWelcome';
import { GreetingsStudio } from './components/GreetingsStudio';
import { LorebookStudio } from './components/LorebookStudio';
import { OverviewEditor } from './components/OverviewEditor';
import { PreviewDock } from './components/PreviewDock';
import { RisupStudio } from './components/RisupStudio';
import { ScriptsStudio } from './components/ScriptsStudio';
import { SectionRail } from './components/SectionRail';
import { StudioHeader } from './components/StudioHeader';
import { UimoriModal } from './components/UimoriModal';
import { useUimoriSync } from './hooks/useUimoriSync';
import { useWorkspaceSession } from './hooks/useWorkspaceSession';
import {
  getAppInfo,
  importAssetFiles,
  inspectDroppedPath,
  isTauriRuntime,
  openInOs,
  pickPath,
  subscribeDragDrop,
} from './lib/api';
import type { ArtifactKind, StudioSection } from './lib/types';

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
  const [theme, setTheme] = useState<'light' | 'dark'>(() => {
    const saved = localStorage.getItem(THEME_KEY);
    return saved === 'dark' ? 'dark' : 'light';
  });
  const [section, setSection] = useState<StudioSection>('overview');
  const [focusFile, setFocusFile] = useState<string | null>(null);
  const [previewMode, setPreviewMode] = useState<'closed' | 'fullscreen' | 'dock'>('closed');
  const [activeGreetingIdx, setActiveGreetingIdx] = useState<number>(-1);
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [diffModalOpen, setDiffModalOpen] = useState(false);
  const [convertWebpOnImport, setConvertWebpOnImport] = useState(true);
  const [packModalOpen, setPackModalOpen] = useState(false);

  const [showFirstRunBanner, setShowFirstRunBanner] = useState(
    () => localStorage.getItem(ONBOARDED_KEY) !== '1',
  );
  const [appInfo, setAppInfo] = useState<{ version: string; cli_path: string; home_dir: string }>({
    version: '0.1.0',
    cli_path: '',
    home_dir: '',
  });
  const [dragging, setDragging] = useState(false);
  const [prefillUnpack, setPrefillUnpack] = useState<{
    sourcePath: string;
    targetDir: string;
  } | null>(null);

  const [toast, setToast] = useState<string | null>(null);
  const [errorAlert, setErrorAlert] = useState<string | null>(null);

  const toastTimerRef = useRef<number | null>(null);
  const sectionRef = useRef<StudioSection>(section);
  const convertWebpRef = useRef<boolean>(convertWebpOnImport);
  const scheduleLiveLinkRef = useRef<(dir: string) => void>(() => {});
  const refreshUimoriLinkRef = useRef<(dir: string) => void>(() => {});
  const resetUimoriLinkRef = useRef<() => void>(() => {});

  sectionRef.current = section;
  convertWebpRef.current = convertWebpOnImport;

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
      setOnboardingOpen(false);
      setDiagnosticsOpen(false);
      setPreviewMode('closed');
      setActiveGreetingIdx(-1);
      setSection(defaultSectionForKind(loaded.kind));
      refreshUimoriLinkRef.current(loaded.workspace_dir);
    },
    onWorkspaceClosed: () => {
      resetUimoriLinkRef.current();
      setPreviewMode('closed');
      setActiveGreetingIdx(-1);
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
    applyBackendDocument,
    reloadWorkspaceFromDisk,
    removeRecent,
    mutateDoc,
    flushSave,
    handleUnpack,
    handleCreate,
    runPack,
  } = session;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem(THEME_KEY, theme);
  }, [theme]);

  useEffect(() => {
    void getAppInfo()
      .then(setAppInfo)
      .catch(() => {});
  }, []);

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
                );
                if (report.document) {
                  applyBackendDocument(report.document, false);
                } else {
                  await reloadWorkspaceFromDisk();
                }
                showToast(`에셋 ${report.imported.length}개를 공방에 입고했습니다.`);
                return;
              }
            }

            if (first.kind === 'workspace') {
              void openWorkspaceDir(first.path);
            } else if (first.kind === 'archive' && first.suggested_target_dir) {
              closeWorkspace();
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
  }, [
    applyBackendDocument,
    closeWorkspace,
    docRef,
    openWorkspaceDir,
    reloadWorkspaceFromDisk,
    showNotice,
    showToast,
  ]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!docRef.current) return;
      if (e.key === 'F5') {
        e.preventDefault();
        setDiagnosticsOpen(false);
        setOnboardingOpen(false);
        setPreviewMode((m) => (m === 'closed' ? 'fullscreen' : 'closed'));
      } else if (e.key === 'F6') {
        e.preventDefault();
        setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
        setDiagnosticsOpen((v) => !v);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((v) => !v);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
        e.preventDefault();
        void flushSave(docRef.current);
        showToast('변경사항을 저장했습니다.');
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'e') {
        e.preventDefault();
        void uimori.runPushToUimori(docRef.current, flushSave, uimori.uimoriConfig);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'e') {
        e.preventDefault();
        setPackModalOpen(true);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [docRef, flushSave, showToast, uimori]);

  const handlePackSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const ok = await runPack();
    if (ok) setPackModalOpen(false);
  };

  const handleJumpFile = (file: string) => {
    setDiagnosticsOpen(false);
    setOnboardingOpen(false);
    setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
    setFocusFile(file);
    if (file.startsWith('lorebook/')) setSection('lorebook');
    else if (file === 'first-message.md') {
      setActiveGreetingIdx(-1);
      setSection('greetings');
    } else if (file.startsWith('greetings/')) {
      const idx = doc?.greetings.findIndex((g) => g.file_path === file) ?? -1;
      setActiveGreetingIdx(idx);
      setSection('greetings');
    } else if (file.startsWith('scripts/')) setSection('scripts');
    else if (file.startsWith('styles/')) setSection('styles');
    else if (file.startsWith('prompts/')) setSection('prompts');
    else if (file === 'toggles.txt') setSection('toggles');
    else setSection('overview');
  };

  const handleSelectPalette = (entry: PaletteEntry) => {
    setDiagnosticsOpen(false);
    setOnboardingOpen(false);
    setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
    if (entry.section === 'greetings' && entry.file) {
      if (entry.file === 'first-message.md') {
        setActiveGreetingIdx(-1);
      } else {
        const idx = doc?.greetings.findIndex((g) => g.file_path === entry.file) ?? -1;
        setActiveGreetingIdx(idx);
      }
    }
    setSection(entry.section);
    if (entry.file) setFocusFile(entry.file);
  };

  const dismissOnboarding = () => {
    localStorage.setItem(ONBOARDED_KEY, '1');
    setShowFirstRunBanner(false);
    setOnboardingOpen(false);
  };

  return (
    <div className={`uifumi-shell${dragging ? ' dragging' : ''}`}>
      <StudioHeader
        doc={doc}
        saveState={saveState}
        theme={theme}
        previewOpen={previewMode !== 'closed'}
        diagnosticsOpen={diagnosticsOpen}
        onboardingOpen={onboardingOpen}
        pushingUimori={uimori.pushingUimori}
        uimoriLink={uimori.uimoriLink}
        liveLinkEnabled={uimori.liveLinkEnabled}
        diagnosis={diagnosis}
        onGoHome={closeWorkspace}
        onRename={(name) => mutateDoc((p) => ({ ...p, manifest: { ...p.manifest, name } }))}
        onTogglePreview={() => {
          setDiagnosticsOpen(false);
          setOnboardingOpen(false);
          setPreviewMode((m) => (m === 'closed' ? 'fullscreen' : 'closed'));
        }}
        onToggleDiagnostics={() => {
          setOnboardingOpen(false);
          setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
          setDiagnosticsOpen((v) => !v);
        }}
        onToggleOnboarding={() => {
          setDiagnosticsOpen(false);
          setPreviewMode((m) => (m === 'fullscreen' ? 'closed' : m));
          setOnboardingOpen((v) => !v);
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
            className="btn-ghost"
            style={{ height: 26 }}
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
            onRefreshDiagnosis={() => void refreshDiagnosis(doc.workspace_dir, doc)}
            onApplyDocument={(nextDoc) => applyBackendDocument(nextDoc, false)}
            onReloadWorkspace={reloadWorkspaceFromDisk}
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
            onSwitchToDock={() => setPreviewMode('dock')}
            onClose={() => setPreviewMode('closed')}
          />
        ) : (
          <div className="studio-body">
            <SectionRail doc={doc} active={section} onSelect={setSection} />

            <main className="studio-canvas">
              {section === 'overview' && (
                <OverviewEditor
                  doc={doc}
                  onChange={mutateDoc}
                  varReferences={diagnosis?.var_references}
                  onJumpFile={handleJumpFile}
                />
              )}
              {section === 'greetings' && (
                <GreetingsStudio
                  doc={doc}
                  selectedIdx={activeGreetingIdx}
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
                  focusFile={focusFile}
                  onChange={mutateDoc}
                  varReferences={diagnosis?.var_references}
                  onJumpFile={handleJumpFile}
                />
              )}
              {section === 'scripts' && (
                <ScriptsStudio
                  doc={doc}
                  onChange={mutateDoc}
                  varReferences={diagnosis?.var_references}
                  onJumpFile={handleJumpFile}
                />
              )}
              {section === 'styles' && (
                <div className="detail-pane">
                  <div className="detail-header">
                    <h2>배경 HTML 및 CSS (styles/background.html)</h2>
                  </div>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:styles`}
                    value={doc.background_html}
                    onChange={(val) => mutateDoc((p) => ({ ...p, background_html: val }))}
                    language="html"
                    varReferences={diagnosis?.var_references}
                    onJumpFile={handleJumpFile}
                  />
                </div>
              )}
              {section === 'assets' && (
                <AssetsStudio
                  doc={doc}
                  convertWebpOnImport={convertWebpOnImport}
                  onChangeConvertWebp={setConvertWebpOnImport}
                  onApplyDocument={(nextDoc) => applyBackendDocument(nextDoc, false)}
                  onReload={reloadWorkspaceFromDisk}
                  onNotify={showNotice}
                />
              )}
              {(section === 'prompts' || section === 'toggles') && (
                <RisupStudio
                  doc={doc}
                  mode={section}
                  onChange={mutateDoc}
                  varReferences={diagnosis?.var_references}
                  onJumpFile={handleJumpFile}
                />
              )}
            </main>

            {previewMode === 'dock' && (
              <PreviewDock
                doc={doc}
                theme={theme}
                greetingIndex={activeGreetingIdx}
                onChangeGreetingIndex={setActiveGreetingIdx}
                onExpandFullscreen={() => setPreviewMode('fullscreen')}
                onClose={() => setPreviewMode('closed')}
              />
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
        <div className="modal-backdrop" onClick={() => setPackModalOpen(false)}>
          <div className="modal-panel" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>아카이브로 제본 (.{doc.kind})</h2>
            </div>
            <form onSubmit={handlePackSubmit}>
              <div className="modal-body">
                <div className="field-row">
                  <label htmlFor="pack-out-input">출력 파일 경로</label>
                  <div className="field-inline">
                    <input
                      id="pack-out-input"
                      className="text-input mono"
                      value={packPath}
                      onChange={(e) => setPackPath(e.target.value)}
                    />
                    {isTauriRuntime() && (
                      <button
                        type="button"
                        className="btn-subtle"
                        onClick={async () => {
                          const picked = await pickPath({
                            save: true,
                            defaultName: `${doc.manifest.name || 'output'}.${doc.kind}`,
                          });
                          if (picked) setPackPath(picked);
                        }}
                      >
                        찾아보기
                      </button>
                    )}
                  </div>
                </div>
              </div>
              <div className="modal-footer">
                <button type="button" className="btn-ghost" onClick={() => setPackModalOpen(false)}>
                  취소
                </button>
                <button type="submit" className="btn-primary" disabled={busy}>
                  {busy ? '제본 중...' : '제본 실행'}
                </button>
              </div>
            </form>
          </div>
        </div>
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
