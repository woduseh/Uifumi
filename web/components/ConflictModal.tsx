import { AlertTriangle, Check, FileWarning, RotateCcw } from 'lucide-react';
import { useMemo, useState } from 'react';
import type { SaveConflict } from '../lib/types';
import { Modal } from './Modal';

interface ConflictModalProps {
  conflicts: SaveConflict[];
  busy: boolean;
  onKeepOurs: (paths: string[]) => Promise<void>;
  onAcceptDisk: (paths: string[]) => Promise<void>;
  onClose: () => void;
}

interface DiffLine {
  kind: 'same' | 'del' | 'add';
  text: string;
}

interface SimpleDiffResult {
  lines: DiffLine[];
  truncated: boolean;
}

function buildSimpleLineDiff(leftText: string, rightText: string): SimpleDiffResult {
  const a = leftText.split('\n');
  const b = rightText.split('\n');
  const MAX_CELLS = 160_000;
  if (a.length * b.length > MAX_CELLS) {
    return {
      truncated: true,
      lines: [
        ...a.slice(0, 120).map((text): DiffLine => ({ kind: 'del', text })),
        ...b.slice(0, 120).map((text): DiffLine => ({ kind: 'add', text })),
      ],
    };
  }

  const m = a.length;
  const n = b.length;
  const dp = new Uint32Array((m + 1) * (n + 1));
  for (let i = m - 1; i >= 0; i -= 1) {
    for (let j = n - 1; j >= 0; j -= 1) {
      if (a[i] === b[j]) {
        dp[i * (n + 1) + j] = dp[(i + 1) * (n + 1) + (j + 1)] + 1;
      } else {
        const down = dp[(i + 1) * (n + 1) + j];
        const right = dp[i * (n + 1) + (j + 1)];
        dp[i * (n + 1) + j] = down >= right ? down : right;
      }
    }
  }

  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (a[i] === b[j]) {
      out.push({ kind: 'same', text: a[i] });
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * (n + 1) + j] >= dp[i * (n + 1) + (j + 1)]) {
      out.push({ kind: 'del', text: a[i] });
      i += 1;
    } else {
      out.push({ kind: 'add', text: b[j] });
      j += 1;
    }
  }
  while (i < m) {
    out.push({ kind: 'del', text: a[i] });
    i += 1;
  }
  while (j < n) {
    out.push({ kind: 'add', text: b[j] });
    j += 1;
  }
  return { lines: out, truncated: false };
}

