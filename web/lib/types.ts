import type {
  ArtifactKind,
  AssetImportReport as GeneratedAssetImportReport,
  AssetRenameReport as GeneratedAssetRenameReport,
  VarRenameReport as GeneratedVarRenameReport,
  WebpOptimizeReport as GeneratedWebpOptimizeReport,
  Severity,
  WorkspaceDocument,
} from './generated-types';

export type {
  ActivatedLore,
  ArtifactKind,
  AssetEntry,
  CharacterOnboarding,
  CompiledPromptMessage,
  DiagnosisReport,
  DiagnosticFinding,
  DiffFileEntry,
  DiffReport,
  DiffStatus,
  GreetingItem,
  LorebookItem,
  LuaTriggerItem,
  OnboardingOption,
  OnboardingQuestion,
  PackReport,
  PatchWorkspaceResponse,
  PromptBlockItem,
  RegexItem,
  RenameScope,
  ResolvedFilePath,
  RootTextField,
  RoundtripDrift,
  RoundtripReport,
  RpcRequest,
  SaveConflict,
  ScenarioRunReport,
  Severity,
  SimChatMessage,
  SimulateRequest,
  SimulateResult,
  SimulatedPromptBlock,
  TestSuiteReport,
  TriggerTrace,
  TurnRunReport,
  UimoriDeepLink,
  UimoriLibraryItem,
  UimoriLinkState,
  UimoriPullRequest,
  UimoriPullResult,
  UimoriPushRequest,
  UimoriPushResult,
  UploadedAssetBytes,
  VarLocation,
  WorkspaceDocument,
  WorkspaceManifest,
  WorkspacePatch,
  WorkspaceSummary,
} from './generated-types';

export type DiagnosticSeverity = Severity;

export interface AssetImportReport extends GeneratedAssetImportReport {
  document?: WorkspaceDocument;
}

export interface AssetRenameReport extends GeneratedAssetRenameReport {
  document?: WorkspaceDocument;
}

export interface VarRenameReport extends GeneratedVarRenameReport {
  document?: WorkspaceDocument;
}

export interface WebpOptimizeReport extends GeneratedWebpOptimizeReport {
  document?: WorkspaceDocument;
}

export type ThemeMode = 'light' | 'dark';
export type SaveState = 'saved' | 'saving' | 'dirty' | 'conflict';
export type PreviewMode = 'closed' | 'fullscreen' | 'dock';
export type InspectorTab = 'preview' | 'diagnostics';
export type LuaEvent =
  | 'start'
  | 'output'
  | 'input'
  | 'display'
  | 'request'
  | 'button'
  | 'form'
  | 'manual'
  | 'editdisplay'
  | 'editinput'
  | 'editoutput'
  | 'editprocess'
  | 'editrequest';
export type RegexType =
  | 'editdisplay'
  | 'editoutput'
  | 'editinput'
  | 'editprocess'
  | 'edittrans'
  | 'disabled';

export interface FocusRequest {
  file: string;
  line?: number;
  nonce: number;
}

export interface RecentWorkspace {
  workspace_dir: string;
  name: string;
  kind: WorkspaceDocument['kind'];
  opened_at: string;
}

export type StudioSection =
  | 'overview'
  | 'greetings'
  | 'onboarding'
  | 'lorebook'
  | 'scripts'
  | 'styles'
  | 'assets'
  | 'prompts'
  | 'toggles';

export interface UimoriConfig {
  url: string;
  accessToken: string;
  createChat: boolean;
}

export interface UimoriPushOptions {
  create_new?: boolean;
  force_rehash?: boolean;
  keep_remote_assets?: boolean;
  allow_empty_assets?: boolean;
  content_kind?: 'bot' | 'persona' | 'module';
  target_id?: string;
  expected_revision?: number;
}

export interface UimoriPushPreview {
  dry_run: boolean;
  mode: 'in_place' | 'create_new';
  base_url?: string;
  artifact_kind: ArtifactKind;
  resource_kind?: string;
  content_kind?: string | null;
  target_id?: string;
  title: string;
  remote_revision?: number;
  local_asset_count?: number;
  remote_asset_count?: number;
  changed_asset_count?: number;
  keep_remote_assets?: boolean;
  allow_empty_assets?: boolean;
  byte_size?: number;
  create_chat?: boolean;
}

export interface AssetBatchDeleteReport {
  ok: boolean;
  count: number;
  paths: string[];
  document?: WorkspaceDocument;
}
