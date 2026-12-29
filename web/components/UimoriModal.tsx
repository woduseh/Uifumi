import { ChevronDown, ChevronRight, Radio, SearchCheck, Send } from 'lucide-react';
import { useMemo, useState } from 'react';
import type {
  ArtifactKind,
  UimoriConfig,
  UimoriLinkState,
  UimoriPushOptions,
  UimoriPushPreview,
} from '../lib/types';
import { liveLinkBlockReason } from '../lib/uimori';
import { Modal } from './Modal';
import { Select } from './Select';

interface UimoriModalProps {
  config: UimoriConfig;
  link: UimoriLinkState | null;
  liveLinkEnabled: boolean;
  hasEnvToken?: boolean;
  busy: boolean;
  hasWorkspace: boolean;
  docKind?: ArtifactKind;
  onToggleLiveLink: (enabled: boolean) => void;
  onPreviewPush?: (
    next: UimoriConfig,
    options: UimoriPushOptions,
  ) => Promise<UimoriPushPreview | null>;
  onSave: (next: UimoriConfig) => void;
  onSaveAndPush: (next: UimoriConfig, options?: UimoriPushOptions) => void;
  onClose: () => void;
}

export function UimoriModal({
  config,
  link,
  liveLinkEnabled,
  hasEnvToken = false,
  busy,
  hasWorkspace,
  docKind,
  onToggleLiveLink,
  onPreviewPush,
  onSave,
  onSaveAndPush,
  onClose,
}: UimoriModalProps) {
  const [url, setUrl] = useState(config.url);
  const [accessToken, setAccessToken] = useState(config.accessToken);
  const [createChat, setCreateChat] = useState(config.createChat);

  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [contentKind, setContentKind] = useState<'' | 'bot' | 'persona'>('');
  const [createNew, setCreateNew] = useState(false);
  const [targetId, setTargetId] = useState('');
  const [expectedRevision, setExpectedRevision] = useState('');
  const [keepRemoteAssets, setKeepRemoteAssets] = useState(false);
  const [allowEmptyAssets, setAllowEmptyAssets] = useState(false);
  const [forceRehash, setForceRehash] = useState(false);

  const [previewBusy, setPreviewBusy] = useState(false);
  const [previewResult, setPreviewResult] = useState<UimoriPushPreview | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);

  const blocked = liveLinkBlockReason(link?.persona_sync);

  const nextConfig: UimoriConfig = {
    url: url.trim() || 'http://127.0.0.1:4310',
    accessToken: accessToken.trim(),
    createChat,
  };

  const pushOptions = useMemo<UimoriPushOptions>(() => {
    const opts: UimoriPushOptions = {};
    if (createNew) opts.create_new = true;
    const trimmedTarget = targetId.trim();
    if (!createNew && trimmedTarget) opts.target_id = trimmedTarget;
    if (docKind === 'charx' && contentKind) opts.content_kind = contentKind;
    if (docKind !== 'risup') {
      if (keepRemoteAssets) opts.keep_remote_assets = true;
      if (allowEmptyAssets) opts.allow_empty_assets = true;
      if (forceRehash) opts.force_rehash = true;
    }
    const parsedRev = Number.parseInt(expectedRevision.trim(), 10);
    if (
      !createNew &&
      expectedRevision.trim() !== '' &&
      Number.isFinite(parsedRev) &&
      parsedRev > 0
    ) {
      opts.expected_revision = parsedRev;
    }
    return opts;
  }, [
    allowEmptyAssets,
    contentKind,
    createNew,
    docKind,
    expectedRevision,
    forceRehash,
    keepRemoteAssets,
    targetId,
  ]);

  const activeAdvancedCount = Object.keys(pushOptions).length;

  const clearPreview = () => {
    setPreviewResult(null);
    setPreviewError(null);
  };

  const handleRunPreview = async () => {
    if (!onPreviewPush) return;
    setPreviewBusy(true);
    setPreviewError(null);
    try {
      const res = await onPreviewPush(nextConfig, pushOptions);
      setPreviewResult(res);
    } catch (err) {
      setPreviewResult(null);
      setPreviewError(err instanceof Error ? err.message : String(err));
    } finally {
      setPreviewBusy(false);
    }
  };

  return (
    <Modal
      title="Uimori 연결 및 Live Link 설정"
      onClose={onClose}
      onSubmit={(e) => {
        e.preventDefault();
        if (hasWorkspace) {
          onSaveAndPush(nextConfig, activeAdvancedCount > 0 ? pushOptions : undefined);
        } else {
          onSave(nextConfig);
          onClose();
        }
      }}
      footer={
        <>
          <button
            type="button"
            className="btn-ghost"
            onClick={() => {
              onSave(nextConfig);
              onClose();
            }}
          >
            설정만 저장
          </button>
          {hasWorkspace && onPreviewPush && (
            <button
              type="button"
              className="btn-subtle"
              disabled={busy || previewBusy}
              onClick={() => void handleRunPreview()}
              title="서재에 쓰지 않고 대상 리비전과 변경 에셋 수를 미리 점검합니다 (dry_run)"
            >
              <SearchCheck size={14} />
              <span>{previewBusy ? '점검 중...' : '사전 점검'}</span>
            </button>
          )}
          {hasWorkspace && (
            <button type="submit" className="btn-primary" disabled={busy || previewBusy}>
              <Send size={14} />
              <span>{busy ? '반영 중...' : '저장 후 지금 반영'}</span>
            </button>
          )}
        </>
      }
    >
      <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
        새 항목은 Uimori가 지원하지 않는 기능이 있어도 등록하며, 해당 항목은 등록 후 알려드립니다.
        Risu 형식으로 저장된 항목은 <kbd>Ctrl+Shift+E</kbd>로 같은 ID에 변경 사항을 반영할 수
        있습니다.
      </p>

      {link && (
        <div className="diag-item diag-item-static">
          <div className="diag-head">
            <span style={{ fontWeight: 600 }}>
              <Radio size={13} style={{ verticalAlign: '-2px', marginRight: 5 }} />
              {blocked ? '등록됨' : '연결됨'} · {link.title}
            </span>
            <span className="diag-file">
              {link.resource_kind} · r{link.last_revision ?? 1}
            </span>
          </div>
          <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-muted)' }}>
            대상 ID: <code>{link.target_id}</code> ({link.base_url})
          </span>
        </div>
      )}

      <div className="field-row">
        <label htmlFor="uimori-url">Uimori 서버 주소</label>
        <input
          id="uimori-url"
          className="text-input mono"
          value={url}
          onChange={(e) => {
            setUrl(e.target.value);
            clearPreview();
          }}
          placeholder="예: http://127.0.0.1:4310 또는 https://uimori.example.ts.net"
        />
      </div>

      <div className="field-row">
        <label htmlFor="uimori-token">접속 토큰 (원격·인증 모드 사용 시에만 입력)</label>
        <input
          id="uimori-token"
          type="password"
          className="text-input mono"
          value={accessToken}
          onChange={(e) => {
            setAccessToken(e.target.value);
            clearPreview();
          }}
          placeholder={
            hasEnvToken
              ? '환경변수(UIMORI_ACCESS_TOKEN)가 자동 사용됩니다 (덮어쓸 때만 입력)'
              : '로컬 단독 실행 시 비워 두세요'
          }
        />
      </div>

      <label className="prop-check">
        <input
          type="checkbox"
          checked={createChat}
          onChange={(e) => {
            setCreateChat(e.target.checked);
            clearPreview();
          }}
        />
        <span>새 봇 등록 시 대화방 자동 생성</span>
      </label>

      {hasWorkspace && (
        <label className="prop-check">
          <input
            type="checkbox"
            checked={liveLinkEnabled && !blocked}
            disabled={Boolean(blocked)}
            onChange={(e) => onToggleLiveLink(e.target.checked)}
          />
          <span>
            {blocked ?? 'Live Link 사용 시 저장할 때마다 Uimori 서재에 자동으로 반영합니다.'}
          </span>
        </label>
      )}

      {hasWorkspace && (
        <div className="uimori-advanced-box">
          <button
            type="button"
            className="uimori-advanced-toggle"
            aria-expanded={advancedOpen}
            onClick={() => setAdvancedOpen((v) => !v)}
          >
            {advancedOpen ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
            <span>
              이번 반영 고급 옵션 (역할 · 대상 ID · 에셋 동기화 · 리비전)
              {activeAdvancedCount > 0 ? ` · ${activeAdvancedCount}개 지정됨` : ''}
            </span>
          </button>

          {advancedOpen && (
            <div className="uimori-advanced-body">
              <p className="uimori-advanced-hint">
                아래 옵션은 이번 수동 반영 및 사전 점검에만 적용되며, 자동 Live Link 설정은 바꾸지
                않습니다.
              </p>

              <div className="form-grid-2">
                {docKind === 'charx' && (
                  <div className="field-row">
                    <label htmlFor="uimori-content-kind">신규 등록 역할 (content_kind)</label>
                    <Select
                      id="uimori-content-kind"
                      ariaLabel="신규 등록 역할"
                      value={contentKind}
                      options={[
                        { value: '', label: '기본 (캐릭터 봇)' },
                        { value: 'bot', label: '캐릭터 봇 (bot)' },
                        { value: 'persona', label: '페르소나 (persona)' },
                      ]}
                      onChange={(val) => {
                        setContentKind(val as '' | 'bot' | 'persona');
                        clearPreview();
                      }}
                    />
                  </div>
                )}

                <div className="field-row">
                  <label htmlFor="uimori-target-id">대상 서재 ID 직접 지정 (target_id)</label>
                  <input
                    id="uimori-target-id"
                    className="text-input mono"
                    disabled={createNew}
                    value={targetId}
                    onChange={(e) => {
                      setTargetId(e.target.value);
                      clearPreview();
                    }}
                    placeholder={
                      link ? `비워 두면 ${link.target_id} 사용` : '기존 ID에 직접 반영 시 입력'
                    }
                  />
                </div>

                <div className="field-row">
                  <label htmlFor="uimori-expected-rev">기대 리비전 보호 (expected_revision)</label>
                  <input
                    id="uimori-expected-rev"
                    type="number"
                    min={1}
                    className="text-input mono"
                    disabled={createNew}
                    value={expectedRevision}
                    onChange={(e) => {
                      setExpectedRevision(e.target.value);
                      clearPreview();
                    }}
                    placeholder={
                      link?.last_revision
                        ? `예: ${link.last_revision} (불일치 시 차단)`
                        : '선택 입력'
                    }
                  />
                </div>
              </div>

              <div className="uimori-advanced-checks">
                <label className="prop-check">
                  <input
                    type="checkbox"
                    checked={createNew}
                    onChange={(e) => {
                      setCreateNew(e.target.checked);
                      clearPreview();
                    }}
                  />
                  <span>기존 연결을 무시하고 별도 신규 항목으로 등록 (create_new)</span>
                </label>

                {docKind !== 'risup' && (
                  <>
                    <label className="prop-check">
                      <input
                        type="checkbox"
                        checked={keepRemoteAssets}
                        onChange={(e) => {
                          setKeepRemoteAssets(e.target.checked);
                          if (e.target.checked) setAllowEmptyAssets(false);
                          clearPreview();
                        }}
                      />
                      <span>
                        원격 서재 에셋 유지 — 로컬 assets/ 전송 건너뛰기 (keep_remote_assets)
                      </span>
                    </label>
                    <label className="prop-check">
                      <input
                        type="checkbox"
                        checked={allowEmptyAssets}
                        disabled={keepRemoteAssets}
                        onChange={(e) => {
                          setAllowEmptyAssets(e.target.checked);
                          clearPreview();
                        }}
                      />
                      <span>
                        로컬 에셋이 비어 있을 때 원격 에셋 비우기 허용 (allow_empty_assets)
                      </span>
                    </label>
                    <label className="prop-check">
                      <input
                        type="checkbox"
                        checked={forceRehash}
                        disabled={keepRemoteAssets}
                        onChange={(e) => {
                          setForceRehash(e.target.checked);
                          clearPreview();
                        }}
                      />
                      <span>에셋 해시 캐시 무시하고 전체 재계산 (force_rehash)</span>
                    </label>
                  </>
                )}
              </div>
            </div>
          )}
        </div>
      )}

      {previewError && (
        <div className="notice-bar error" role="alert" style={{ borderRadius: 6 }}>
          <span>사전 점검 오류: {previewError}</span>
        </div>
      )}

      {previewResult && (
        <output className="diag-item diag-item-static">
          <div className="diag-head">
            <span className="diag-sev-ok">
              {previewResult.mode === 'in_place' ? '인플레이스 갱신 예정' : '신규 항목 등록 예정'} ·{' '}
              {previewResult.title}
            </span>
            <span className="diag-file">
              {previewResult.mode === 'in_place'
                ? `r${previewResult.remote_revision ?? 1}`
                : previewResult.byte_size !== undefined
                  ? `${(previewResult.byte_size / 1024).toFixed(1)} KB`
                  : previewResult.artifact_kind.toUpperCase()}
            </span>
          </div>
          <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-muted)' }}>
            {previewResult.mode === 'in_place' ? (
              <>
                대상 ID: <code>{previewResult.target_id}</code>
                {previewResult.changed_asset_count !== undefined && (
                  <>
                    {' '}
                    · 변경 에셋 {previewResult.changed_asset_count}개 (로컬{' '}
                    {previewResult.local_asset_count ?? 0} / 원격{' '}
                    {previewResult.remote_asset_count ?? 0}
                    {previewResult.keep_remote_assets ? ' · 원격 유지' : ''})
                  </>
                )}
              </>
            ) : (
              <>
                종류: <code>{previewResult.content_kind ?? previewResult.artifact_kind}</code>
                {previewResult.create_chat ? ' · 대화방 자동 생성' : ''}
              </>
            )}
          </span>
        </output>
      )}
    </Modal>
  );
}
