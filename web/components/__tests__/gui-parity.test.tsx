// @vitest-environment jsdom
import { act } from 'react';
import { type Root, createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DiagnosisReport, WorkspaceDocument } from '../../lib/types';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../CodeEditor', () => ({
  CodeEditor: ({ value, onChange }: { value: string; onChange: (v: string) => void }) => (
    <textarea
      data-testid="mock-code-editor"
      value={value}
      onChange={(e) => onChange(e.target.value)}
    />
  ),
}));

const apiMocks = vi.hoisted(() => ({
  simulateWorkspace: vi.fn(),
  simulateSingleRegex: vi.fn(),
  doctorTarget: vi.fn(),
  renameVariable: vi.fn(),
  runWorkspaceTests: vi.fn(),
  listUimoriLibrary: vi.fn(),
  deleteAsset: vi.fn(),
  deleteAssetsBatch: vi.fn(),
  importAssetFiles: vi.fn(),
  importAssetBytes: vi.fn(),
  optimizeAssetsWebp: vi.fn(),
  renameAsset: vi.fn(),
  pickAssetFiles: vi.fn(),
  isTauriRuntime: vi.fn(() => false),
}));

vi.mock('../../lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/api')>();
  return {
    ...actual,
    simulateWorkspace: apiMocks.simulateWorkspace,
    simulateSingleRegex: apiMocks.simulateSingleRegex,
    doctorTarget: apiMocks.doctorTarget,
    renameVariable: apiMocks.renameVariable,
    runWorkspaceTests: apiMocks.runWorkspaceTests,
    listUimoriLibrary: apiMocks.listUimoriLibrary,
    deleteAsset: apiMocks.deleteAsset,
    deleteAssetsBatch: apiMocks.deleteAssetsBatch,
    importAssetFiles: apiMocks.importAssetFiles,
    importAssetBytes: apiMocks.importAssetBytes,
    optimizeAssetsWebp: apiMocks.optimizeAssetsWebp,
    renameAsset: apiMocks.renameAsset,
    pickAssetFiles: apiMocks.pickAssetFiles,
    isTauriRuntime: apiMocks.isTauriRuntime,
  };
});

import { AssetsStudio } from '../AssetsStudio';
import { DiagnosticsWorkspace } from '../DiagnosticsWorkspace';
import { InspectorDock } from '../InspectorDock';
import { RegexRulePane } from '../RegexRulePane';
import { UimoriModal } from '../UimoriModal';
import { UimoriPullForm } from '../UimoriPullForm';

function makeDoc(overrides: Partial<WorkspaceDocument> = {}): WorkspaceDocument {
  return {
    workspace_dir: 'C:/work/bot',
    kind: 'charx',
    manifest: { name: 'Bot', tags: [] },
    description: 'desc',
    first_message: 'Hello {{user}}',
    scenario: '',
    personality: '',
    global_note: '',
    creator_notes: '',
    example_message: '',
    variables: 'hp=100\n',
    toggles: 'opt=옵션=toggle\n',
    background_html: '',
    greetings: [
      { id: 'g1', file_path: 'greetings/01.md', title: '아침 인사', content: 'Good morning' },
    ],
    lorebook: [],
    lua_triggers: [],
    regex_scripts: [],
    trigger_scripts: [],
    prompts: [],
    assets: [
      {
        name: 'hero',
        aliases: ['protagonist'],
        ext: 'png',
        path: 'assets/icon/hero.png',
        size_bytes: 1024,
        is_icon: true,
      },
      {
        name: 'castle',
        aliases: ['fortress'],
        ext: 'webp',
        path: 'assets/background/castle.webp',
        size_bytes: 2048,
        is_icon: false,
      },
      {
        name: 'bgm',
        aliases: [],
        ext: 'mp3',
        path: 'assets/other/bgm.mp3',
        size_bytes: 4096,
        is_icon: false,
      },
    ],
    ...overrides,
  };
}

function setInputValue(el: HTMLInputElement | HTMLTextAreaElement | null, value: string) {
  expect(el).not.toBeNull();
  if (!el) return;
  const proto =
    el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event('input', { bubbles: true }));
}

