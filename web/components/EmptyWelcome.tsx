import { Download, FolderOpen, PackageOpen, Plus, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { isTauriRuntime, pickPath } from '../lib/api';
import { maskUserPath } from '../lib/format';
import type {
  ArtifactKind,
  RecentWorkspace,
  UimoriConfig,
  UimoriDeepLink,
  UimoriLibraryItem,
} from '../lib/types';
import { Select } from './Select';
import { UimoriPullForm } from './UimoriPullForm';

interface EmptyWelcomeProps {
  recent: RecentWorkspace[];
  homeDir?: string;
  uimoriConfig: UimoriConfig;
  hasEnvUimoriToken?: boolean;
  showFirstRunBanner: boolean;
  prefillUnpack?: { sourcePath: string; targetDir: string } | null;
  prefillPull?: UimoriDeepLink | null;
  busy: boolean;
  onOpenFolder: (dir: string) => void;
  onUnpackArchive: (sourcePath: string, targetDir: string) => void;
  onCreateWorkspace: (workspaceDir: string, kind: ArtifactKind, name: string) => void;
  onPullFromUimori: (cfg: UimoriConfig, item: UimoriLibraryItem, targetDir: string) => void;
  onRemoveRecent: (dir: string) => void;
  onOpenOnboarding: () => void;
  onDismissFirstRun: () => void;
}

function getUrlOrigin(raw: string): string {
  try {
    return new URL(raw.trim()).origin.toLowerCase();
  } catch {
    return raw.trim().replace(/\/+$/, '').toLowerCase();
  }
}

function sanitizeWorkspaceFolderSegment(raw: string, fallback: string): string {
  const noCtrl = Array.from(raw, (ch) => (ch.charCodeAt(0) < 0x20 ? '_' : ch)).join('');
  const cleaned = noCtrl
    .replace(/[\\/:*?"<>|]/g, '_')
    .replace(/\.{2,}/g, '_')
    .replace(/^[.\s]+|[.\s]+$/g, '');
  if (cleaned) return cleaned;
  const safeFallback = fallback.replace(/[^a-zA-Z0-9_-]/g, '_').replace(/^_+|_+$/g, '');
  return safeFallback || 'workspace';
}

type WelcomeMode = 'unpack' | 'open' | 'create' | 'uimori';

export function EmptyWelcome({
  recent,
  homeDir,
  uimoriConfig,
  hasEnvUimoriToken = false,
  showFirstRunBanner,
  prefillUnpack,
  prefillPull,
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
  const [selectedItem, setSelectedItem] = useState<UimoriLibraryItem | null>(null);
  const [pullDir, setPullDir] = useState('');

  const nativeDialog = isTauriRuntime();

  useEffect(() => {
    setUimoriUrl((prev) =>
      prev === 'http://127.0.0.1:4310' && uimoriConfig.url !== prev ? uimoriConfig.url : prev,
    );
  }, [uimoriConfig.url]);

  useEffect(() => {
    if (!prefillUnpack) return;
    setMode('unpack');
    setSourcePath(prefillUnpack.sourcePath);
    setTargetDir(prefillUnpack.targetDir);
  }, [prefillUnpack]);

  useEffect(() => {
    if (!prefillPull) return;
    setMode('uimori');
    setUimoriUrl(prefillPull.base_url);
    if (getUrlOrigin(prefillPull.base_url) !== getUrlOrigin(uimoriConfig.url)) {
      setUimoriToken('');
    } else {
      setUimoriToken(uimoriConfig.accessToken);
    }
    const title = prefillPull.title?.trim() || prefillPull.target_id;
    const item: UimoriLibraryItem = {
      resource_kind: prefillPull.resource_kind,
      artifact_kind: prefillPull.resource_kind === 'prompt-preset' ? 'risup' : 'charx',
      id: prefillPull.target_id,
      revision: 1,
      title,
      subtitle: prefillPull.resource_kind === 'prompt-preset' ? 'preset' : 'content',
    };
    setSelectedItem(item);
    if (homeDir) {
      const safe = sanitizeWorkspaceFolderSegment(title, item.id);
      const sep = homeDir.includes('/') && !homeDir.includes('\\') ? '/' : '\\';
      const base = homeDir.replace(/[\\/]+$/, '');
      setPullDir(`${base}${sep}uifumi-workspaces${sep}${safe}`);
    }
  }, [homeDir, prefillPull, uimoriConfig.accessToken, uimoriConfig.url]);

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
          <h1>평문 폴더로 작품을 펼치고 다듬으세요</h1>
          <p>
            아카이브를 마크다운과 YAML 폴더로 해체해 편집하고, 원본 규격으로 제본하거나 Uimori
            서재와 바로 동기화합니다.
          </p>
        </div>

        {showFirstRunBanner && (
          <div className="welcome-callout">
            <span>
              처음이신가요? 평문 폴더 구조와 외부 AI 에이전트(MCP) 연결 방법을 짧게 살펴볼 수
              있습니다.
            </span>
            <div className="header-cluster">
              <button type="button" className="btn-subtle btn-compact" onClick={onOpenOnboarding}>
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
          <div
            className="segmented full-width welcome-mode-tabs"
            role="tablist"
            aria-label="작업 시작 방식"
          >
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
                    <Select
                      id="new-kind-select"
                      value={newKind}
                      options={[
                        { value: 'charx', label: '캐릭터 카드 (.charx)' },
                        { value: 'risum', label: '모듈 (.risum)' },
                        { value: 'risup', label: '프롬프트 프리셋 (.risup)' },
                      ]}
                      onChange={(val) => setNewKind(val as ArtifactKind)}
                    />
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
              <UimoriPullForm
                homeDir={homeDir}
                nativeDialog={nativeDialog}
                hasEnvToken={hasEnvUimoriToken}
                url={uimoriUrl}
                token={uimoriToken}
                selectedItem={selectedItem}
                pullDir={pullDir}
                onChangeUrl={setUimoriUrl}
                onChangeToken={setUimoriToken}
                onSelectItem={setSelectedItem}
                onChangePullDir={setPullDir}
                onBrowseDir={() => void handleBrowse(true, setPullDir)}
              />
            )}

            <div className="welcome-form-footer">
              <span className="welcome-drop-hint">
                {nativeDialog
                  ? '파일이나 공방 폴더를 창에 끌어다 놓아도 바로 열립니다.'
                  : '공방 경로를 입력해 로컬 브리지에서 바로 열 수 있습니다.'}
              </span>
              <button
                type="submit"
                className="btn-primary"
                disabled={
                  busy ||
                  (mode === 'open' && !folderPath.trim()) ||
                  (mode === 'unpack' && (!sourcePath.trim() || !targetDir.trim())) ||
                  (mode === 'create' && !newDir.trim()) ||
                  (mode === 'uimori' && (!selectedItem || !pullDir.trim()))
                }
              >
                {mode === 'open' && <FolderOpen size={15} />}
                {mode === 'unpack' && <PackageOpen size={15} />}
                {mode === 'create' && <Plus size={15} />}
                {mode === 'uimori' && <Download size={15} />}
                <span>
                  {busy
                    ? '처리 중...'
                    : mode === 'open'
                      ? '공방 열기'
                      : mode === 'unpack'
                        ? '해체하고 열기'
                        : mode === 'uimori'
                          ? '가져와서 공방 열기'
                          : '새 공방 만들기'}
                </span>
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
                      className="icon-mini danger recent-remove"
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
