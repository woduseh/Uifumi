import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { computeWorkspacePatches } from './doc-diff';
import type {
  ArtifactKind,
  AssetBatchDeleteReport,
  AssetImportReport,
  AssetRenameReport,
  DiagnosisReport,
  DiffReport,
  PackReport,
  PatchWorkspaceResponse,
  RegexItem,
  RenameScope,
  RoundtripReport,
  RpcRequest,
  SaveConflict,
  SimulateRequest,
  SimulateResult,
  TestSuiteReport,
  UimoriDeepLink,
  UimoriLibraryItem,
  UimoriLinkState,
  UimoriPullRequest,
  UimoriPullResult,
  UimoriPushPreview,
  UimoriPushRequest,
  UimoriPushResult,
  UploadedAssetBytes,
  VarRenameReport,
  WebpOptimizeReport,
  WorkspaceDocument,
  WorkspacePatch,
} from './types';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export type RpcCommand = RpcRequest['cmd'];
export type RpcParams<C extends RpcCommand> = Extract<RpcRequest, { cmd: C }>['params'];

const confirmedServerDocs = new Map<string, WorkspaceDocument>();

export function recordConfirmedServerDoc(doc: WorkspaceDocument | null, workspaceDir?: string) {
  if (!doc) {
    if (workspaceDir) confirmedServerDocs.delete(workspaceDir);
    return;
  }
  confirmedServerDocs.set(doc.workspace_dir, doc);
}

export function getConfirmedServerDoc(workspaceDir: string): WorkspaceDocument | null {
  return confirmedServerDocs.get(workspaceDir) ?? null;
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
}

async function callRawBackend<T>(command: string, args: unknown): Promise<T> {
  if (isTauriRuntime()) {
    return invoke<T>('rpc_dispatch', { cmd: command, params: args });
  }

  const res = await fetch(`/api/invoke/${command}`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'X-Uifumi-Client': 'studio',
    },
    body: JSON.stringify(args),
  });
  const text = await res.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
  }
  if (!res.ok) {
    const errMsg =
      parsed && typeof parsed === 'object' && 'error' in parsed && typeof parsed.error === 'string'
        ? parsed.error
        : text.trim() || `요청 실패 (${res.status})`;
    throw new Error(errMsg);
  }
  if (parsed === null && text.trim() !== 'null') {
    throw new Error(`응답 JSON 파싱 실패 (${res.status})`);
  }
  return parsed as T;
}

function callRpc<C extends RpcCommand, R>(command: C, params: RpcParams<C>): Promise<R> {
  return callRawBackend<R>(command, params);
}

export function unpackArchive(sourcePath: string, targetDir: string) {
  return callRpc<
    'open_archive_unpack',
    {
      workspace_dir: string;
      name: string;
      kind: ArtifactKind;
      roundtrip?: RoundtripReport;
    }
  >('open_archive_unpack', { sourcePath, targetDir });
}

export async function initWorkspace(workspaceDir: string, kind: ArtifactKind, name: string) {
  const doc = await callRpc<'init_new_workspace', WorkspaceDocument>('init_new_workspace', {
    workspaceDir,
    kind,
    name,
  });
  recordConfirmedServerDoc(doc);
  return doc;
}

export async function loadWorkspace(workspaceDir: string) {
  const doc = await callRpc<'load_workspace', WorkspaceDocument>('load_workspace', {
    workspaceDir,
  });
  recordConfirmedServerDoc(doc);
  return doc;
}

export async function closeWorkspaceSession(workspaceDir: string) {
  recordConfirmedServerDoc(null, workspaceDir);
  return callRpc<'close_workspace', { ok: boolean }>('close_workspace', { workspaceDir });
}

export function reloadWorkspacePaths(
  workspaceDir: string,
  changedPaths: string[],
  acceptDiskPaths?: string[],
  skipBaselinePaths?: string[],
) {
  return callRpc<'reload_workspace_paths', WorkspaceDocument>('reload_workspace_paths', {
    workspaceDir,
    changedPaths,
    ...(acceptDiskPaths && acceptDiskPaths.length > 0 ? { acceptDiskPaths } : {}),
    ...(skipBaselinePaths && skipBaselinePaths.length > 0 ? { skipBaselinePaths } : {}),
  });
}