export function ConflictModal({
  conflicts,
  busy,
  onKeepOurs,
  onAcceptDisk,
  onClose,
}: ConflictModalProps) {
  const [selectedPath, setSelectedPath] = useState<string>(() => conflicts[0]?.path ?? '');
  const [diffMode, setDiffMode] = useState<'disk_vs_ours' | 'base_vs_disk' | 'side_by_side'>(
    'disk_vs_ours',
  );

  const active = useMemo(
    () => conflicts.find((c) => c.path === selectedPath) ?? conflicts[0] ?? null,
    [conflicts, selectedPath],
  );

  const diffResult = useMemo<SimpleDiffResult>(() => {
    if (!active || diffMode === 'side_by_side') return { lines: [], truncated: false };
    if (diffMode === 'base_vs_disk') {
      return buildSimpleLineDiff(active.baseline, active.disk);
    }
    return buildSimpleLineDiff(active.disk, active.ours);
  }, [active, diffMode]);

  const allPaths = useMemo(() => conflicts.map((c) => c.path), [conflicts]);

  if (!active) return null;

  return (
    <Modal
      title={`외부 편집 충돌 해결 (${conflicts.length}건)`}
      titleIcon={<AlertTriangle size={17} className="conflict-icon" />}
      wide
      onClose={onClose}
      footer={
        <>
          <button
            type="button"
            className="btn-ghost"
            disabled={busy}
            onClick={() => void onAcceptDisk(allPaths)}
          >
            <RotateCcw size={14} />
            <span>모두 디스크 버전 채택</span>
          </button>
          <button
            type="button"
            className="btn-subtle"
            disabled={busy}
            onClick={() => void onKeepOurs(allPaths)}
          >
            <Check size={14} />
            <span>모두 내 편집 유지</span>
          </button>
          <button type="button" className="btn-primary" onClick={onClose}>
            닫기
          </button>
        </>
      }
    >
      <p className="modal-lead">
        외부 AI 에이전트나 다른 편집기가 디스크의 파일을 수정해 자동 덮어쓰기를 중단했습니다. 파일별
        차이를 확인한 뒤 채택할 버전을 선택하세요.
      </p>

      <div className="conflict-layout">
        <nav className="conflict-file-list" aria-label="충돌 파일 목록">
          {conflicts.map((item) => (
            <button
              key={item.path}
              type="button"
              aria-current={item.path === active.path ? 'true' : undefined}
              className={`conflict-file-btn${item.path === active.path ? ' active' : ''}`}
              onClick={() => setSelectedPath(item.path)}
            >
              <FileWarning size={14} />
              <span className="conflict-file-name" title={item.path}>
                {item.path}
              </span>
            </button>
          ))}
        </nav>

        <div className="conflict-detail">
          <div className="conflict-detail-bar">
            <div className="segmented" role="tablist" aria-label="충돌 비교 방식">
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={diffMode === 'disk_vs_ours'}
                onClick={() => setDiffMode('disk_vs_ours')}
              >
                디스크 vs 내 편집
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={diffMode === 'base_vs_disk'}
                onClick={() => setDiffMode('base_vs_disk')}
              >
                기준 vs 디스크
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={diffMode === 'side_by_side'}
                onClick={() => setDiffMode('side_by_side')}
              >
                나란히 보기
              </button>
            </div>

            <div className="header-cluster">
              <button
                type="button"
                className="btn-ghost btn-compact"
                disabled={busy}
                onClick={() => void onAcceptDisk([active.path])}
              >
                <RotateCcw size={13} />
                <span>디스크 채택</span>
              </button>
              <button
                type="button"
                className="btn-primary btn-compact"
                disabled={busy}
                onClick={() => void onKeepOurs([active.path])}
              >
                <Check size={13} />
                <span>내 편집 유지</span>
              </button>
            </div>
          </div>

          {active.disk_deleted && (
            <div className="conflict-note">디스크에서 이 파일이 외부에 의해 삭제되었습니다.</div>
          )}
          {active.ours_deleted && (
            <div className="conflict-note">
              스튜디오에서 삭제한 파일이지만 외부에서 내용이 수정되었습니다.
            </div>
          )}

          {diffMode === 'side_by_side' ? (
            <div className="conflict-side-grid">
              <div className="conflict-pane">
                <div className="conflict-pane-title">디스크 버전 (외부 변경)</div>
                <pre className="conflict-code">{active.disk || '(비어 있음)'}</pre>
              </div>
              <div className="conflict-pane">
                <div className="conflict-pane-title">내 편집 버전 (스튜디오)</div>
                <pre className="conflict-code">{active.ours || '(삭제됨)'}</pre>
              </div>
            </div>
          ) : (
            <div className="conflict-diff-box" aria-label="줄 단위 차이">
              <div className="conflict-diff-legend">
                {diffMode === 'disk_vs_ours'
                  ? '- 디스크 버전  /  + 내 편집 버전'
                  : '- 저장 기준(baseline)  /  + 디스크 외부 변경'}
              </div>
              {diffResult.truncated && (
                <div className="conflict-note">
                  파일이 커서 줄 단위 비교의 앞부분(각 120줄)만 요약 표시합니다. 전체 원문 비교는
                  &lsquo;나란히 보기&rsquo; 탭을 이용해 주세요.
                </div>
              )}
              <pre className="conflict-diff-pre">
                {diffResult.lines.map((line, idx) => (
                  <div key={idx} className={`conflict-line ${line.kind}`}>
                    <span className="conflict-gutter">
                      {line.kind === 'add' ? '+' : line.kind === 'del' ? '-' : ' '}
                    </span>
                    <span>{line.text}</span>
                  </div>
                ))}
              </pre>
            </div>
          )}
        </div>
      </div>
    </Modal>
  );
}
