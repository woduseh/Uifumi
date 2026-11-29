export type ArtifactKind = 'charx' | 'risum' | 'risup';

export interface WorkspaceManifest {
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
  formatting_order?: string[];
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
  content: string;
}

export interface RegexItem {
  file_path: string;
  comment: string;
  type: string;
  flag: string;
  able_flag: boolean;
  in: string;
  out: string;
}

export interface GreetingItem {
  file_path: string;
  title: string;
  content: string;
}

export interface CodeSection {
  name: string;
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
  lua_sections: CodeSection[];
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

export interface SimulateResult {
  active_lore: Array<{
    comment: string;
    file_path: string;
    insert_order: number;
    reason: string;
    estimated_tokens: number;
  }>;
  before_text: string;
  after_cbs: string;
  after_regex: string;
  applied_regex: string[];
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
  chat_id?: string | null;
  byte_size: number;
}

export interface AssetImportReport {
  imported: string[];
  converted_webp: number;
  saved_bytes: number;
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