export function patchWorkspace(
  workspaceDir: string,
  patches: WorkspacePatch[],
  save = true,
  guards?: Pick<RpcParams<'patch_workspace'>, 'conflictPaths' | 'forcePaths' | 'expectedDisk'>,
) {
  return callRpc<'patch_workspace', PatchWorkspaceResponse>('patch_workspace', {
    workspaceDir,
    patches,
    save,
    ...guards,
  });
}

export function saveWorkspace(
  workspaceDir: string,
  document?: WorkspaceDocument,
  forcePaths?: string[],
) {
  return callRpc<
    'save_workspace',
    {
      ok: boolean;
      written?: string[];
      deleted?: string[];
      conflicts?: SaveConflict[];
      document?: WorkspaceDocument;
    }
  >('save_workspace', {
    workspaceDir,
    ...(document ? { document } : {}),
    ...(forcePaths && forcePaths.length > 0 ? { forcePaths } : {}),
  });
}

export function packWorkspace(workspaceDir: string, outputPath: string) {
  return callRpc<'pack_workspace', PackReport>('pack_workspace', { workspaceDir, outputPath });
}

export function previewPushToUimori(workspaceDir: string, request: UimoriPushRequest) {
  return callRpc<'preview_push_to_uimori', UimoriPushPreview>('preview_push_to_uimori', {
    workspaceDir,
    request,
  });
}

export function pushToUimori(workspaceDir: string, request: UimoriPushRequest) {
  return callRpc<'push_to_uimori', UimoriPushResult>('push_to_uimori', { workspaceDir, request });
}

export function listUimoriLibrary(baseUrl: string, accessToken?: string) {
  return callRpc<'list_uimori_library', UimoriLibraryItem[]>('list_uimori_library', {
    baseUrl,
    accessToken: accessToken || null,
  });
}

export function pullFromUimori(request: UimoriPullRequest, targetDir: string) {
  return callRpc<'pull_from_uimori', UimoriPullResult>('pull_from_uimori', { request, targetDir });
}

export function getUimoriLink(workspaceDir: string) {
  return callRpc<'get_uimori_link', UimoriLinkState | null>('get_uimori_link', { workspaceDir });
}

export function findLinkedWorkspace(
  searchRoots: string[],
  baseUrl: string,
  resourceKind: string,
  targetId: string,
) {
  return callRpc<'find_linked_workspace', string | null>('find_linked_workspace', {
    searchRoots,
    baseUrl,
    resourceKind,
    targetId,
  });
}

export function doctorTarget(targetPath: string) {
  return callRpc<'doctor_target', RoundtripReport>('doctor_target', { targetPath });
}

export function renameVariable(
  workspaceDir: string,
  oldName: string,
  newName: string,
  scope?: RenameScope,
) {
  return callRpc<'rename_variable', VarRenameReport>('rename_variable', {
    workspaceDir,
    oldName,
    newName,
    ...(scope ? { scope } : {}),
  });
}

export async function simulateSingleRegex(
  workspaceDir: string,
  rule: RegexItem,
  sampleText: string,
  userName = 'User',
  document?: WorkspaceDocument,
  overrides?: { variables?: Record<string, string>; toggles?: Record<string, string> },
) {
  const extra = {
    ...(overrides?.variables && Object.keys(overrides.variables).length > 0
      ? { variables: overrides.variables }
      : {}),
    ...(overrides?.toggles && Object.keys(overrides.toggles).length > 0
      ? { toggles: overrides.toggles }
      : {}),
  };
  if (document) {
    const base = confirmedServerDocs.get(workspaceDir);
    if (base && base.workspace_dir === document.workspace_dir) {
      const patches = computeWorkspacePatches(base, document);
      return callRpc<'simulate_single_regex', { output: string }>('simulate_single_regex', {
        workspaceDir,
        rule,
        sampleText,
        userName,
        ...extra,
        ...(patches.length > 0 ? { patches } : {}),
      });
    }
  }
  return callRpc<'simulate_single_regex', { output: string }>('simulate_single_regex', {
    workspaceDir,
    rule,
    sampleText,
    userName,
    ...extra,
    ...(document ? { document } : {}),
  });
}