async function chooseSelectOption(
  rootEl: HTMLElement,
  triggerSelector: string,
  optionLabelMatch: string,
) {
  const trigger = rootEl.querySelector<HTMLButtonElement>(triggerSelector);
  expect(trigger).not.toBeNull();
  await act(async () => {
    trigger?.click();
  });
  const menuItems = Array.from(
    document.body.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]'),
  );
  const target = menuItems.find((b) => b.textContent?.includes(optionLabelMatch));
  expect(target).toBeDefined();
  await act(async () => {
    target?.click();
  });
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.clearAllMocks();
  apiMocks.isTauriRuntime.mockReturnValue(false);
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  container.remove();
  vi.useRealTimers();
});

describe('GUI parity with MCP features', () => {
  it('filters onboarding/manifest sections and severity in DiagnosticsWorkspace and InspectorDock', async () => {
    const doc = makeDoc();
    const diagnosis: DiagnosisReport = {
      ok: false,
      error_count: 1,
      warning_count: 2,
      findings: [
        {
          severity: 'error',
          code: 'OB_ERR',
          section: 'onboarding',
          file: 'onboarding/config.yaml',
          line: 1,
          column: 1,
          message: '온보딩 필수 오류',
        },
        {
          severity: 'warning',
          code: 'OB_WARN',
          section: 'onboarding',
          file: 'onboarding/index.html',
          line: 3,
          column: 1,
          message: '온보딩 HTML 경고',
        },
        {
          severity: 'warning',
          code: 'MAN_WARN',
          section: 'manifest',
          file: 'uifumi.yaml',
          line: 1,
          column: 1,
          message: '매니페스트 경고',
        },
      ],
      var_references: {},
    };

    await act(async () => {
      root.render(
        <DiagnosticsWorkspace
          doc={doc}
          diagnosis={diagnosis}
          onClose={vi.fn()}
          onSwitchToDock={vi.fn()}
          onRefreshDiagnosis={vi.fn()}
          onFlushSave={vi.fn().mockResolvedValue(true)}
          onSyncDocument={vi.fn().mockResolvedValue(undefined)}
          onNotify={vi.fn()}
          onJumpFile={vi.fn()}
        />,
      );
    });

    const tabs = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const onboardingTab = tabs.find((t) => t.textContent === '온보딩');
    const manifestTab = tabs.find((t) => t.textContent === '매니페스트');
    expect(onboardingTab).toBeDefined();
    expect(manifestTab).toBeDefined();

    await act(async () => {
      onboardingTab?.click();
    });
    expect(container.textContent).toContain('온보딩 필수 오류');
    expect(container.textContent).toContain('온보딩 HTML 경고');
    expect(container.textContent).not.toContain('매니페스트 경고');

    await chooseSelectOption(container, 'button[aria-label="진단 심각도 필터"]', '오류만');
    expect(container.textContent).toContain('온보딩 필수 오류');
    expect(container.textContent).not.toContain('온보딩 HTML 경고');

    await act(async () => {
      root.render(
        <InspectorDock
          doc={doc}
          diagnosis={diagnosis}
          theme="light"
          activeTab="diagnostics"
          greetingIndex={-1}
          onChangeTab={vi.fn()}
          onChangeGreetingIndex={vi.fn()}
          onRefreshDiagnosis={vi.fn()}
          onJumpFile={vi.fn()}
          onExpandPreview={vi.fn()}
          onExpandDiagnostics={vi.fn()}
          onClose={vi.fn()}
        />,
      );
    });

    const dockTabs = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    const dockManifest = dockTabs.find((t) => t.textContent === '매니페스트');
    expect(dockManifest).toBeDefined();
    await act(async () => {
      dockManifest?.click();
    });
    expect(container.textContent).toContain('매니페스트 경고');
    expect(container.textContent).not.toContain('온보딩 필수 오류');
  });

  it('sends advanced simulation controls and lets users compare output stages', async () => {
    const doc = makeDoc();
    apiMocks.simulateWorkspace.mockResolvedValueOnce({
      active_lore: [],
      before_text: 'raw stage',
      after_lua: 'lua stage',
      after_cbs: 'cbs stage',
      after_regex: 'regex stage',
      applied_regex: ['r1'],
      lua_logs: [],
      trigger_traces: [],
      resolved_variables: { hp: '55' },
      estimated_tokens: 12,
    });

    await act(async () => {
      root.render(
        <DiagnosticsWorkspace
          doc={doc}
          diagnosis={{
            ok: true,
            error_count: 0,
            warning_count: 0,
            findings: [],
            var_references: {},
          }}
          onClose={vi.fn()}
          onSwitchToDock={vi.fn()}
          onRefreshDiagnosis={vi.fn()}
          onFlushSave={vi.fn().mockResolvedValue(true)}
          onSyncDocument={vi.fn().mockResolvedValue(undefined)}
          onNotify={vi.fn()}
          onJumpFile={vi.fn()}
        />,
      );
    });

    const advBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
      b.textContent?.includes('고급 조건'),
    );
    await act(async () => {
      advBtn?.click();
    });

    await act(async () => {
      setInputValue(container.querySelector<HTMLInputElement>('#diag-sim-msg'), '안녕');
      setInputValue(container.querySelector<HTMLInputElement>('#diag-sim-user'), '재연');
      setInputValue(container.querySelector<HTMLInputElement>('#diag-sim-depth'), '4');
      setInputValue(container.querySelector<HTMLInputElement>('#diag-sim-seed'), '42');
      setInputValue(container.querySelector<HTMLInputElement>('#diag-sim-llm-mock'), 'mocked');
      setInputValue(container.querySelector<HTMLTextAreaElement>('#diag-sim-persona'), '기사');
      setInputValue(container.querySelector<HTMLTextAreaElement>('#diag-sim-author'), '진지하게');
      setInputValue(container.querySelector<HTMLInputElement>('#diag-var-hp'), '55');
    });

    const recursionCheck = Array.from(
      container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
    ).find((c) => c.parentElement?.textContent?.includes('재귀 스캔'));
    await act(async () => {
      recursionCheck?.click();
    });

    const addTurnBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(
      (b) => b.textContent?.includes('턴 추가'),
    );
    await act(async () => {
      addTurnBtn?.click();
    });
    const turnInput = container.querySelector<HTMLInputElement>('input[aria-label="이력 1 내용"]');
    await act(async () => {
      setInputValue(turnInput, '이전 발화');
    });

    const runBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
      b.textContent?.includes('시뮬레이션 실행'),
    );
    await act(async () => {
      runBtn?.click();
    });

    expect(apiMocks.simulateWorkspace).toHaveBeenCalledTimes(1);
    const req = apiMocks.simulateWorkspace.mock.calls[0][1];
    expect(req).toMatchObject({
      message: '안녕',
      user_name: '재연',
      scan_depth: 4,
      enable_recursion: true,
      seed: 42,
      llm_mock: 'mocked',
      persona_prompt: '기사',
      author_note: '진지하게',
      variables: { hp: '55' },
      chat_history: [{ role: 'user', content: '이전 발화' }],
    });

    expect(container.textContent).toContain('regex stage');
    const luaStageTab = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[role="tab"]'),
    ).find((t) => t.textContent?.startsWith('Lua 후'));
    await act(async () => {
      luaStageTab?.click();
    });
    expect(container.textContent).toContain('lua stage');
  });

  it('forwards variable and toggle overrides from RegexRulePane', async () => {
    vi.useFakeTimers();
    const doc = makeDoc();
    apiMocks.simulateSingleRegex.mockResolvedValue({ output: 'ok-override' });

    await act(async () => {
      root.render(
        <RegexRulePane
          doc={doc}
          activeRegex={{
            id: 'rx1',
            file_path: 'scripts/regex/r1.yaml',
            comment: 'rule',
            type: 'editdisplay',
            flag: 'g',
            able_flag: true,
            in: 'hi',
            out: '{{user}}:{{getvar::hp}}',
          }}
          onUpdate={vi.fn()}
          onJumpFile={vi.fn()}
        />,
      );
    });

    const condBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
      b.textContent?.includes('조건'),
    );
    await act(async () => {
      condBtn?.click();
    });

    await act(async () => {
      setInputValue(container.querySelector<HTMLInputElement>('#rx-test-in'), 'hi');
      setInputValue(container.querySelector<HTMLInputElement>('#rx-test-user'), 'Nia');
      setInputValue(container.querySelector<HTMLTextAreaElement>('#rx-test-vars'), 'hp=77');
      setInputValue(container.querySelector<HTMLTextAreaElement>('#rx-test-toggles'), 'opt=1');
      await vi.advanceTimersByTimeAsync(250);
    });

    expect(apiMocks.simulateSingleRegex).toHaveBeenCalledWith(
      doc.workspace_dir,
      expect.anything(),
      'hi',
      'Nia',
      expect.anything(),
      { variables: { hp: '77' }, toggles: { opt: '1' } },
    );
    expect(container.textContent).toContain('ok-override');
  });

  it('supports UimoriModal advanced options, dry-run preview, and UimoriPullForm ID/kind filters', async () => {
    const onPreviewPush = vi.fn().mockResolvedValue({
      dry_run: true,
      mode: 'create_new',
      artifact_kind: 'charx',
      content_kind: 'persona',
      title: 'Bot',
      byte_size: 2048,
      create_chat: false,
    });
    const onSaveAndPush = vi.fn();

    await act(async () => {
      root.render(
        <UimoriModal
          config={{ url: 'http://127.0.0.1:4310', accessToken: '', createChat: true }}
          link={{
            title: 'Bot',
            base_url: 'http://127.0.0.1:4310',
            resource_kind: 'content',
            target_id: 'bot-1',
            last_revision: 3,
            asset_hashes: {},
          }}
          liveLinkEnabled={false}
          busy={false}
          hasWorkspace
          docKind="charx"
          onToggleLiveLink={vi.fn()}
          onPreviewPush={onPreviewPush}
          onSave={vi.fn()}
          onSaveAndPush={onSaveAndPush}
          onClose={vi.fn()}
        />,
      );
    });

    const advToggle = container.querySelector<HTMLButtonElement>('.uimori-advanced-toggle');
    await act(async () => {
      advToggle?.click();
    });

    await chooseSelectOption(container, '#uimori-content-kind', '페르소나');
    const createNewCheck = Array.from(
      container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
    ).find((c) => c.parentElement?.textContent?.includes('create_new'));
    await act(async () => {
      createNewCheck?.click();
    });

    const previewBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(
      (b) => b.textContent?.includes('사전 점검'),
    );
    await act(async () => {
      previewBtn?.click();
    });

    expect(onPreviewPush).toHaveBeenCalledWith(
      expect.objectContaining({ url: 'http://127.0.0.1:4310' }),
      expect.objectContaining({ content_kind: 'persona', create_new: true }),
    );
    expect(container.textContent).toContain('신규 항목 등록 예정');
    expect(container.textContent).toContain('2.0 KB');

    const submitBtn = container.querySelector<HTMLButtonElement>('button[type="submit"]');
    await act(async () => {
      submitBtn?.click();
    });
    expect(onSaveAndPush).toHaveBeenCalledWith(
      expect.objectContaining({ url: 'http://127.0.0.1:4310' }),
      expect.objectContaining({ content_kind: 'persona', create_new: true }),
    );

    // UimoriPullForm ID search and resource_kind filter
    apiMocks.listUimoriLibrary.mockResolvedValueOnce([
      {
        resource_kind: 'content',
        artifact_kind: 'charx',
        id: 'bot_alpha_99',
        revision: 2,
        title: 'Alpha Bot',
        subtitle: 'bot',
      },
      {
        resource_kind: 'prompt-preset',
        artifact_kind: 'risup',
        id: 'preset_beta_77',
        revision: 1,
        title: 'Beta Preset',
        subtitle: 'preset',
      },
    ]);

    await act(async () => {
      root.render(
        <UimoriPullForm
          nativeDialog={false}
          url="http://127.0.0.1:4310"
          token=""
          selectedItem={null}
          pullDir=""
          onChangeUrl={vi.fn()}
          onChangeToken={vi.fn()}
          onSelectItem={vi.fn()}
          onChangePullDir={vi.fn()}
          onBrowseDir={vi.fn()}
        />,
      );
    });

    const loadBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
      b.textContent?.includes('서재 불러오기'),
    );
    await act(async () => {
      loadBtn?.click();
    });

    const presetTab = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[role="tab"]'),
    ).find((t) => t.textContent === '프리셋');
    await act(async () => {
      presetTab?.click();
    });
    expect(container.textContent).toContain('Beta Preset');
    expect(container.textContent).not.toContain('Alpha Bot');

    const allTab = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]')).find(
      (t) => t.textContent === '전체',
    );
    await act(async () => {
      allTab?.click();
    });
    await act(async () => {
      setInputValue(container.querySelector<HTMLInputElement>('#pull-filter'), 'bot_alpha_99');
    });
    expect(container.textContent).toContain('Alpha Bot');
    expect(container.textContent).not.toContain('Beta Preset');
  });

  it('supports AssetsStudio alias search, subdir filter/import, full preview modal, and batch delete', async () => {
    const doc = makeDoc();
    apiMocks.isTauriRuntime.mockReturnValue(true);
    apiMocks.pickAssetFiles.mockResolvedValueOnce(['C:/tmp/new-icon.png']);
    apiMocks.importAssetFiles.mockResolvedValueOnce({
      imported: ['assets/icon/new-icon.png'],
      converted_webp: 0,
      saved_bytes: 0,
      document: doc,
    });
    apiMocks.deleteAssetsBatch.mockResolvedValueOnce({
      ok: true,
      count: 2,
      paths: ['assets/icon/hero.png', 'assets/background/castle.webp'],
      document: makeDoc({ assets: [doc.assets[2]] }),
    });

    await act(async () => {
      root.render(
        <AssetsStudio
          doc={doc}
          convertWebpOnImport={false}
          webpLossless={false}
          onChangeConvertWebp={vi.fn()}
          onChangeWebpLossless={vi.fn()}
          onFlushSave={vi.fn().mockResolvedValue(true)}
          onSyncDocument={vi.fn().mockResolvedValue(undefined)}
          onNotify={vi.fn()}
        />,
      );
    });

    // Alias search
    const searchInput = container.querySelector<HTMLInputElement>('input[aria-label="에셋 검색"]');
    await act(async () => {
      setInputValue(searchInput, 'protagonist');
    });
    expect(container.textContent).toContain('hero.png');
    expect(container.textContent).not.toContain('castle.webp');

    await act(async () => {
      setInputValue(searchInput, '');
    });

    // Subdir import selector
    await chooseSelectOption(container, 'button[aria-label="에셋 입고 하위 폴더"]', 'assets/icon/');
    const addBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
      b.textContent?.includes('에셋 추가'),
    );
    await act(async () => {
      addBtn?.click();
    });
    expect(apiMocks.importAssetFiles).toHaveBeenCalledWith(
      doc.workspace_dir,
      ['C:/tmp/new-icon.png'],
      false,
      'icon',
      false,
    );

    // Full preview modal
    const previewTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="hero.png 원본 미리보기"]',
    );
    await act(async () => {
      previewTrigger?.click();
    });
    expect(container.querySelector('.asset-preview-img')).not.toBeNull();
    expect(container.textContent).toContain('protagonist');
    const closePreviewBtn = Array.from(
      container.querySelectorAll<HTMLButtonElement>('button'),
    ).find((b) => b.textContent === '닫기');
    await act(async () => {
      closePreviewBtn?.click();
    });

    // Batch selection and delete
    const checkHero = container.querySelector<HTMLInputElement>(
      'input[aria-label="hero.png 선택"]',
    );
    const checkCastle = container.querySelector<HTMLInputElement>(
      'input[aria-label="castle.webp 선택"]',
    );
    await act(async () => {
      checkHero?.click();
      checkCastle?.click();
    });

    const batchDeleteBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(
      (b) => b.textContent?.includes('선택 삭제 (2)'),
    );
    await act(async () => {
      batchDeleteBtn?.click();
    });

    const confirmBtn = Array.from(container.querySelectorAll<HTMLButtonElement>('button')).find(
      (b) => b.textContent?.includes('2개 영구 삭제'),
    );
    await act(async () => {
      confirmBtn?.click();
    });

    expect(apiMocks.deleteAssetsBatch).toHaveBeenCalledWith(doc.workspace_dir, [
      'assets/icon/hero.png',
      'assets/background/castle.webp',
    ]);
  });
});
