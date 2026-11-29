export type ArtifactKind = 'charx' | 'risum' | 'risup';

export interface WorkspaceManifest {
  format_version?: number;
  kind?: ArtifactKind;
  name: string;
  version?: string;
  creator?: string;
  tags?: string[];
  module_id?: string;
  module_namespace?: string;
  low_level_access?: boolean;
  hide_icon?: boolean;
  temperature?: number;
  max_context?: number;
  max_response?: number;
  frequency_penalty?: number;
  presence_penalty?: number;
  ai_model?: string;
  formatting_order?: unknown[];
}

export interface LorebookItem {
  id: string;
  file_path: string;
  comment: string;
  keys: string;
  secondary_keys: string;
  insert_order: number;
  always_active: boolean;
  selective: boolean;
  use_regex: boolean;
  mode: string;
  folder_id?: string | null;
  position: string;
  depth: number;
  probability: number;
  enabled?: boolean;
  selective_logic?: number;
  use_probability?: boolean;
  content: string;
  extra?: Record<string, unknown>;
}

export interface RegexItem {
  id: string;
  file_path: string;
  comment: string;
  type: string;
  flag: string;
  able_flag: boolean;
  in: string;
  out: string;
  extra?: Record<string, unknown>;
}

export interface GreetingItem {
  id: string;
  file_path: string;
  title: string;
  content: string;
}

export interface LuaTriggerItem {
  id: string;
  file_path: string;
  name: string;
  event: string;
  trigger_id: string;
  low_level_access: boolean;
  conditions?: unknown[];
  extra?: Record<string, unknown>;
  content: string;
}

export interface PromptBlockItem {
  id: string;
  file_path: string;
  type: string;
  type2?: string;
  role?: string;
  name?: string;
  inner_format?: string;
  default_text?: string;
  range_start?: number;
  range_end?: number | string;
  cache_role?: string;
  text: string;
  extra?: Record<string, unknown>;
}

export interface AssetEntry {
  path: string;
  name: string;
  ext: string;
  size_bytes: number;
  is_icon: boolean;
}

export interface WorkspaceDocument {
  workspace_dir: string;
  kind: ArtifactKind;
  manifest: WorkspaceManifest;
  description: string;
  first_message: string;
  global_note: string;
  creator_notes: string;
  example_message: string;
  variables: string;
  toggles: string;
  background_html: string;
  greetings: GreetingItem[];
  lorebook: LorebookItem[];
  lua_triggers: LuaTriggerItem[];
  regex_scripts: RegexItem[];
  trigger_scripts: unknown[];
  prompts: PromptBlockItem[];
  assets: AssetEntry[];
}

export interface DiagnosticFinding {
  section: string;
  code: string;
  severity: 'error' | 'warning' | 'info';
  file: string;
  line: number;
  column: number;
  message: string;
}

export interface VarLocation {
  file: string;
  line: number;
  scope: string;
  access: string;
}

export interface DiagnosisReport {
  ok: boolean;
  error_count: number;
  warning_count: number;
  findings: DiagnosticFinding[];
  var_references: Record<string, VarLocation[]>;
}

export interface RoundtripDrift {
  pointer: string;
  expected: string;
  actual: string;
}

export interface RoundtripReport {
  ok: boolean;
  kind: ArtifactKind;
  source_label: string;
  asset_count: number;
  drifts: RoundtripDrift[];
  asset_mismatches: string[];
}

export interface TriggerTrace {
  name: string;
  trigger_id: string;
  event: string;
  kind: string;
  matched: boolean;
  reason: string;
}

export interface SimulateResult {
  active_lore: Array<{
    comment: string;
    file_path: string;
    insert_order: number;
    reason: string;
    estimated_tokens: number;
  }>;
  before_text: string;
  after_lua: string;
  after_cbs: string;
  after_regex: string;
  applied_regex: string[];
  lua_logs: string[];
  lua_error?: string;
  trigger_traces?: TriggerTrace[];
  resolved_variables: Record<string, string>;
  estimated_tokens: number;
}

export interface AssetWizardAnalysis {
  delimiter: string;
  segment_count: number;
  matched_files: string[];
  excluded_files: string[];
  dimensions: Array<{
    index: number;
    suggested_label: string;
    values: string[];
  }>;
  generated_block: string;
}

export interface AssetRenameReport {
  path: string;
  updated_files: string[];
  occurrences: number;
  document?: WorkspaceDocument;
}

export interface VarRenameReport {
  old_name: string;
  new_name: string;
  updated_files: string[];
  occurrences: number;
  document?: WorkspaceDocument;
}

export interface PackReport {
  output_path: string;
  kind: ArtifactKind;
  byte_size: number;
  lorebook_count: number;
  regex_count: number;
  asset_count: number;
}

export interface RecentWorkspace {
  workspace_dir: string;
  name: string;
  kind: ArtifactKind;
  opened_at: string;
}

export type StudioSection =
  | 'overview'
  | 'greetings'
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

export interface UimoriPushResult {
  artifact_kind: ArtifactKind;
  title: string;
  target_id: string;
  created: boolean;
  synced_in_place: boolean;
  revision?: number | null;
  chat_id?: string | null;
  byte_size: number;
}

export interface UimoriLinkState {
  base_url: string;
  resource_kind: string;
  target_id: string;
  title: string;
  last_revision?: number | null;
  asset_hashes: Record<string, string>;
}

export interface UimoriLibraryItem {
  resource_kind: 'content' | 'prompt-preset';
  artifact_kind: ArtifactKind;
  id: string;
  revision: number;
  title: string;
  subtitle: string;
}

export interface UimoriPullResult {
  workspace_dir: string;
  artifact_kind: ArtifactKind;
  title: string;
  target_id: string;
  revision?: number | null;
  byte_size: number;
}

export interface AssetImportReport {
  imported: string[];
  converted_webp: number;
  saved_bytes: number;
  document?: WorkspaceDocument;
}

export interface DiffFileEntry {
  path: string;
  status: 'added' | 'removed' | 'modified';
  kind: 'text' | 'asset';
  size_delta: number;
  unified_diff?: string;
}

export interface DiffReport {
  left_label: string;
  right_label: string;
  left_kind: ArtifactKind;
  right_kind: ArtifactKind;
  added_count: number;
  removed_count: number;
  modified_count: number;
  unchanged_count: number;
  files: DiffFileEntry[];
}

export interface DanbooruTagHit {
  tag: string;
  category: string;
  count: number;
}
