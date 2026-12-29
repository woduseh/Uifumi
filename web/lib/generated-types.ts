// Auto-generated from Rust DTOs via ts-rs. Run UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract to update.

export interface ActivatedLore {
  comment: string;
  file_path: string;
  insert_order: number;
  reason: string;
  estimated_tokens: number;
}

export type ArtifactKind = 'charx' | 'risum' | 'risup';

export interface AssetEntry {
  aliases?: string[];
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

export interface CharacterOnboarding {
  enabled: boolean;
  mode: string;
  title: string;
  description: string;
  questions: Array<OnboardingQuestion>;
  html: string;
  full_custom_html: boolean;
  floating_button: boolean;
  floating_button_html: string;
  extra?: Record<string, unknown>;
}

export interface CompiledPromptMessage {
  role: string;
  content: string;
  source: string;
  estimated_tokens: number;
}

export interface DiagnoseParams {
  document?: WorkspaceDocument;
  workspaceDir?: string;
  patches?: Array<WorkspacePatch>;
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
  end_line?: number;
  end_column?: number;
  message: string;
}

export interface DiffFileEntry {
  path: string;
  status: DiffStatus;
  kind: string;
  size_delta: number;
  unified_diff?: string;
}

export interface DiffParams {
  leftPath: string;
  rightPath: string;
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

export interface DoctorParams {
  targetPath: string;
}

export interface FindLinkedWorkspaceParams {
  searchRoots: Array<string>;
  baseUrl: string;
  resourceKind: string;
  targetId: string;
}

export interface GreetingItem {
  id: string;
  file_path: string;
  title: string;
  content: string;
}

export interface InitParams {
  workspaceDir: string;
  kind: string;
  name: string;
}

export interface InspectPathParams {
  path: string;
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

export interface ManageAssetsParams {
  workspaceDir: string;
  action: string;
  sourcePaths?: Array<string>;
  convertWebp?: boolean;
  lossless?: boolean;
  subdir?: string;
  items?: Array<UploadedAssetBytes>;
  relPath?: string;
  relPaths?: Array<string>;
  newName?: string;
}

export interface OnboardingOption {
  label: string;
  value: string;
  extra?: Record<string, unknown>;
}

export interface OnboardingQuestion {
  id: string;
  title: string;
  description?: string;
  type: string;
  var_name: string;
  required?: boolean;
  placeholder?: string;
  options?: Array<OnboardingOption>;
  extra?: Record<string, unknown>;
}

export interface OpenInOsParams {
  workspaceDir: string;
  target: string;
}

export interface PackParams {
  workspaceDir: string;
  outputPath: string;
}

export interface PackReport {
  output_path: string;
  kind: ArtifactKind;
  byte_size: number;
  lorebook_count: number;
  regex_count: number;
  asset_count: number;
}

export interface PatchWorkspaceParams {
  workspaceDir: string;
  patches: Array<WorkspacePatch>;
  save?: boolean;
  forcePaths?: Array<string>;
  conflictPaths?: Array<string>;
  expectedDisk?: { [key in string]: string | null };
}

export interface PatchWorkspaceResponse {
  ok: boolean;
  written: Array<string>;
  deleted: Array<string>;
  conflicts: Array<SaveConflict>;
  resolved_paths: Array<ResolvedFilePath>;
}

export type PersonaSync = 'risu' | 'native' | 'unknown';

export interface PromptBlockItem {
  id: string;
  file_path: string;
  type: string;
  type2?: string;
  role?: string;
  role2?: string;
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

export interface ReloadPathsParams {
  workspaceDir: string;
  changedPaths: Array<string>;
  acceptDiskPaths?: Array<string>;
  skipBaselinePaths?: Array<string>;
}

export type RenameScope = 'all' | 'chat' | 'temp' | 'toggle';

export interface RenameVarParams {
  workspaceDir: string;
  oldName: string;
  newName: string;
  scope?: RenameScope;
}

export interface ResolvedFilePath {
  kind: string;
  id: string;
  file_path: string;
}

export type RootTextField =
  | 'description'
  | 'first_message'
  | 'scenario'
  | 'personality'
  | 'global_note'
  | 'creator_notes'
  | 'example_message'
  | 'variables'
  | 'toggles'
  | 'background_html';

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

export type RpcRequest =
  | { cmd: 'open_archive_unpack'; params: UnpackParams }
  | { cmd: 'init_new_workspace'; params: InitParams }
  | { cmd: 'load_workspace'; params: WorkspaceDirParams }
  | { cmd: 'close_workspace'; params: WorkspaceDirParams }
  | { cmd: 'reload_workspace_paths'; params: ReloadPathsParams }
  | { cmd: 'patch_workspace'; params: PatchWorkspaceParams }
  | { cmd: 'save_workspace'; params: SaveParams }
  | { cmd: 'pack_workspace'; params: PackParams }
  | { cmd: 'preview_push_to_uimori'; params: UimoriPushParams }
  | { cmd: 'push_to_uimori'; params: UimoriPushParams }
  | { cmd: 'list_uimori_library'; params: UimoriListParams }
  | { cmd: 'pull_from_uimori'; params: UimoriPullParams }
  | { cmd: 'get_uimori_link'; params: WorkspaceDirParams }
  | { cmd: 'find_linked_workspace'; params: FindLinkedWorkspaceParams }
  | { cmd: 'doctor_target'; params: DoctorParams }
  | { cmd: 'rename_variable'; params: RenameVarParams }
  | { cmd: 'simulate_single_regex'; params: SimSingleRegexParams }
  | { cmd: 'diff_targets'; params: DiffParams }
  | { cmd: 'diagnose_workspace'; params: DiagnoseParams }
  | { cmd: 'simulate_workspace'; params: SimulateParams }
  | { cmd: 'run_workspace_tests'; params: RunTestsParams }
  | { cmd: 'manage_assets'; params: ManageAssetsParams }
  | { cmd: 'inspect_dropped_path'; params: InspectPathParams }
  | { cmd: 'open_in_os'; params: OpenInOsParams };

export interface RunTestsParams {
  workspaceDir: string;
  suitePath?: string;
  document?: WorkspaceDocument;
  patches?: Array<WorkspacePatch>;
}

export interface SaveConflict {
  path: string;
  baseline: string;
  ours: string;
  disk: string;
  disk_deleted: boolean;
  ours_deleted: boolean;
}

export interface SaveParams {
  workspaceDir: string;
  document?: WorkspaceDocument;
  forcePaths?: Array<string>;
}

export interface ScenarioRunReport {
  name: string;
  suite_file: string;
  ok: boolean;
  turn_count: number;
  passed_turns: number;
  failed_turns: number;
  turns: Array<TurnRunReport>;
}

export type Severity = 'error' | 'warning' | 'info';

export interface SimChatMessage {
  role: string;
  content: string;
  id?: string | null;
  time?: number | null;
}

export interface SimSingleRegexParams {
  rule: RegexItem;
  sampleText: string;
  userName?: string;
  variables?: Record<string, string>;
  toggles?: Record<string, string>;
  document?: WorkspaceDocument;
  workspaceDir?: string;
  patches?: Array<WorkspacePatch>;
}

export interface SimulateParams {
  request: Partial<SimulateRequest> & Pick<SimulateRequest, 'message' | 'mode'>;
  document?: WorkspaceDocument;
  workspaceDir?: string;
  patches?: Array<WorkspacePatch>;
}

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
  chat_history?: Array<SimChatMessage>;
  persona_prompt?: string | null;
  author_note?: string | null;
  scan_depth?: number | null;
  enable_recursion?: boolean;
  seed?: number;
  llm_mock?: string | null;
  greeting_index?: number | null;
}

export interface SimulateResult {
  active_lore: Array<ActivatedLore>;
  prompt_blocks?: Array<SimulatedPromptBlock>;
  compiled_messages?: Array<CompiledPromptMessage>;
  unexpanded_cbs?: Array<string>;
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

export interface TestSuiteReport {
  ok: boolean;
  suite_files: Array<string>;
  scenario_count: number;
  passed_scenarios: number;
  failed_scenarios: number;
  scenarios: Array<ScenarioRunReport>;
}

export interface TriggerTrace {
  name: string;
  event: string;
  executed: boolean;
  reason: string;
}

export interface TurnRunReport {
  turn_index: number;
  name?: string | null;
  user: string;
  ok: boolean;
  failures: Array<string>;
  after_regex: string;
  active_lore: Array<string>;
  resolved_variables: Record<string, string>;
  estimated_tokens: number;
  unexpanded_cbs: Array<string>;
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
  content_kind?: string;
  persona_sync?: PersonaSync;
  target_id: string;
  title: string;
  last_revision?: number | null;
  asset_hashes: Record<string, string>;
}

export interface UimoriListParams {
  baseUrl: string;
  accessToken?: string | null;
}

export interface UimoriPullParams {
  targetDir: string;
  request: UimoriPullRequest;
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

export interface UimoriPushParams {
  workspaceDir: string;
  request: UimoriPushRequest;
}

export interface UimoriPushRequest {
  base_url: string;
  access_token?: string | null;
  create_chat: boolean;
  create_new?: boolean;
  force_rehash?: boolean;
  keep_remote_assets?: boolean;
  allow_empty_assets?: boolean;
  content_kind?: string | null;
  target_id?: string | null;
  expected_revision?: number | null;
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
  persona_sync?: PersonaSync;
  warnings?: Array<string>;
  unsupported_findings?: Array<UnsupportedFinding>;
}

export interface UnpackParams {
  sourcePath: string;
  targetDir: string;
}

export interface UnsupportedFinding {
  code: string;
  params?: unknown;
  message: string;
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

export interface WorkspaceDirParams {
  workspaceDir: string;
}

export interface WorkspaceDocument {
  workspace_dir: string;
  kind: ArtifactKind;
  manifest: WorkspaceManifest;
  description: string;
  first_message: string;
  scenario: string;
  personality: string;
  global_note: string;
  creator_notes: string;
  example_message: string;
  variables: string;
  toggles: string;
  background_html: string;
  onboarding?: CharacterOnboarding | null;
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

export type WorkspacePatch =
  | { op: 'set_manifest'; manifest: WorkspaceManifest }
  | { op: 'set_root_field'; field: RootTextField; value: string }
  | { op: 'set_onboarding'; onboarding?: CharacterOnboarding | null }
  | { op: 'set_greetings'; greetings: Array<GreetingItem> }
  | { op: 'upsert_greeting'; index: number; item: GreetingItem }
  | { op: 'set_lorebook'; lorebook: Array<LorebookItem> }
  | { op: 'upsert_lorebook_item'; index: number; item: LorebookItem }
  | { op: 'set_lua_triggers'; lua_triggers: Array<LuaTriggerItem> }
  | { op: 'upsert_lua_trigger'; index: number; item: LuaTriggerItem }
  | { op: 'set_regex_scripts'; regex_scripts: Array<RegexItem> }
  | { op: 'upsert_regex_script'; index: number; item: RegexItem }
  | { op: 'set_trigger_scripts'; trigger_scripts: unknown[] }
  | { op: 'set_prompts'; prompts: Array<PromptBlockItem> }
  | { op: 'upsert_prompt_block'; index: number; item: PromptBlockItem };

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