export function diffTargets(leftPath: string, rightPath: string) {
  return callRpc<'diff_targets', DiffReport>('diff_targets', { leftPath, rightPath });
}

export async function diagnoseWorkspace(workspaceDir: string, document?: WorkspaceDocument) {
  if (document) {
    const base = confirmedServerDocs.get(workspaceDir);
    if (base && base.workspace_dir === document.workspace_dir) {
      const patches = computeWorkspacePatches(base, document);
      return callRpc<'diagnose_workspace', DiagnosisReport>('diagnose_workspace', {
        workspaceDir,
        ...(patches.length > 0 ? { patches } : {}),
      });
    }
  }
  return callRpc<'diagnose_workspace', DiagnosisReport>('diagnose_workspace', {
    workspaceDir,
    ...(document ? { document } : {}),
  });
}

export async function simulateWorkspace(
  workspaceDir: string,
  request: Pick<SimulateRequest, 'message' | 'mode'> &
    Partial<Omit<SimulateRequest, 'message' | 'mode'>>,
  document?: WorkspaceDocument,
) {
  if (document) {
    const base = confirmedServerDocs.get(workspaceDir);
    if (base && base.workspace_dir === document.workspace_dir) {
      const patches = computeWorkspacePatches(base, document);
      return callRpc<'simulate_workspace', SimulateResult>('simulate_workspace', {
        workspaceDir,
        request,
        ...(patches.length > 0 ? { patches } : {}),
      });
    }
  }
  return callRpc<'simulate_workspace', SimulateResult>('simulate_workspace', {
    workspaceDir,
    request,
    ...(document ? { document } : {}),
  });
}

export async function runWorkspaceTests(
  workspaceDir: string,
  document?: WorkspaceDocument,
  suitePath?: string,
) {
  if (document) {
    const base = confirmedServerDocs.get(workspaceDir);
    if (base && base.workspace_dir === document.workspace_dir) {
      const patches = computeWorkspacePatches(base, document);
      return callRpc<'run_workspace_tests', TestSuiteReport>('run_workspace_tests', {
        workspaceDir,
        ...(suitePath ? { suitePath } : {}),
        ...(patches.length > 0 ? { patches } : {}),
      });
    }
  }
  return callRpc<'run_workspace_tests', TestSuiteReport>('run_workspace_tests', {
    workspaceDir,
    ...(suitePath ? { suitePath } : {}),
    ...(document ? { document } : {}),
  });
}

export function optimizeAssetsWebp(workspaceDir: string, lossless = false) {
  return callRpc<'manage_assets', WebpOptimizeReport>('manage_assets', {
    workspaceDir,
    action: 'optimize_webp',
    lossless,
  });
}

export function importAssetFiles(
  workspaceDir: string,
  sourcePaths: string[],
  convertWebp: boolean,
  subdir = 'other',
  lossless = false,
) {
  return callRpc<'manage_assets', AssetImportReport>('manage_assets', {
    workspaceDir,
    action: 'import_files',
    sourcePaths,
    convertWebp,
    lossless,
    subdir,
  });
}

export function importAssetBytes(
  workspaceDir: string,
  items: UploadedAssetBytes[],
  convertWebp: boolean,
  subdir = 'other',
  lossless = false,
) {
  return callRpc<'manage_assets', AssetImportReport>('manage_assets', {
    workspaceDir,
    action: 'import_bytes',
    items,
    convertWebp,
    lossless,
    subdir,
  });
}

export function renameAsset(workspaceDir: string, relPath: string, newName: string) {
  return callRpc<'manage_assets', AssetRenameReport>('manage_assets', {
    workspaceDir,
    action: 'rename',
    relPath,
    newName,
  });
}

export function deleteAsset(workspaceDir: string, relPath: string) {
  return callRpc<'manage_assets', { ok: boolean; document?: WorkspaceDocument }>('manage_assets', {
    workspaceDir,
    action: 'delete',
    relPath,
  });
}

export function deleteAssetsBatch(workspaceDir: string, relPaths: string[]) {
  return callRpc<'manage_assets', AssetBatchDeleteReport>('manage_assets', {
    workspaceDir,
    action: 'delete_batch',
    relPaths,
  });
}

