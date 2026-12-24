import type {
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
