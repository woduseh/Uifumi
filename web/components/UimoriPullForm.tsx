import { RefreshCw } from 'lucide-react';
import { useMemo, useState } from 'react';
import { listUimoriLibrary } from '../lib/api';
import type { UimoriLibraryItem } from '../lib/types';

interface UimoriPullFormProps {
  homeDir?: string;
  nativeDialog: boolean;
  hasEnvToken?: boolean;
  url: string;
  token: string;
  selectedItem: UimoriLibraryItem | null;
  pullDir: string;
  onChangeUrl: (val: string) => void;
  onChangeToken: (val: string) => void;
  onSelectItem: (item: UimoriLibraryItem | null) => void;
  onChangePullDir: (val: string) => void;
  onBrowseDir: () => void;
}

function suggestPullPath(homeDir: string, item: UimoriLibraryItem): string {
  const noCtrl = Array.from(item.title, (ch) => (ch.charCodeAt(0) < 0x20 ? '_' : ch)).join('');
  const safe =
    noCtrl
      .replace(/[\\/:*?"<>|]/g, '_')
      .replace(/\.{2,}/g, '_')
      .replace(/^[.\s]+|[.\s]+$/g, '') ||
    item.id.replace(/[^a-zA-Z0-9_-]/g, '_') ||
    'workspace';
  const sep = homeDir.includes('/') && !homeDir.includes('\\') ? '/' : '\\';
  const base = homeDir.replace(/[\\/]+$/, '');
  return `${base}${sep}uifumi-workspaces${sep}${safe}`;
}

export function UimoriPullForm({
  homeDir,
  nativeDialog,
  hasEnvToken = false,
  url,
  token,
  selectedItem,
  pullDir,
  onChangeUrl,
  onChangeToken,
  onSelectItem,
  onChangePullDir,
  onBrowseDir,
}: UimoriPullFormProps) {
  const [libLoading, setLibLoading] = useState(false);
  const [libError, setLibError] = useState<string | null>(null);
  const [libItems, setLibItems] = useState<UimoriLibraryItem[]>([]);
  const [libLoaded, setLibLoaded] = useState(false);
  const [libFilter, setLibFilter] = useState('');
  const [kindFilter, setKindFilter] = useState<'all' | 'content' | 'prompt-preset'>('all');

  const filteredLib = useMemo(() => {
    const q = libFilter.trim().toLowerCase();
    return libItems.filter((i) => {
      if (kindFilter !== 'all' && i.resource_kind !== kindFilter) return false;
      if (!q) return true;
      return (
        i.title.toLowerCase().includes(q) ||
        i.subtitle.toLowerCase().includes(q) ||
        i.id.toLowerCase().includes(q)
      );
    });
  }, [libItems, libFilter, kindFilter]);

  const fetchLibrary = async () => {
    setLibLoading(true);
    setLibError(null);
    try {
      const items = await listUimoriLibrary(
        url.trim() || 'http://127.0.0.1:4310',
        token.trim() || undefined,
      );
      setLibItems(items);
      setLibLoaded(true);
      if (items.length > 0 && !selectedItem) {
        const first = items[0];
        onSelectItem(first);
        if (!pullDir && homeDir) {
          onChangePullDir(suggestPullPath(homeDir, first));
        }
      }
    } catch (err) {
      setLibError(err instanceof Error ? err.message : String(err));
    } finally {
      setLibLoading(false);
    }
  };

  return (
    <>
      <div className="form-grid-2">
        <div className="field-row">
          <label htmlFor="pull-url-input">Uimori 서버 주소</label>
          <input
            id="pull-url-input"
            className="text-input mono"
            value={url}
            onChange={(e) => onChangeUrl(e.target.value)}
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
              value={token}
              onChange={(e) => onChangeToken(e.target.value)}
              placeholder={
                hasEnvToken
                  ? '환경변수(UIMORI_ACCESS_TOKEN) 자동 사용됨'
                  : '로컬 단독 실행 시 비워 두세요'
              }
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
            <div className="field-label-row" style={{ flexWrap: 'wrap', gap: 8 }}>
              <label htmlFor="pull-filter">
                가져올 작품 선택 ({filteredLib.length} / {libItems.length})
              </label>
              <div className="segmented" role="tablist" aria-label="서재 리소스 종류 필터">
                {(
                  [
                    ['all', '전체'],
                    ['content', '콘텐츠'],
                    ['prompt-preset', '프리셋'],
                  ] as const
                ).map(([key, label]) => (
                  <button
                    key={key}
                    type="button"
                    role="tab"
                    className="segmented-item"
                    style={{ height: 24, padding: '0 8px' }}
                    aria-selected={kindFilter === key}
                    onClick={() => setKindFilter(key)}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </div>
            <input
              id="pull-filter"
              className="text-input"
              value={libFilter}
              onChange={(e) => setLibFilter(e.target.value)}
              placeholder="작품 이름, 종류 또는 ID 검색..."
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
                  onSelectItem(item);
                  if (homeDir) {
                    onChangePullDir(suggestPullPath(homeDir, item));
                  }
                }}
              >
                <div className="list-item-main">
                  <span className="list-item-title">{item.title}</span>
                  <span className="list-item-sub">
                    {item.artifact_kind.toUpperCase()} · {item.subtitle} · r{item.revision}
                  </span>
                </div>
              </button>
            ))}
          </div>
          <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
            Risu 항목(.charx/.risum/.risup)만 표시됩니다. Uimori 네이티브
            콘텐츠(작품·페르소나·모듈)와 네이티브 프리셋(창작·번역)은 Uimori 스튜디오 또는 Uimori
            MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요.
          </p>
        </>
      )}

      {libItems.length === 0 && selectedItem && (
        <div className="diag-item diag-item-static">
          <div className="diag-head">
            <span style={{ fontWeight: 600 }}>{selectedItem.title}</span>
            <span className="diag-file">
              {selectedItem.resource_kind} · {selectedItem.id}
            </span>
          </div>
          <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-muted)' }}>
            Uimori에서 전달된 대상입니다. 원격 서버라면 접속 토큰을 입력한 뒤 바로 가져올 수
            있습니다.
          </span>
        </div>
      )}

      {(libItems.length > 0 || selectedItem !== null) && (
        <div className="field-row">
          <label htmlFor="pull-target-dir">해체할 로컬 공방 폴더 경로</label>
          <div className="field-inline">
            <input
              id="pull-target-dir"
              className="text-input mono"
              value={pullDir}
              onChange={(e) => onChangePullDir(e.target.value)}
              placeholder="예: D:\Projects\pulled-bot"
            />
            {nativeDialog && (
              <button type="button" className="btn-subtle" onClick={onBrowseDir}>
                찾아보기
              </button>
            )}
          </div>
        </div>
      )}

      {!libLoading && !libError && libItems.length === 0 && !selectedItem && (
        <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
          {libLoaded
            ? '가져올 수 있는 Risu 항목(.charx/.risum/.risup)이 없습니다. Uimori 네이티브 콘텐츠(작품·페르소나·모듈)와 네이티브 프리셋(창작·번역)은 Uimori 스튜디오 또는 Uimori MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요.'
            : '[서재 불러오기]를 누르면 실행 중인 Uimori의 Risu 봇·모듈·프리셋(.charx/.risum/.risup)을 가져와 Live Link 공방으로 바로 열 수 있습니다. Uimori 네이티브 콘텐츠(작품·페르소나·모듈)와 네이티브 프리셋(창작·번역)은 Uimori 스튜디오 또는 Uimori MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요.'}
        </p>
      )}
    </>
  );
}
