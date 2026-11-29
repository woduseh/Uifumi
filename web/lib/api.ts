import { convertFileSrc } from '@tauri-apps/api/core';
import type {
  ArtifactKind,
  AssetEntry,
  AssetImportReport,
  AssetWizardAnalysis,
  DanbooruTagHit,
  DiagnosisReport,
  DiffReport,
  PackReport,
  SimulateResult,
  UimoriPushResult,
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
    const { invoke } = await import('@tauri-apps/api/core');
    const tauriCmdMap: Record<string, string> = {
      load_workspace: 'load_workspace_cmd',
      save_workspace: 'save_workspace_cmd',
      pack_workspace: 'pack_workspace_cmd',
      push_to_uimori: 'push_to_uimori_cmd',
      diff_targets: 'diff_targets_cmd',
      diagnose_workspace: 'diagnose_workspace_cmd',
      simulate_workspace: 'simulate_workspace_cmd',
      manage_assets: 'manage_assets_cmd',
      search_danbooru: 'search_danbooru_cmd',
      get_app_info: 'get_app_info_cmd',
      inspect_dropped_path: 'inspect_dropped_path_cmd',
    };
    return invoke<T>(tauriCmdMap[command] ?? command, args);
  }

  const res = await fetch(`/api/invoke/${command}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(args),
  });
  const data = await res.json();
  if (!res.ok) {
    throw new Error(typeof data?.error === 'string' ? data.error : `요청 실패 (${res.status})`);
  }
  return data as T;
}

export function unpackArchive(sourcePath: string, targetDir: string) {
  return callBackend<{ workspace_dir: string; name: string; kind: ArtifactKind }>(
    'open_archive_unpack',
    { sourcePath, targetDir },
  );
}

export function initWorkspace(workspaceDir: string, kind: ArtifactKind, name: string) {
  return callBackend<WorkspaceDocument>('init_new_workspace', { workspaceDir, kind, name });
}

export function loadWorkspace(workspaceDir: string) {
  return callBackend<WorkspaceDocument>('load_workspace', { workspaceDir });
}

export function saveWorkspace(workspaceDir: string, document: WorkspaceDocument) {
  return callBackend<{ ok: boolean; written?: string[]; deleted?: string[] }>('save_workspace', {
    workspaceDir,
    document,
  });
}

export function packWorkspace(workspaceDir: string, outputPath: string) {
  return callBackend<PackReport>('pack_workspace', { workspaceDir, outputPath });
}

export function pushToUimori(
  workspaceDir: string,
  request: { base_url: string; access_token?: string; create_chat?: boolean },
) {
  return callBackend<UimoriPushResult>('push_to_uimori', { workspaceDir, request });
}

export function diffTargets(leftPath: string, rightPath: string) {
  return callBackend<DiffReport>('diff_targets', { leftPath, rightPath });
}

export function diagnoseWorkspace(workspaceDir: string) {
  return callBackend<DiagnosisReport>('diagnose_workspace', { workspaceDir });
}

export function simulateWorkspace(
  workspaceDir: string,
  request: {
    message: string;
    mode: string;
    user_name?: string;
    variables?: Record<string, string>;
    toggles?: Record<string, string>;
    input_text?: string;
  },
) {
  return callBackend<SimulateResult>('simulate_workspace', { workspaceDir, request });
}

export function listAssets(workspaceDir: string) {
  return callBackend<AssetEntry[]>('manage_assets', { workspaceDir, action: 'list' });
}

export function optimizeAssetsWebp(workspaceDir: string) {
  return callBackend<{
    scanned: number;
    converted: number;
    saved_bytes: number;
    details: string[];
  }>('manage_assets', { workspaceDir, action: 'optimize_webp' });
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
  return callBackend<{ block: string }>('manage_assets', {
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
) {
  return callBackend<AssetImportReport>('manage_assets', {
    workspaceDir,
    action: 'import_files',
    sourcePaths,
    convertWebp,
    subdir,
  });
}

export function importAssetBytes(
  workspaceDir: string,
  items: Array<{ filename: string; data_base64: string }>,
  convertWebp: boolean,
  subdir = 'other',
) {
  return callBackend<AssetImportReport>('manage_assets', {
    workspaceDir,
    action: 'import_bytes',
    items,
    convertWebp,
    subdir,
  });
}

export function renameAsset(workspaceDir: string, relPath: string, newName: string) {
  return callBackend<{ path: string }>('manage_assets', {
    workspaceDir,
    action: 'rename',
    relPath,
    newName,
  });
}

export function deleteAsset(workspaceDir: string, relPath: string) {
  return callBackend<{ ok: boolean }>('manage_assets', {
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
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<string | null>('pick_path_cmd', {
    directory: options.directory ?? false,
    save: options.save ?? false,
    defaultName: options.defaultName ?? null,
  });
}

export async function pickAssetFiles(): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const { invoke } = await import('@tauri-apps/api/core');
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
