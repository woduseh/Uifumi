// Auto-generated from Rust DTOs via ts-rs. Run UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract to update.

export interface ActivatedLore {
  comment: string;
  file_path: string;
  insert_order: number;
  reason: string;
  estimated_tokens: number;
}

export type ArtifactKind = 'charx' | 'risum' | 'risup';

export interface AssetDimension {
  index: number;
  suggested_label: string;
  values: Array<string>;
}

export interface AssetEntry {
  path: string;
  name: string;
  ext: string;
  size_bytes: number;
  is_icon: boolean;
}

export interface AssetImportReport {
  imported: Array<string>;
  converted_webp: number;
  saved_bytes: number;
}

export interface AssetRenameReport {
  path: string;
  updated_files: Array<string>;
  occurrences: number;
}

export interface AssetWizardAnalysis {
  delimiter: string;
  segment_count: number;
  matched_files: Array<string>;
  excluded_files: Array<string>;
  dimensions: Array<AssetDimension>;
  generated_block: string;
}

export interface DanbooruTag {
  id: number;
  name: string;
  category: string;
  count: number;
}

export interface DiagnosisReport {
  ok: boolean;
  error_count: number;
  warning_count: number;
  findings: Array<DiagnosticFinding>;
  var_references: Record<string, VarLocation[]>;
}

export interface DiagnosticFinding {
  section: string;
  code: string;
  severity: Severity;
  file: string;
  line: number;
  column: number;
  message: string;
}

export interface DiffFileEntry {
  path: string;
  status: DiffStatus;
  kind: string;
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
  files: Array<DiffFileEntry>;
}

export type DiffStatus = 'added' | 'removed' | 'modified';

export interface GreetingItem {
  id: string;
  file_path: string;
  title: string;
  content: string;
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

export interface PackReport {
  output_path: string;
  kind: ArtifactKind;
  byte_size: number;
  lorebook_count: number;
  regex_count: number;
  asset_count: number;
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
  range_end?: unknown;
  cache_role?: string;
  text: string;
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
  drifts: Array<RoundtripDrift>;
  asset_mismatches: Array<string>;
}

export type Severity = 'error' | 'warning' | 'info';

export interface SimulateRequest {
  message: string;
  mode: string;
  user_name: string;
  variables: Record<string, string>;
  toggles: Record<string, string>;
  input_text?: string | null;
  prompt_id?: string | null;
  run_lua: boolean;
  lua_event?: string | null;
}

export interface SimulateResult {
  active_lore: Array<ActivatedLore>;
  prompt_blocks?: Array<SimulatedPromptBlock>;
  before_text: string;
  after_lua: string;
  after_cbs: string;
  after_regex: string;
  applied_regex: Array<string>;
  lua_logs: Array<string>;
  lua_error?: string;
  trigger_traces: Array<TriggerTrace>;
  resolved_variables: Record<string, string>;
  estimated_tokens: number;
}

export interface SimulatedPromptBlock {
  id: string;
  file_path: string;
  type: string;
  role?: string;
  name?: string;
  active: boolean;
  rendered_text: string;
  estimated_tokens: number;
}

export interface TagValidation {
  tag: string;
  status: string;
  count: number | null;
  category: string | null;
  suggestions: Array<string>;
}

export interface TriggerTrace {
  name: string;
  event: string;
  executed: boolean;
  reason: string;
}

export interface UimoriDeepLink {
  base_url: string;
  resource_kind: string;
  target_id: string;
  title?: string | null;
}

export interface UimoriLibraryItem {
  resource_kind: string;
  artifact_kind: ArtifactKind;
  id: string;
  revision: number;
  title: string;
  subtitle: string;
}

export interface UimoriLinkState {
  base_url: string;
  resource_kind: string;
  target_id: string;
  title: string;
  last_revision?: number | null;
  asset_hashes: Record<string, string>;
}

export interface UimoriPullRequest {
  base_url: string;
  access_token?: string | null;
  resource_kind: string;
  target_id: string;
}

export interface UimoriPullResult {
  workspace_dir: string;
  artifact_kind: ArtifactKind;
  title: string;
  target_id: string;
  revision?: number | null;
  byte_size: number;
}

export interface UimoriPushRequest {
  base_url: string;
  access_token?: string | null;
  create_chat: boolean;
  force_rehash?: boolean;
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

export interface UploadedAssetBytes {
  filename: string;
  data_base64: string;
}

export interface VarLocation {
  file: string;
  line: number;
  scope: string;
  access: string;
}

export interface VarRenameReport {
  old_name: string;
  new_name: string;
  updated_files: Array<string>;
  occurrences: number;
}

export interface WebpOptimizeReport {
  scanned: number;
  converted: number;
  saved_bytes: number;
  details: Array<string>;
  updated_files: Array<string>;
  renamed_paths: Array<[string, string]>;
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
  greetings: Array<GreetingItem>;
  lorebook: Array<LorebookItem>;
  lua_triggers: Array<LuaTriggerItem>;
  regex_scripts: Array<RegexItem>;
  trigger_scripts: unknown[];
  prompts: Array<PromptBlockItem>;
  assets: Array<AssetEntry>;
}

export interface WorkspaceManifest {
  format_version?: number;
  kind?: ArtifactKind | null;
  name: string;
  version?: string;
  creator?: string;
  tags?: Array<string>;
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

export interface WorkspaceSummary {
  workspace_dir: string;
  kind: ArtifactKind;
  name: string;
  lorebook_count: number;
  greeting_count: number;
  regex_count: number;
  prompt_count: number;
  asset_count: number;
}
