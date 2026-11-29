import { BookOpen, Download, FolderOpen, PackageOpen, Plus, RefreshCw, X } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { isTauriRuntime, listUimoriLibrary, pickPath } from '../lib/api';
import { maskUserPath } from '../lib/format';
import type { ArtifactKind, RecentWorkspace, UimoriConfig, UimoriLibraryItem } from '../lib/types';

interface EmptyWelcomeProps {
  recent: RecentWorkspace[];
  homeDir?: string;
  uimoriConfig: UimoriConfig;
  showFirstRunBanner: boolean;
  prefillUnpack?: { sourcePath: string; targetDir: string } | null;
  busy: boolean;
  onOpenFolder: (dir: string) => void;
  onUnpackArchive: (sourcePath: string, targetDir: string) => void;
  onCreateWorkspace: (workspaceDir: string, kind: ArtifactKind, name: string) => void;
  onPullFromUimori: (cfg: UimoriConfig, item: UimoriLibraryItem, targetDir: string) => void;
  onRemoveRecent: (dir: string) => void;
  onOpenOnboarding: () => void;
  onDismissFirstRun: () => void;
}

type WelcomeMode = 'unpack' | 'open' | 'create' | 'uimori';

export function EmptyWelcome({
  recent,
  homeDir,
  uimoriConfig,
  showFirstRunBanner,
  prefillUnpack,
  busy,
  onOpenFolder,
  onUnpackArchive,
  onCreateWorkspace,
  onPullFromUimori,
  onRemoveRecent,
  onOpenOnboarding,
  onDismissFirstRun,
}: EmptyWelcomeProps) {
  const [mode, setMode] = useState<WelcomeMode>(recent.length > 0 ? 'open' : 'unpack');
  const [folderPath, setFolderPath] = useState('');
  const [sourcePath, setSourcePath] = useState('');
  const [targetDir, setTargetDir] = useState('');
  const [newDir, setNewDir] = useState('');
  const [newName, setNewName] = useState('');
  const [newKind, setNewKind] = useState<ArtifactKind>('charx');

  const [uimoriUrl, setUimoriUrl] = useState(uimoriConfig.url);
  const [uimoriToken, setUimoriToken] = useState(uimoriConfig.accessToken);
  const [libLoading, setLibLoading] = useState(false);
  const [libError, setLibError] = useState<string | null>(null);
  const [libItems, setLibItems] = useState<UimoriLibraryItem[]>([]);
  const [libFilter, setLibFilter] = useState('');
  const [selectedItem, setSelectedItem] = useState<UimoriLibraryItem | null>(null);
  const [pullDir, setPullDir] = useState('');

  const nativeDialog = isTauriRuntime();

  useEffect(() => {
    if (!prefillUnpack) return;
    setMode('unpack');
    setSourcePath(prefillUnpack.sourcePath);
    setTargetDir(prefillUnpack.targetDir);
  }, [prefillUnpack]);

  const filteredLib = useMemo(() => {
    const q = libFilter.trim().toLowerCase();
    if (!q) return libItems;
    return libItems.filter(
      (i) => i.title.toLowerCase().includes(q) || i.subtitle.toLowerCase().includes(q),
    );
  }, [libItems, libFilter]);

  const fetchLibrary = async () => {
    setLibLoading(true);
    setLibError(null);
    try {
      const items = await listUimoriLibrary(
        uimoriUrl.trim() || 'http://127.0.0.1:4310',
        uimoriToken.trim() || undefined,
      );
      setLibItems(items);
      if (items.length > 0 && !selectedItem) {
        const first = items[0];
        setSelectedItem(first);
        if (!pullDir && homeDir) {
          const safe = first.title.replace(/[\\/:*?"<>|]/g, '_').trim() || first.id;
          setPullDir(`${homeDir}\\uifumi-workspaces\\${safe}`);
        }
      }
    } catch (err) {
      setLibError(err instanceof Error ? err.message : String(err));
    } finally {
      setLibLoading(false);
    }
  };

  const handleBrowse = async (
    directory: boolean,
    setter: (val: string) => void,
    alsoSuggestTarget?: boolean,
  ) => {
    const picked = await pickPath({ directory });
    if (!picked) return;
    setter(picked);
    if (alsoSuggestTarget && !targetDir) {
      const stripped = picked.replace(/\.[^.\\/]+$/, '');
      setTargetDir(`${stripped}-workspace`);
    }
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (mode === 'open' && folderPath.trim()) {
      onOpenFolder(folderPath.trim());
    } else if (mode === 'unpack' && sourcePath.trim() && targetDir.trim()) {
      onUnpackArchive(sourcePath.trim(), targetDir.trim());
    } else if (mode === 'create' && newDir.trim()) {
      onCreateWorkspace(newDir.trim(), newKind, newName.trim() || '새 작품');
    } else if (mode === 'uimori' && selectedItem && pullDir.trim()) {
      onPullFromUimori(
        {
          url: uimoriUrl.trim() || 'http://127.0.0.1:4310',
          accessToken: uimoriToken.trim(),
          createChat: uimoriConfig.createChat,
        },
        selectedItem,
        pullDir.trim(),
      );
    }
  };

  return (
    <main className="welcome-screen">
      <div className="welcome-container">
        <div className="welcome-masthead">
          <div>
            <h1>조용한 서고에서 작품을 펼치고 다듬으세요</h1>
            <p>
              아카이브를 마크다운과 YAML 폴더로 해체해 편집하고, 언제든 원본 규격으로 제본하거나
              Uimori 서재와 실시간 동기화합니다.
            </p>
          </div>
          <button type="button" className="btn-subtle" onClick={onOpenOnboarding}>
            <BookOpen size={15} />
            <span>공방 안내 및 MCP 설정</span>
          </button>
        </div>

        {showFirstRunBanner && (
          <div className="welcome-callout">
            <span>
              Uifumi가 처음이신가요? 평문 폴더 구조와 외부 AI 에이전트(MCP) 연결 방법을 1분 안내로
              살펴볼 수 있습니다.
            </span>
            <div className="header-right">
              <button type="button" className="btn-subtle" onClick={onOpenOnboarding}>
                안내 보기
              </button>
              <button
                type="button"
                className="icon-mini"
                aria-label="안내 닫기"
                onClick={onDismissFirstRun}
              >
                <X size={15} />
              </button>
            </div>
          </div>
        )}

        <section className="welcome-desk" aria-label="공방 열기">
          <div className="welcome-tabs-row">
            <div className="segmented" role="tablist" aria-label="작업 시작 방식">
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={mode === 'unpack'}
                onClick={() => setMode('unpack')}
              >
                아카이브 풀어 열기
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={mode === 'open'}
                onClick={() => setMode('open')}
              >
                공방 폴더 열기
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={mode === 'create'}
                onClick={() => setMode('create')}
              >
                새 공방 만들기
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={mode === 'uimori'}
                onClick={() => setMode('uimori')}
              >
                Uimori에서 가져오기
              </button>
            </div>
            <span className="welcome-drop-hint">
              파일이나 공방 폴더를 창에 끌어다 놓아도 바로 열립니다
            </span>
          </div>

          <form className="welcome-form" onSubmit={handleSubmit}>
            {mode === 'open' && (
              <div className="field-row">
                <label htmlFor="open-dir-input">공방 폴더 경로 (uifumi.yaml 포함)</label>
                <div className="field-inline">
                  <input
                    id="open-dir-input"
                    className="text-input mono"
                    value={folderPath}
                    onChange={(e) => setFolderPath(e.target.value)}
                    placeholder="예: D:\Projects\my-bot"
                  />
                  {nativeDialog && (
                    <button
                      type="button"
                      className="btn-subtle"
                      onClick={() => void handleBrowse(true, setFolderPath)}
                    >
                      찾아보기
                    </button>
                  )}
                </div>
              </div>
            )}

            {mode === 'unpack' && (
              <>
                <div className="field-row">
                  <label htmlFor="src-archive-input">
                    원본 아카이브 (.charx, .risum, .risup, .png, .json)
                  </label>
                  <div className="field-inline">
                    <input
                      id="src-archive-input"
                      className="text-input mono"
                      value={sourcePath}
                      onChange={(e) => setSourcePath(e.target.value)}
                      placeholder="예: D:\Downloads\character.charx"
                    />
                    {nativeDialog && (
                      <button
                        type="button"
                        className="btn-subtle"
                        onClick={() => void handleBrowse(false, setSourcePath, true)}
                      >
                        찾아보기
                      </button>
                    )}
                  </div>
                </div>
                <div className="field-row">
                  <label htmlFor="dst-folder-input">해체할 공방 폴더 경로</label>
                  <div className="field-inline">
                    <input
                      id="dst-folder-input"
                      className="text-input mono"
                      value={targetDir}
                      onChange={(e) => setTargetDir(e.target.value)}
                      placeholder="예: D:\Projects\character-workspace"
                    />
                    {nativeDialog && (
                      <button
                        type="button"
                        className="btn-subtle"
                        onClick={() => void handleBrowse(true, setTargetDir)}
                      >
                        찾아보기
                      </button>
                    )}
                  </div>
                </div>
              </>
            )}

            {mode === 'create' && (
              <>
                <div className="form-grid-2">
                  <div className="field-row">
                    <label htmlFor="new-name-input">작품 이름</label>
                    <input
                      id="new-name-input"
                      className="text-input"
                      value={newName}
                      onChange={(e) => setNewName(e.target.value)}
                      placeholder="예: 고서관의 사서"
                    />
                  </div>
                  <div className="field-row">
                    <label htmlFor="new-kind-select">포맷 종류</label>
                    <select
                      id="new-kind-select"
                      className="select-input"
                      value={newKind}
                      onChange={(e) => setNewKind(e.target.value as ArtifactKind)}
                    >
                      <option value="charx">캐릭터 카드 (.charx)</option>
                      <option value="risum">모듈 (.risum)</option>
                      <option value="risup">프롬프트 프리셋 (.risup)</option>
                    </select>
                  </div>
                </div>
                <div className="field-row">
                  <label htmlFor="new-dir-input">생성할 폴더 경로</label>
                  <div className="field-inline">
                    <input
                      id="new-dir-input"
                      className="text-input mono"
                      value={newDir}
                      onChange={(e) => setNewDir(e.target.value)}
                      placeholder="예: D:\Projects\new-bot"
                    />
                    {nativeDialog && (
                      <button
                        type="button"
                        className="btn-subtle"
                        onClick={() => void handleBrowse(true, setNewDir)}
                      >
                        찾아보기
                      </button>
                    )}
                  </div>
                </div>
              </>
            )}

            {mode === 'uimori' && (
              <>
                <div className="form-grid-2">
                  <div className="field-row">
                    <label htmlFor="pull-url-input">Uimori 서버 주소</label>
                    <input
                      id="pull-url-input"
                      className="text-input mono"
                      value={uimoriUrl}
                      onChange={(e) => setUimoriUrl(e.target.value)}
                      placeholder="http://127.0.0.1:4310"
                    />
                  </div>
                  <div className="field-row">
                    <label htmlFor="pull-token-input">접속 토큰 (선택)</label>
                    <div className="field-inline">
                      <input
                        id="pull-token-input"
                        type="password"
                        className="text-input mono"
                        value={uimoriToken}
                        onChange={(e) => setUimoriToken(e.target.value)}
                        placeholder="로컬 단독 실행 시 비워 두세요"
                      />
                      <button
                        type="button"
                        className="btn-subtle"
                        disabled={libLoading}
                        onClick={() => void fetchLibrary()}
                      >
                        <RefreshCw size={14} />
                        <span>{libLoading ? '조회 중...' : '서재 불러오기'}</span>
                      </button>
                    </div>
                  </div>
                </div>

                {libError && (
                  <div className="notice-bar error" role="alert" style={{ borderRadius: 4 }}>
                    <span>{libError}</span>
                  </div>
                )}

                {libItems.length > 0 && (
                  <>
                    <div className="field-row">
                      <label htmlFor="pull-filter">
                        가져올 작품 선택 ({filteredLib.length} / {libItems.length})
                      </label>
                      <input
                        id="pull-filter"
                        className="text-input"
                        value={libFilter}
                        onChange={(e) => setLibFilter(e.target.value)}
                        placeholder="작품 이름 또는 종류 검색..."
                      />
                    </div>
                    <div
                      className="recent-list"
                      style={{
                        maxHeight: 180,
                        overflowY: 'auto',
                        border: '1px solid var(--hairline)',
                        borderRadius: 4,
                      }}
                    >
                      {filteredLib.map((item) => (
                        <button
                          key={`${item.resource_kind}-${item.id}`}
                          type="button"
                          className={`list-item${selectedItem?.id === item.id ? ' selected' : ''}`}
                          onClick={() => {
                            setSelectedItem(item);
                            if (homeDir) {
                              const safe =
                                item.title.replace(/[\\/:*?"<>|]/g, '_').trim() || item.id;
                              setPullDir(`${homeDir}\\uifumi-workspaces\\${safe}`);
                            }
                          }}
                        >
                          <div className="list-item-main">
                            <span className="list-item-title">{item.title}</span>
                            <span className="list-item-sub">
                              {item.artifact_kind.toUpperCase()} · {item.subtitle} · r
                              {item.revision}
                            </span>
                          </div>
                        </button>
                      ))}
                    </div>

                    <div className="field-row">
                      <label htmlFor="pull-target-dir">해체할 로컬 공방 폴더 경로</label>
                      <div className="field-inline">
                        <input
                          id="pull-target-dir"
                          className="text-input mono"
                          value={pullDir}
                          onChange={(e) => setPullDir(e.target.value)}
                          placeholder="예: D:\Projects\pulled-bot"
                        />
                        {nativeDialog && (
                          <button
                            type="button"
                            className="btn-subtle"
                            onClick={() => void handleBrowse(true, setPullDir)}
                          >
                            찾아보기
                          </button>
                        )}
                      </div>
                    </div>
                  </>
                )}

                {!libLoading && !libError && libItems.length === 0 && (
                  <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
                    [서재 불러오기]를 누르면 실행 중인 Uimori의 봇·모듈·프리셋을 가져와 Live Link가
                    연결된 공방으로 바로 열 수 있습니다.
                  </p>
                )}
              </>
            )}

            <div className="form-actions">
              <button
                type="submit"
                className="btn-primary"
                disabled={busy || (mode === 'uimori' && (!selectedItem || !pullDir.trim()))}
              >
                {mode === 'open' && <FolderOpen size={16} />}
                {mode === 'unpack' && <PackageOpen size={16} />}
                {mode === 'create' && <Plus size={16} />}
                {mode === 'uimori' && <Download size={16} />}
                {busy
                  ? '처리 중...'
                  : mode === 'open'
                    ? '공방 열기'
                    : mode === 'unpack'
                      ? '해체하고 열기'
                      : mode === 'uimori'
                        ? '가져와서 공방 열기'
                        : '새 공방 만들기'}
              </button>
            </div>
          </form>
        </section>

        {recent.length > 0 && (
          <section className="recent-section" aria-label="최근 작업 공방">
            <h2>최근 열었던 서가</h2>
            <div className="recent-list">
              {recent.map((item) => (
                <div key={item.workspace_dir} className="recent-row">
                  <button
                    type="button"
                    className="recent-open-btn"
                    title={item.workspace_dir}
                    onClick={() => onOpenFolder(item.workspace_dir)}
                  >
                    <span className="recent-name">{item.name}</span>
                    <span className="recent-path">{maskUserPath(item.workspace_dir, homeDir)}</span>
                  </button>
                  <div className="recent-right">
                    <span className="recent-meta">{item.kind.toUpperCase()}</span>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label={`${item.name} 목록에서 제거`}
                      onClick={() => onRemoveRecent(item.workspace_dir)}
                    >
                      <X size={14} />
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </section>
        )}
      </div>
    </main>
  );
}
