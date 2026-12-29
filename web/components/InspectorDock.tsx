import { CheckCircle2, Maximize2, RefreshCw, X } from 'lucide-react';
import { useMemo, useState } from 'react';
import { usePreviewSimulation } from '../hooks/usePreviewSimulation';
import { useResizablePane } from '../hooks/useResizablePane';
import type {
  DiagnosisReport,
  DiagnosticSeverity,
  InspectorTab,
  ThemeMode,
  WorkspaceDocument,
} from '../lib/types';
import { PreviewFrame } from './PreviewFrame';
import { ResizeHandle } from './ResizeHandle';
import { Select } from './Select';

interface InspectorDockProps {
  doc: WorkspaceDocument;
  diagnosis: DiagnosisReport | null;
  theme: ThemeMode;
  activeTab: InspectorTab;
  greetingIndex: number;
  onChangeTab: (tab: InspectorTab) => void;
  onChangeGreetingIndex: (idx: number) => void;
  onRefreshDiagnosis: () => void;
  onJumpFile: (file: string, line?: number) => void;
  onExpandPreview: () => void;
  onExpandDiagnostics: () => void;
  onClose: () => void;
}

const DOCK_CATEGORIES: Record<string, string> = {
  all: '전체',
  cbs: 'CBS',
  lua: 'Lua',
  regex: '정규식',
  lore: '로어북',
  assets: '에셋',
  variables: '변수',
  toggles: '토글',
  html: 'HTML',
  onboarding: '온보딩',
  manifest: '매니페스트',
};

const DOCK_SEVERITY_OPTIONS = [
  { value: 'all', label: '전체' },
  { value: 'error', label: '오류' },
  { value: 'warning', label: '경고' },
  { value: 'info', label: '정보' },
] as const;

function matchesDockCategory(section: string, category: string): boolean {
  if (category === 'all') return true;
  return section === category;
}

function severityMeta(sev: DiagnosticSeverity): { label: string; className: string } {
  if (sev === 'error') return { label: '오류', className: 'diag-sev-error' };
  if (sev === 'info') return { label: '정보', className: 'diag-sev-info' };
  return { label: '경고', className: 'diag-sev-warning' };
}

