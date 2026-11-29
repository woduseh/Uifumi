import { X } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { AssetsStudio } from './components/AssetsStudio';
import { CodeEditor } from './components/CodeEditor';
import { CommandPalette, type PaletteEntry } from './components/CommandPalette';
import { DiagnosticsWorkspace } from './components/DiagnosticsWorkspace';
import { DiffModal } from './components/DiffModal';
import { EmptyWelcome } from './components/EmptyWelcome';
import { GreetingsStudio } from './components/GreetingsStudio';
import { LorebookStudio } from './components/LorebookStudio';
import { OnboardingView } from './components/OnboardingView';
import { OverviewEditor } from './components/OverviewEditor';
import { PreviewDock } from './components/PreviewDock';
import { PreviewWorkspace } from './components/PreviewWorkspace';
import { RisupStudio } from './components/RisupStudio';
import { ScriptsStudio } from './components/ScriptsStudio';
import { SectionRail } from './components/SectionRail';
import { StudioHeader } from './components/StudioHeader';
import { UimoriModal } from './components/UimoriModal';
import {
  diagnoseWorkspace,
  getAppInfo,
  importAssetFiles,
  initWorkspace,
  inspectDroppedPath,
  isTauriRuntime,
  loadWorkspace,
  openInOs,
  packWorkspace,
  pickPath,
  pushToUimori,
  saveWorkspace,
  subscribeDragDrop,
  subscribeExternalChanges,
  unpackArchive,
} from './lib/api';
import { mergeExternalWorkspace } from './lib/merge-doc';
import type {
  ArtifactKind,
  DiagnosisReport,
  RecentWorkspace,
  StudioSection,
  UimoriConfig,
  WorkspaceDocument,
} from './lib/types';

const RECENT_KEY = 'uifumi.recent.v1';
const THEME_KEY = 'uifumi.theme.v1';
const ONBOARDED_KEY = 'uifumi.onboarded.v1';
const UIMORI_KEY = 'uifumi.uimori.v1';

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

function defaultSectionForKind(kind: ArtifactKind): StudioSection {
  if (kind === 'risup') return 'prompts';
  return 'overview';
}

