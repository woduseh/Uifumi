import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import type {
  ArtifactKind,
  AssetImportReport,
  AssetRenameReport,
  AssetWizardAnalysis,
  DanbooruTagHit,
  DiagnosisReport,
  DiffReport,
  PackReport,
  RegexItem,
  RoundtripReport,
  SimulateRequest,
  SimulateResult,
  UimoriDeepLink,
  UimoriLibraryItem,
  UimoriLinkState,
  UimoriPullRequest,
  UimoriPullResult,
  UimoriPushRequest,
  UimoriPushResult,
  UploadedAssetBytes,
  VarRenameReport,
  WebpOptimizeReport,
  WorkspaceDocument,
} from './types';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
}

async function callBackend<T>(command: string, args: Record<string, unknown>): Promise<T> {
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

export function unpackArchive(sourcePath: string, targetDir: string) {
  return callBackend<{
    workspace_dir: string;
    name: string;
    kind: ArtifactKind;
    roundtrip?: RoundtripReport;
  }>('open_archive_unpack', { sourcePath, targetDir });
}

export function initWorkspace(workspaceDir: string, kind: ArtifactKind, name: string) {
  return callBackend<WorkspaceDocument>('init_new_workspace', { workspaceDir, kind, name });
}

export function loadWorkspace(workspaceDir: string) {
  return callBackend<WorkspaceDocument>('load_workspace', { workspaceDir });
}

export function saveWorkspace(workspaceDir: string, document: WorkspaceDocument) {
  return callBackend<{
    ok: boolean;
    written?: string[];
    deleted?: string[];
    document?: WorkspaceDocument;
  }>('save_workspace', {
    workspaceDir,
    document,
  });
}

export function packWorkspace(workspaceDir: string, outputPath: string) {
  return callBackend<PackReport>('pack_workspace', { workspaceDir, outputPath });
}

export function pushToUimori(workspaceDir: string, request: UimoriPushRequest) {
  return callBackend<UimoriPushResult>('push_to_uimori', { workspaceDir, request });
}

export function listUimoriLibrary(baseUrl: string, accessToken?: string) {
  return callBackend<UimoriLibraryItem[]>('list_uimori_library', {
    baseUrl,
    accessToken: accessToken || null,
  });
}

export function pullFromUimori(request: UimoriPullRequest, targetDir: string) {
  return callBackend<UimoriPullResult>('pull_from_uimori', { request, targetDir });
}

export function getUimoriLink(workspaceDir: string) {
  return callBackend<UimoriLinkState | null>('get_uimori_link', { workspaceDir });
}

export function findLinkedWorkspace(
  searchRoots: string[],
  baseUrl: string,
  resourceKind: string,
  targetId: string,
) {
  return callBackend<string | null>('find_linked_workspace', {
    searchRoots,
    baseUrl,
    resourceKind,
    targetId,
  });
}

export function doctorTarget(targetPath: string) {
  return callBackend<RoundtripReport>('doctor_target', { targetPath });
}

export function renameVariable(workspaceDir: string, oldName: string, newName: string) {
  return callBackend<VarRenameReport>('rename_variable', { workspaceDir, oldName, newName });
}

export function simulateSingleRegex(
  workspaceDir: string,
  rule: RegexItem,
  sampleText: string,
  userName = 'User',
  document?: WorkspaceDocument,
) {
  return callBackend<{ output: string }>('simulate_single_regex', {
    workspaceDir,
    rule,
    sampleText,
    userName,
    ...(document ? { document } : {}),
  });
}

export function diffTargets(leftPath: string, rightPath: string) {
  return callBackend<DiffReport>('diff_targets', { leftPath, rightPath });
}

export function diagnoseWorkspace(workspaceDir: string, document?: WorkspaceDocument) {
  return callBackend<DiagnosisReport>('diagnose_workspace', {
    workspaceDir,
    ...(document ? { document } : {}),
  });
}

export function simulateWorkspace(
  workspaceDir: string,
  request: Pick<SimulateRequest, 'message' | 'mode'> &
    Partial<Omit<SimulateRequest, 'message' | 'mode'>>,
  document?: WorkspaceDocument,
) {
  return callBackend<SimulateResult>('simulate_workspace', {
    workspaceDir,
    request,
    ...(document ? { document } : {}),
  });
}

export function optimizeAssetsWebp(workspaceDir: string, lossless = false) {
  return callBackend<WebpOptimizeReport>('manage_assets', {
    workspaceDir,
    action: 'optimize_webp',
    lossless,
  });
}

export function analyzeAssetWizard(workspaceDir: string) {
  return callBackend<AssetWizardAnalysis>('manage_assets', {
    workspaceDir,
    action: 'analyze_wizard',
  });
}

export function applyAssetWizard(
  workspaceDir: string,
  target: 'global_note' | 'lorebook',
  customBlock?: string,
) {
  return callBackend<{ block: string; document?: WorkspaceDocument }>('manage_assets', {
    workspaceDir,
    action: 'apply_wizard',
    target,
    customBlock,
  });
}

export function importAssetFiles(
  workspaceDir: string,
  sourcePaths: string[],
  convertWebp: boolean,
  subdir = 'other',
  lossless = false,
) {
  return callBackend<AssetImportReport>('manage_assets', {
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
  return callBackend<AssetImportReport>('manage_assets', {
    workspaceDir,
    action: 'import_bytes',
    items,
    convertWebp,
    lossless,
    subdir,
  });
}

export function renameAsset(workspaceDir: string, relPath: string, newName: string) {
  return callBackend<AssetRenameReport>('manage_assets', {
    workspaceDir,
    action: 'rename',
    relPath,
    newName,
  });
}

export function deleteAsset(workspaceDir: string, relPath: string) {
  return callBackend<{ ok: boolean; document?: WorkspaceDocument }>('manage_assets', {
    workspaceDir,
    action: 'delete',
    relPath,
  });
}

export function searchDanbooru(query: string, limit = 8) {
  return callBackend<DanbooruTagHit[]>('search_danbooru', { query, limit });
}

export function openInOs(workspaceDir: string, target: 'explorer' | 'terminal' | 'antigravity') {
  return callBackend<{ ok: boolean }>('open_in_os', { workspaceDir, target });
}

export function getAppInfo() {
  return callBackend<{ version: string; cli_path: string; home_dir: string }>('get_app_info', {});
}

export function inspectDroppedPath(path: string) {
  return callBackend<{
    kind: 'workspace' | 'archive' | 'image' | 'folder' | 'unknown';
    also_image?: boolean;
    path: string;
    suggested_target_dir?: string;
  }>('inspect_dropped_path', { path });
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

export function thumbUrl(workspaceDir: string, relPath: string): string {
  if (isTauriRuntime()) {
    const clean = `${workspaceDir.replace(/\\/g, '/')}/${relPath.replace(/^\/+/, '')}`;
    return convertFileSrc(clean, 'uifumi-thumb');
  }
  const params = new URLSearchParams({ workspace: workspaceDir, path: relPath });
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