export function InspectorDock({
  doc,
  diagnosis,
  theme,
  activeTab,
  greetingIndex,
  onChangeTab,
  onChangeGreetingIndex,
  onRefreshDiagnosis,
  onJumpFile,
  onExpandPreview,
  onExpandDiagnostics,
  onClose,
}: InspectorDockProps) {
  const [viewport, setViewport] = useState<'desktop' | 'mobile'>('desktop');
  const [category, setCategory] = useState('all');
  const [severityFilter, setSeverityFilter] = useState<'all' | DiagnosticSeverity>('all');

  const dockPane = useResizablePane({
    storageKey: 'uifumi.pane.dock.v1',
    defaultWidth: 430,
    minWidth: 320,
    maxWidth: 680,
    direction: 'left',
  });

  const { safeIndex, simError, rendered } = usePreviewSimulation({
    doc,
    greetingIndex,
    enabled: activeTab === 'preview',
  });

  const findings = diagnosis?.findings ?? [];
  const visibleCategories = useMemo(() => {
    const hasOnboarding = doc.kind === 'charx' || findings.some((f) => f.section === 'onboarding');
    const hasManifest = findings.some((f) => f.section === 'manifest');
    return Object.entries(DOCK_CATEGORIES).filter(([key]) => {
      if (key === 'onboarding') return hasOnboarding;
      if (key === 'manifest') return hasManifest;
      return true;
    });
  }, [doc.kind, findings]);

  const effectiveCategory = visibleCategories.some(([k]) => k === category) ? category : 'all';

  const filteredFindings = useMemo(
    () =>
      findings.filter(
        (f) =>
          matchesDockCategory(f.section, effectiveCategory) &&
          (severityFilter === 'all' || f.severity === severityFilter),
      ),
    [findings, effectiveCategory, severityFilter],
  );
  const errorCount = diagnosis?.error_count ?? 0;
  const issueCount = errorCount + (diagnosis?.warning_count ?? 0);

  return (
    <div className="right-dock-wrap">
      <ResizeHandle label="우측 인스펙터 폭 조절" {...dockPane.handleProps} />

      <aside
        className="right-dock"
        style={{ width: dockPane.width }}
        aria-label="실시간 미리보기 및 진단 인스펙터"
      >
        <div className="dock-header">
          <div className="segmented" role="tablist" aria-label="인스펙터 탭">
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={activeTab === 'preview'}
              onClick={() => onChangeTab('preview')}
            >
              미리보기
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={activeTab === 'diagnostics'}
              onClick={() => onChangeTab('diagnostics')}
            >
              <span>진단</span>
              {issueCount > 0 && (
                <span className={`header-diag-count${errorCount > 0 ? ' has-error' : ''}`}>
                  {issueCount}
                </span>
              )}
            </button>
          </div>

          <div className="header-cluster">
            <button
              type="button"
              className="btn-ghost btn-compact"
              onClick={activeTab === 'preview' ? onExpandPreview : onExpandDiagnostics}
              title={
                activeTab === 'preview'
                  ? '전체화면 미리보기로 크게 보기 (F5)'
                  : '전체화면 진단 및 시뮬레이션실 열기 (F6)'
              }
            >
              <Maximize2 size={14} />
              <span>크게 보기</span>
            </button>
            <button
              type="button"
              className="icon-mini"
              aria-label="인스펙터 닫기"
              onClick={onClose}
            >
              <X size={16} />
            </button>
          </div>
        </div>

        {activeTab === 'preview' ? (
          <div className="dock-body">
            <div className="master-toolbar-row" style={{ justifyContent: 'space-between' }}>
              <Select
                ariaLabel="미리볼 인사말"
                style={{ maxWidth: 210 }}
                value={String(safeIndex)}
                options={[
                  { value: '-1', label: '첫 메시지' },
                  ...doc.greetings.map((_, idx) => ({
                    value: String(idx),
                    label: `대체 인사말 ${idx + 1}`,
                  })),
                ]}
                onChange={(val) => onChangeGreetingIndex(Number(val))}
              />

              <div className="segmented" role="tablist" aria-label="미리보기 화면 폭">
                <button
                  type="button"
                  role="tab"
                  className="segmented-item"
                  aria-selected={viewport === 'desktop'}
                  onClick={() => setViewport('desktop')}
                >
                  넓게
                </button>
                <button
                  type="button"
                  role="tab"
                  className="segmented-item"
                  aria-selected={viewport === 'mobile'}
                  onClick={() => setViewport('mobile')}
                >
                  모바일
                </button>
              </div>
            </div>

            {simError && (
              <div className="notice-bar error" role="alert" style={{ borderRadius: 6 }}>
                <span>미리보기 시뮬레이션 오류: {simError}</span>
              </div>
            )}

            <div className={`preview-stage${viewport === 'mobile' ? ' mobile-width' : ''}`}>
              <PreviewFrame
                title="실시간 미리보기 독"
                html={rendered.html}
                rawCss={rendered.rawCss}
                theme={theme}
                layout={viewport === 'mobile' ? 'mobile' : 'dock'}
              />
            </div>
          </div>
        ) : (
          <div className="dock-body">
            <div className="dock-diag-toolbar">
              <div className="diag-filter-scroll">
                <div className="segmented" role="tablist" aria-label="진단 분류 필터">
                  {visibleCategories.map(([key, label]) => (
                    <button
                      key={key}
                      type="button"
                      role="tab"
                      className="segmented-item"
                      aria-selected={effectiveCategory === key}
                      onClick={() => setCategory(key)}
                    >
                      {label}
                    </button>
                  ))}
                </div>
              </div>
              <Select
                ariaLabel="심각도 필터"
                style={{ width: 74, height: 30, flexShrink: 0 }}
                value={severityFilter}
                options={DOCK_SEVERITY_OPTIONS}
                onChange={(val) => setSeverityFilter(val as 'all' | DiagnosticSeverity)}
              />
              <button
                type="button"
                className="icon-mini"
                aria-label="진단 다시 검사"
                title="진단 다시 검사"
                onClick={onRefreshDiagnosis}
              >
                <RefreshCw size={14} />
              </button>
            </div>

            <div className="diag-list-wrap" style={{ flex: 1, overflowY: 'auto' }}>
              {filteredFindings.length === 0 ? (
                <div className="empty-state">
                  <CheckCircle2 size={22} className="empty-state-ok" aria-hidden="true" />
                  <span>
                    {effectiveCategory === 'all' && severityFilter === 'all'
                      ? '발견된 정적 오류나 경고가 없습니다.'
                      : '선택한 필터 조건에 해당하는 항목이 없습니다.'}
                  </span>
                </div>
              ) : (
                filteredFindings.map((f, idx) => {
                  const sev = severityMeta(f.severity);
                  return (
                    <button
                      key={`${f.file}-${f.line}-${f.code}-${idx}`}
                      type="button"
                      className="diag-item"
                      onClick={() => onJumpFile(f.file, f.line)}
                    >
                      <div className="diag-head">
                        <span className={sev.className}>
                          {sev.label} · {f.code}
                        </span>
                        <span className="diag-file">
                          {f.file}:{f.line}
                        </span>
                      </div>
                      <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-primary)' }}>
                        {f.message}
                      </span>
                    </button>
                  );
                })
              )}
            </div>

            <div className="dock-diag-footer">
              <span className="var-jump-label">변수 일괄 변경 · 왕복 점검 · 시뮬레이션</span>
              <button
                type="button"
                className="btn-subtle btn-compact"
                onClick={onExpandDiagnostics}
              >
                진단실 크게 열기 (F6)
              </button>
            </div>
          </div>
        )}
      </aside>
    </div>
  );
}