export function openInOs(workspaceDir: string, target: 'explorer' | 'terminal' | 'antigravity') {
  return callRpc<'open_in_os', { ok: boolean }>('open_in_os', { workspaceDir, target });
}

export function getAppInfo() {
  return callRawBackend<{
    version: string;
    cli_path: string;
    home_dir: string;
    default_uimori_url?: string;
    has_env_uimori_token?: boolean;
  }>('get_app_info', {});
}

export function inspectDroppedPath(path: string) {
  return callRpc<
    'inspect_dropped_path',
    {
      kind: 'workspace' | 'archive' | 'image' | 'folder' | 'unknown';
      also_image?: boolean;
      path: string;
      suggested_target_dir?: string;
    }
  >('inspect_dropped_path', { path });
}

export async function subscribeDragDrop(
  onDrop: (paths: string[]) => void,
  onHoverChange?: (hovering: boolean) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  try {
    const { getCurrentWebviewWindow } = await import('@tauri-apps/api/webviewWindow');
    const win = getCurrentWebviewWindow();
    const unlisten = await win.onDragDropEvent((event) => {
      if (event.payload.type === 'enter' || event.payload.type === 'over') {
        onHoverChange?.(true);
      } else if (event.payload.type === 'leave') {
        onHoverChange?.(false);
      } else if (event.payload.type === 'drop') {
        onHoverChange?.(false);
        if (event.payload.paths?.length) {
          onDrop(event.payload.paths);
        }
      }
    });
    return unlisten;
  } catch {
    return () => {};
  }
}

export async function pickPath(options: {
  directory?: boolean;
  save?: boolean;
  defaultName?: string;
}): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return invoke<string | null>('pick_path_cmd', {
    directory: options.directory ?? false,
    save: options.save ?? false,
    defaultName: options.defaultName ?? null,
  });
}

export async function pickAssetFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  return invoke<string[]>('pick_asset_files_cmd', {});
}

export function assetUrl(workspaceDir: string, relPath: string): string {
  if (isTauriRuntime()) {
    const clean = `${workspaceDir.replace(/\\/g, '/')}/${relPath.replace(/^\/+/, '')}`;
    return convertFileSrc(clean);
  }
  const params = new URLSearchParams({ workspace: workspaceDir, path: relPath });
  return `/api/asset?${params.toString()}`;
}

export function thumbUrl(
  workspaceDir: string,
  relPath: string,
  cacheKey?: string | number,
): string {
  if (isTauriRuntime()) {
    const clean = `${workspaceDir.replace(/\\/g, '/')}/${relPath.replace(/^\/+/, '')}`;
    const base = convertFileSrc(clean, 'uifumi-thumb');
    return cacheKey !== undefined ? `${base}?v=${encodeURIComponent(String(cacheKey))}` : base;
  }
  const params = new URLSearchParams({ workspace: workspaceDir, path: relPath });
  if (cacheKey !== undefined) params.set('v', String(cacheKey));
  return `/api/thumb?${params.toString()}`;
}

export async function subscribeExternalChanges(
  onChange: (workspaceDir: string, changedPaths?: string[]) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  const { listen } = await import('@tauri-apps/api/event');
  const unlisten = await listen<{ workspaceDir: string; changedPaths?: string[] }>(
    'workspace:external-change',
    (ev) => {
      if (ev.payload?.workspaceDir) onChange(ev.payload.workspaceDir, ev.payload.changedPaths);
    },
  );
  return unlisten;
}

export async function consumePendingDeepLink(): Promise<UimoriDeepLink | null> {
  if (!isTauriRuntime()) return null;
  try {
    return await invoke<UimoriDeepLink | null>('consume_pending_deep_link');
  } catch {
    return null;
  }
}

export async function subscribeDeepLink(
  onLink: (link: UimoriDeepLink) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  const { listen } = await import('@tauri-apps/api/event');
  const unlisten = await listen<UimoriDeepLink>('uifumi://deep-link', (ev) => {
    if (ev.payload?.base_url && ev.payload?.target_id) onLink(ev.payload);
  });
  return unlisten;
}