export function App() {
  const [theme, setTheme] = useState<'light' | 'dark'>(() => {
    const saved = localStorage.getItem(THEME_KEY);
    return saved === 'dark' ? 'dark' : 'light';
  });
  const [doc, setDoc] = useState<WorkspaceDocument | null>(null);
  const [section, setSection] = useState<StudioSection>('overview');
  const [focusFile, setFocusFile] = useState<string | null>(null);
  const [previewMode, setPreviewMode] = useState<'closed' | 'fullscreen' | 'dock'>('closed');
  const [activeGreetingIdx, setActiveGreetingIdx] = useState<number>(-1);
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [diffModalOpen, setDiffModalOpen] = useState(false);
  const [uimoriModalOpen, setUimoriModalOpen] = useState(false);
  const [uimoriConfig, setUimoriConfig] = useState<UimoriConfig>(readUimoriConfig);
  const [pushingUimori, setPushingUimori] = useState(false);
  const [convertWebpOnImport, setConvertWebpOnImport] = useState(true);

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

  const [diagnosis, setDiagnosis] = useState<DiagnosisReport | null>(null);
  const [saveState, setSaveState] = useState<'saved' | 'saving' | 'dirty'>('saved');
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const [errorAlert, setErrorAlert] = useState<string | null>(null);
  const [recent, setRecent] = useState<RecentWorkspace[]>(readRecent);
  const [packModalOpen, setPackModalOpen] = useState(false);
  const [packPath, setPackPath] = useState('');

  const saveTimerRef = useRef<number | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const docRef = useRef<WorkspaceDocument | null>(null);
  const baseDocRef = useRef<WorkspaceDocument | null>(null);
  const sectionRef = useRef<StudioSection>(section);
  const convertWebpRef = useRef<boolean>(convertWebpOnImport);
  docRef.current = doc;
  sectionRef.current = section;
  convertWebpRef.current = convertWebpOnImport;

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem(THEME_KEY, theme);
  }, [theme]);

  useEffect(() => {
    void getAppInfo()
      .then(setAppInfo)
      .catch(() => {});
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

  const refreshDiagnosis = useCallback(async (dir: string) => {
    try {
      const report = await diagnoseWorkspace(dir);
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
      setErrorAlert(null);
      try {
        const loaded = await loadWorkspace(dir);
        baseDocRef.current = loaded;
        setDoc(loaded);
        setOnboardingOpen(false);
        setDiagnosticsOpen(false);
        setPreviewMode('closed');
        setActiveGreetingIdx(-1);
        setSection(defaultSectionForKind(loaded.kind));
        setSaveState('saved');
        setPackPath(`${loaded.workspace_dir}\\${loaded.manifest.name || 'output'}.${loaded.kind}`);
        pushRecent(loaded);
        void refreshDiagnosis(loaded.workspace_dir);
      } catch (err) {
        showNotice(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    },
    [pushRecent, refreshDiagnosis, showNotice],
  );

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
          const res = mergeExternalWorkspace(baseDocRef.current, docRef.current, diskDoc);
          baseDocRef.current = diskDoc;
          if (res.updatedLabels.length > 0 || res.conflicts.length > 0) {
            setDoc(res.merged);
            void refreshDiagnosis(changedDir);
            if (res.conflicts.length > 0) {
              showToast(
                `외부 변경 병합 완료 (편집 중 충돌 유지: ${res.conflicts.slice(0, 2).join(', ')})`,
              );
            } else {
              showToast(`외부 변경사항을 실시간 반영했습니다 (${res.updatedLabels.join(', ')})`);
            }
          }
        })
        .catch(() => {});
    }).then((fn) => {
      cleanup = fn;
    });
    return () => {
      active = false;
      cleanup();
    };
  }, [refreshDiagnosis, showToast]);

  const flushSave = useCallback(
    async (targetDoc: WorkspaceDocument) => {
      setSaveState('saving');
      try {
        await saveWorkspace(targetDoc.workspace_dir, targetDoc);
        baseDocRef.current = targetDoc;
        setSaveState('saved');
        void refreshDiagnosis(targetDoc.workspace_dir);
      } catch (err) {
        setSaveState('dirty');
        showNotice(err instanceof Error ? err.message : String(err), true);
      }
    },
    [refreshDiagnosis, showNotice],
  );

  const runPushToUimori = useCallback(
    async (cfg: UimoriConfig) => {
      const current = docRef.current;
      if (!current) return;
      setPushingUimori(true);
      setErrorAlert(null);
      try {
        if (saveTimerRef.current !== null) {
          window.clearTimeout(saveTimerRef.current);
          saveTimerRef.current = null;
        }
        await flushSave(current);
        const res = await pushToUimori(current.workspace_dir, {
          base_url: cfg.url,
          access_token: cfg.accessToken || undefined,
          create_chat: cfg.createChat,
        });
        setUimoriModalOpen(false);
        showToast(
          `Uimori 서재에 '${res.title}'을(를) 반영했습니다 (${(res.byte_size / 1024).toFixed(1)} KB).`,
        );
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        showNotice(msg, true);
        if (msg.includes('401') || msg.includes('토큰') || msg.includes('연결하지 못했습니다')) {
          setUimoriModalOpen(true);
        }
      } finally {
        setPushingUimori(false);
      }
    },
    [flushSave, showNotice, showToast],
  );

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
                const fresh = await loadWorkspace(currentDoc.workspace_dir);
                baseDocRef.current = fresh;
                setDoc(fresh);
                void refreshDiagnosis(currentDoc.workspace_dir);
                showToast(`에셋 ${report.imported.length}개를 공방에 입고했습니다.`);
                return;
              }
            }

            if (first.kind === 'workspace') {
              void openWorkspaceDir(first.path);
            } else if (first.kind === 'archive' && first.suggested_target_dir) {
              setDoc(null);
              baseDocRef.current = null;
              setOnboardingOpen(false);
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
  }, [openWorkspaceDir, refreshDiagnosis, showNotice, showToast]);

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
        if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
        void flushSave(docRef.current);
        showToast('변경사항을 저장했습니다.');
      } else if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === 'e') {
        e.preventDefault();
        void runPushToUimori(uimoriConfig);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'e') {
        e.preventDefault();
        setPackModalOpen(true);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [flushSave, runPushToUimori, showToast, uimoriConfig]);

  const handleUnpack = async (sourcePath: string, targetDir: string) => {
    setBusy(true);
    setErrorAlert(null);
    try {
      await unpackArchive(sourcePath, targetDir);
      await openWorkspaceDir(targetDir);
      showToast('아카이브를 평문 공방 폴더로 해체했습니다.');
    } catch (err) {
      showNotice(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleCreate = async (workspaceDir: string, kind: ArtifactKind, name: string) => {
    setBusy(true);
    setErrorAlert(null);
    try {
      await initWorkspace(workspaceDir, kind, name);
      await openWorkspaceDir(workspaceDir);
      showToast('새 공방을 만들었습니다.');
    } catch (err) {
      showNotice(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handlePackSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!doc || !packPath.trim()) return;
    setBusy(true);
    try {
      if (saveState !== 'saved') {
        await flushSave(doc);
      }
      const report = await packWorkspace(doc.workspace_dir, packPath.trim());
      setPackModalOpen(false);
      showToast(`제본을 마쳤습니다 (${(report.byte_size / 1024).toFixed(1)} KB).`);
    } catch (err) {
      showNotice(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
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
        pushingUimori={pushingUimori}
        diagnosis={diagnosis}
        onGoHome={() => {
          setDoc(null);
          baseDocRef.current = null;
          setPreviewMode('closed');
          setActiveGreetingIdx(-1);
          setDiagnosticsOpen(false);
          setOnboardingOpen(false);
          setDiagnosis(null);
        }}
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
        onPushUimori={() => void runPushToUimori(uimoriConfig)}
        onOpenUimoriSettings={() => setUimoriModalOpen(true)}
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
          showFirstRunBanner={showFirstRunBanner}
          prefillUnpack={prefillUnpack}
          busy={busy}
          onOpenFolder={(dir) => void openWorkspaceDir(dir)}
          onUnpackArchive={(s, t) => void handleUnpack(s, t)}
          onCreateWorkspace={(d, k, n) => void handleCreate(d, k, n)}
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
          onRefreshDiagnosis={() => void refreshDiagnosis(doc.workspace_dir)}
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
                onReload={async () => {
                  const fresh = await loadWorkspace(doc.workspace_dir);
                  baseDocRef.current = fresh;
                  setDoc(fresh);
                  void refreshDiagnosis(doc.workspace_dir);
                }}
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
              greetingIndex={activeGreetingIdx}
              onChangeGreetingIndex={setActiveGreetingIdx}
              onExpandFullscreen={() => setPreviewMode('fullscreen')}
              onClose={() => setPreviewMode('closed')}
            />
          )}
        </div>
      )}

      {paletteOpen && doc && (
        <CommandPalette
          doc={doc}
          onSelect={handleSelectPalette}
          onOpenDiagnostics={() => setDiagnosticsOpen(true)}
          onClose={() => setPaletteOpen(false)}
        />
      )}

      {uimoriModalOpen && (
        <UimoriModal
          config={uimoriConfig}
          busy={pushingUimori}
          hasWorkspace={Boolean(doc)}
          onSave={(next) => {
            setUimoriConfig(next);
            writeUimoriConfig(next);
            showToast('Uimori 연결 설정을 저장했습니다.');
          }}
          onSaveAndPush={(next) => {
            setUimoriConfig(next);
            writeUimoriConfig(next);
            void runPushToUimori(next);
          }}
          onClose={() => setUimoriModalOpen(false)}
        />
      )}

      {diffModalOpen && (
        <DiffModal
          defaultLeftPath={doc?.workspace_dir ?? ''}
          onClose={() => setDiffModalOpen(false)}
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
