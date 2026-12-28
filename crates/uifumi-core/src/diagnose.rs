use crate::{
    cbs::{analyze_cbs_with_cst, CbsNode, LineIndex, Severity},
    codec_charx::normalize_regex_type,
    diagnose_rules::{
        check_lore_folder_integrity, check_lore_order_dangling_folders, check_onboarding_config,
        check_toggles_and_variables, parse_risu_regex_flag, parse_risu_variables,
        scan_onboarding_html, scan_risu_dompurify_hazards, DomPurifyHazard,
    },
    lua_analysis::{analyze_lua_detailed, LuaVarWritePattern},
    simulate::{compile_cached_regex, parse_lore_decorators, parse_lore_regex_spec},
    workspace::{load_workspace, ArtifactKind, WorkspaceDocument},
    Result,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DiagnosticFinding {
    pub section: String,
    pub code: String,
    pub severity: Severity,
    pub file: String,
    pub line: usize,
    pub column: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub end_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub end_column: Option<usize>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct VarLocation {
    pub file: String,
    pub line: usize,
    pub scope: String,
    pub access: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DiagnosisReport {
    pub ok: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub findings: Vec<DiagnosticFinding>,
    #[cfg_attr(test, ts(type = "Record<string, VarLocation[]>"))]
    pub var_references: BTreeMap<String, Vec<VarLocation>>,
}

const MAX_WORKSPACE_WALK_DEPTH: usize = 32;

fn img_src_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)<img\b[^>]*?\bsrc\s*=\s*["']([^"']+)["']"#).unwrap())
}

fn embedded_asset_uri_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"embedd?ed://assets/[^\s"'<>)}\]]+"#).unwrap())
}

fn strip_final_extension(path: &str) -> Option<&str> {
    let last_slash = path.rfind('/');
    let dot = path.rfind('.')?;
    match last_slash {
        Some(slash) if dot <= slash + 1 => None,
        None if dot == 0 => None,
        _ => Some(&path[..dot]),
    }
}

fn normalize_asset_ref(raw: &str) -> String {
    let stripped = raw
        .strip_prefix("embeded://")
        .or_else(|| raw.strip_prefix("embedded://"))
        .unwrap_or(raw);
    stripped
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string()
}

fn validate_js_regex_flags(flag: &str) -> Option<String> {
    let mut seen = HashSet::new();
    for ch in flag.chars() {
        if !matches!(ch, 'g' | 'i' | 'm' | 's' | 'u' | 'v' | 'y' | 'd') {
            return Some(format!("지원하지 않는 정규식 플래그 문자입니다: '{ch}'"));
        }
        if !seen.insert(ch) {
            return Some(format!("중복된 정규식 플래그 문자입니다: '{ch}'"));
        }
    }
    None
}

fn is_v8_supported_fancy_limitation(err: &str) -> bool {
    err.contains("Look-behind assertion without constant size")
}

fn root_doc_labels(kind: ArtifactKind) -> (&'static str, &'static str) {
    match kind {
        ArtifactKind::Risup => ("main-prompt.md", "jailbreak.md"),
        ArtifactKind::Charx | ArtifactKind::Risum => ("description.md", "first-message.md"),
    }
}

fn check_stale_charx_module_metadata(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if doc.kind != ArtifactKind::Charx {
        return;
    }
    let current_name = doc.manifest.name.trim();
    if current_name.is_empty() {
        return;
    }
    let raw = crate::workspace::read_raw_sidecar(workspace_dir);
    let Some(mod_obj) = raw
        .module_json
        .as_ref()
        .and_then(|v| v.get("module").or(Some(v)))
        .and_then(serde_json::Value::as_object)
    else {
        return;
    };
    let stale_name = mod_obj
        .get("name")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.strip_suffix(" Module"))
        .map(str::trim)
        .filter(|base| !base.is_empty() && *base != current_name);
    let stale_desc = mod_obj
        .get("description")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.strip_prefix("Module for "))
        .map(str::trim)
        .filter(|base| !base.is_empty() && *base != current_name);
    if stale_name.is_some() || stale_desc.is_some() {
        let found_name = mod_obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let found_desc = mod_obj
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        findings.push(DiagnosticFinding {
            section: "manifest".into(),
            code: "charx.stale_module_name".into(),
            severity: Severity::Warning,
            file: "uifumi.yaml".into(),
            line: 1,
            column: 1,
            end_line: None,
            end_column: None,
            message: format!(
                "내장 module.risum 메타데이터(name={found_name:?}, description={found_desc:?})가 현재 uifumi.yaml name({current_name:?})과 다릅니다. 개명 후 잔여 이름이라면 .uifumi/raw.json의 module_json을 갱신하거나 다시 unpack하세요."
            ),
        });
    }
}

pub fn append_workspace_sidecar_diagnostics(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    report: &mut DiagnosisReport,
) {
    if !workspace_dir.is_dir() {
        return;
    }
    let mut sidecar_findings = Vec::new();
    check_lore_order_dangling_folders(workspace_dir, &mut sidecar_findings);
    check_stale_charx_module_metadata(workspace_dir, doc, &mut sidecar_findings);
    if !sidecar_findings.is_empty() {
        report.findings.extend(sidecar_findings);
        report.error_count = report
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        report.warning_count = report
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
            .count();
        report.ok = report.error_count == 0;
    }
}

pub fn diagnose_workspace(workspace_dir: &Path) -> Result<DiagnosisReport> {
    let doc = load_workspace(workspace_dir)?;
    Ok(diagnose_loaded_workspace(workspace_dir, &doc))
}

pub(crate) fn diagnose_loaded_workspace(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
) -> DiagnosisReport {
    let mut report = diagnose_document(doc);
    append_workspace_sidecar_diagnostics(workspace_dir, doc, &mut report);
    report
}

pub(crate) fn parallel_map<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 {
        return vec![f(&items[0])];
    }

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 16)
        .min(items.len());

    let next_idx = AtomicUsize::new(0);
    let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    let slots_mutex = std::sync::Mutex::new(&mut slots);

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= items.len() {
                    break;
                }
                let val = f(&items[idx]);
                if let Ok(mut guard) = slots_mutex.lock() {
                    guard[idx] = Some(val);
                }
            });
        }
    });

    slots
        .into_iter()
        .map(|opt| opt.expect("worker slot filled"))
        .collect()
}

pub fn discover_workspaces(root_dir: &Path) -> Result<Vec<PathBuf>> {
    if root_dir.join("uifumi.yaml").is_file() {
        return Ok(vec![root_dir.to_path_buf()]);
    }
    let mut out = Vec::new();
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<()> {
        if depth > MAX_WORKSPACE_WALK_DEPTH {
            return Ok(());
        }
        if dir.join("uifumi.yaml").is_file() {
            out.push(dir.to_path_buf());
            return Ok(());
        }
        let mut children: Vec<PathBuf> = fs::read_dir(dir)?
            .filter_map(|e| e.ok())
            .filter(|ent| ent.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .map(|ent| ent.path())
            .filter(|p| {
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    return false;
                };
                !name.starts_with('.') && !matches!(name, "node_modules" | "target" | "dist")
            })
            .collect();
        children.sort();
        for child in children {
            walk(&child, depth + 1, out)?;
        }
        Ok(())
    }
    if root_dir.is_dir() {
        walk(root_dir, 0, &mut out)?;
    }
    Ok(out)
}

pub fn diagnose_workspaces_parallel(dirs: &[PathBuf]) -> Vec<(PathBuf, Result<DiagnosisReport>)> {
    parallel_map(dirs, |dir| (dir.clone(), diagnose_workspace(dir)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextCheckMode {
    Markdown,
    Html,
    OnboardingHtml,
    RegexOut,
}

fn blank_range_preserving_newlines(buf: &mut [u8], start: usize, end: usize) {
    let clamped_end = end.min(buf.len());
    for b in &mut buf[start.min(clamped_end)..clamped_end] {
        if *b != b'\n' {
            *b = b' ';
        }
    }
}

fn mask_cbs_comments_in_nodes(nodes: &[CbsNode], buf: &mut [u8]) {
    for node in nodes {
        match node {
            CbsNode::Comment { span, .. } => {
                blank_range_preserving_newlines(buf, span.start, span.end);
            }
            CbsNode::Block {
                header_segments,
                then_body,
                else_body,
                ..
            } => {
                for seg in header_segments {
                    mask_cbs_comments_in_nodes(&seg.nodes, buf);
                }
                mask_cbs_comments_in_nodes(then_body, buf);
                if let Some(eb) = else_body {
                    mask_cbs_comments_in_nodes(eb, buf);
                }
            }
            CbsNode::Macro { segments, .. } => {
                for seg in segments {
                    mask_cbs_comments_in_nodes(&seg.nodes, buf);
                }
            }
            CbsNode::Text { .. } | CbsNode::StrayCloser { .. } | CbsNode::StrayElse { .. } => {}
        }
    }
}

fn mask_html_comments_preserving_bytes(text: &str, buf: &mut [u8]) {
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find("<!--") {
        let start = cursor + rel;
        let end = text[start + 4..]
            .find("-->")
            .map(|close_rel| start + 4 + close_rel + 3)
            .unwrap_or(text.len());
        blank_range_preserving_newlines(buf, start, end);
        cursor = end;
    }
}

fn mask_markdown_code_preserving_bytes(text: &str, buf: &mut [u8]) {
    if !text.contains('`') && !text.contains("~~~") {
        return;
    }
    let mut active_fence: Option<(char, usize)> = None;
    let mut offset = 0usize;

    for line in text.split('\n') {
        let line_len = line.len();
        let line_end = offset + line_len;
        let trimmed = line.trim_start();

        if let Some((fence_ch, fence_len)) = active_fence {
            let run = trimmed.chars().take_while(|&c| c == fence_ch).count();
            if run >= fence_len && trimmed[run * fence_ch.len_utf8()..].trim().is_empty() {
                active_fence = None;
            }
            blank_range_preserving_newlines(buf, offset, line_end);
            offset = (line_end + 1).min(text.len());
            continue;
        }

        if let Some(first_ch) = trimmed.chars().next() {
            if first_ch == '`' || first_ch == '~' {
                let run = trimmed.chars().take_while(|&c| c == first_ch).count();
                if run >= 3 {
                    let rest = &trimmed[run..];
                    if first_ch != '`' || !rest.contains('`') {
                        active_fence = Some((first_ch, run));
                        blank_range_preserving_newlines(buf, offset, line_end);
                        offset = (line_end + 1).min(text.len());
                        continue;
                    }
                }
            }
        }

        if line.contains('`') {
            let bytes = line.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    let mut tick_len = 1usize;
                    while i + tick_len < bytes.len() && bytes[i + tick_len] == b'`' {
                        tick_len += 1;
                    }
                    let content_start = i + tick_len;
                    let mut j = content_start;
                    let mut closed_at = None;
                    while j < bytes.len() {
                        if bytes[j] == b'`' {
                            let mut close_len = 1usize;
                            while j + close_len < bytes.len() && bytes[j + close_len] == b'`' {
                                close_len += 1;
                            }
                            if close_len == tick_len {
                                closed_at = Some(j + close_len);
                                break;
                            }
                            j += close_len;
                        } else {
                            j += 1;
                        }
                    }
                    if let Some(end_pos) = closed_at {
                        blank_range_preserving_newlines(buf, offset + i, offset + end_pos);
                        i = end_pos;
                        continue;
                    }
                    i = content_start;
                } else {
                    i += 1;
                }
            }
        }

        offset = (line_end + 1).min(text.len());
    }
}

fn build_masked_scan_text(text: &str, nodes: &[CbsNode], mode: TextCheckMode) -> String {
    let mut buf = text.as_bytes().to_vec();
    mask_cbs_comments_in_nodes(nodes, &mut buf);
    mask_html_comments_preserving_bytes(text, &mut buf);
    if mode == TextCheckMode::Markdown {
        mask_markdown_code_preserving_bytes(text, &mut buf);
    }
    String::from_utf8(buf).unwrap_or_else(|_| text.to_string())
}

fn is_ignored_asset_target(raw: &str, mode: TextCheckMode) -> bool {
    if raw.is_empty()
        || raw.starts_with("http://")
        || raw.starts_with("https://")
        || raw.starts_with("data:")
        || raw.starts_with("blob:")
        || raw.starts_with("//")
        || raw.starts_with('#')
        || raw.contains("{{")
    {
        return true;
    }
    if mode == TextCheckMode::RegexOut && raw.contains('$') {
        return true;
    }
    if let Some(rest) = raw.strip_prefix('$') {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    (raw.contains('{') && raw.contains('}'))
        || (raw.contains('<') && raw.contains('>'))
        || raw.contains("...")
        || raw.contains('…')
        || raw.contains('*')
}

#[derive(Clone)]
struct ScannedAssetRef {
    line: usize,
    column: usize,
    end_line: usize,
    end_column: usize,
    raw: String,
    normalized: String,
}

#[derive(Clone)]
struct TrackedVarRef {
    name: String,
    loc: VarLocation,
    column: usize,
    end_line: Option<usize>,
    end_column: Option<usize>,
}

type FirstReadSpan = (String, usize, usize, Option<usize>, Option<usize>);

struct DiagnoseAccum {
    defined_chat_vars: HashSet<String>,
    dynamic_chat_writes: Vec<LuaVarWritePattern>,
    defined_temp_vars: HashSet<String>,
    var_refs: BTreeMap<String, Vec<VarLocation>>,
    first_read_span: HashMap<(String, &'static str), FirstReadSpan>,
    findings: Vec<DiagnosticFinding>,
    seen_text_keys: HashSet<String>,
}

impl DiagnoseAccum {
    fn record_var_ref(&mut self, item: TrackedVarRef) {
        if item.loc.access == "read" {
            let scope_key: Option<&'static str> = match item.loc.scope.as_str() {
                "chat" => Some("chat"),
                "temp" => Some("temp"),
                _ => None,
            };
            if let Some(sk) = scope_key {
                self.first_read_span
                    .entry((item.name.clone(), sk))
                    .or_insert_with(|| {
                        (
                            item.loc.file.clone(),
                            item.loc.line,
                            item.column,
                            item.end_line,
                            item.end_column,
                        )
                    });
            }
        }
        self.var_refs.entry(item.name).or_default().push(item.loc);
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn text_unit_hash(text: &str, mode: TextCheckMode) -> u64 {
    let mode_tag = match mode {
        TextCheckMode::Markdown => 1u64,
        TextCheckMode::Html => 2u64,
        TextCheckMode::RegexOut => 3u64,
        TextCheckMode::OnboardingHtml => 4u64,
    };
    fnv1a_64(text.as_bytes()) ^ (mode_tag.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

#[derive(Clone)]
struct CachedTextUnit {
    hash: u64,
    cbs_findings: Vec<DiagnosticFinding>,
    defined_chat_vars: Vec<String>,
    defined_temp_vars: Vec<String>,
    var_refs: Vec<TrackedVarRef>,
    asset_refs: Vec<ScannedAssetRef>,
    dompurify_hazards: Vec<DomPurifyHazard>,
}

#[derive(Clone)]
struct CachedLuaUnit {
    hash: u64,
    findings: Vec<DiagnosticFinding>,
    defined_chat_vars: Vec<String>,
    dynamic_writes: Vec<LuaVarWritePattern>,
    var_refs: Vec<TrackedVarRef>,
}

#[derive(Default, Clone)]
pub struct IncrementalDiagnosisCache {
    text_units: HashMap<String, CachedTextUnit>,
    lua_units: HashMap<String, CachedLuaUnit>,
}

fn analyze_text_unit(file: &str, text: &str, mode: TextCheckMode) -> CachedTextUnit {
    let hash = text_unit_hash(text, mode);
    if text.is_empty() {
        return CachedTextUnit {
            hash,
            cbs_findings: Vec::new(),
            defined_chat_vars: Vec::new(),
            defined_temp_vars: Vec::new(),
            var_refs: Vec::new(),
            asset_refs: Vec::new(),
            dompurify_hazards: Vec::new(),
        };
    }

    let (analysis, cst_nodes, line_index) = analyze_cbs_with_cst(text);
    let masked = build_masked_scan_text(text, &cst_nodes, mode);
    let masked_bytes = masked.as_bytes();

    let mut cbs_findings = Vec::with_capacity(analysis.issues.len());
    for issue in analysis.issues {
        cbs_findings.push(DiagnosticFinding {
            section: "cbs".into(),
            code: issue.code,
            severity: issue.severity,
            file: file.to_string(),
            line: issue.line,
            column: issue.column,
            end_line: Some(issue.end_line),
            end_column: Some(issue.end_column),
            message: issue.message,
        });
    }

    let mut defined_chat_vars = Vec::new();
    let mut defined_temp_vars = Vec::new();
    let mut var_refs = Vec::with_capacity(analysis.usages.len());
    for usage in analysis.usages {
        if usage.access == "write" || usage.access == "update" {
            if usage.scope == "temp" {
                defined_temp_vars.push(usage.name.clone());
            } else if usage.scope == "chat" {
                defined_chat_vars.push(usage.name.clone());
            }
        }
        var_refs.push(TrackedVarRef {
            name: usage.name,
            loc: VarLocation {
                file: file.to_string(),
                line: usage.line,
                scope: usage.scope,
                access: usage.access,
            },
            column: usage.column,
            end_line: Some(usage.end_line),
            end_column: Some(usage.end_column),
        });
    }

    let mut asset_refs = Vec::new();
    for cbs_asset in analysis.asset_refs {
        if mode == TextCheckMode::Markdown
            && masked_bytes.get(cbs_asset.byte_offset) == Some(&b' ')
        {
            continue;
        }
        if is_ignored_asset_target(&cbs_asset.target, mode) {
            continue;
        }
        asset_refs.push(ScannedAssetRef {
            line: cbs_asset.line,
            column: cbs_asset.column,
            end_line: cbs_asset.end_line,
            end_column: cbs_asset.end_column,
            normalized: normalize_asset_ref(&cbs_asset.target),
            raw: cbs_asset.target,
        });
    }

    let mut seen_asset_spans: HashSet<(usize, usize)> = HashSet::new();
    if masked.contains("<img") || masked.contains("<IMG") {
        for cap in img_src_attr_re().captures_iter(&masked) {
            let Some(src_m) = cap.get(1) else {
                continue;
            };
            let raw = src_m.as_str().trim();
            if is_ignored_asset_target(raw, mode) {
                continue;
            }
            seen_asset_spans.insert((src_m.start(), src_m.end()));
            let (line, column) = line_index.line_col(text, src_m.start());
            let (end_line, end_column) = line_index.line_col(text, src_m.end());
            asset_refs.push(ScannedAssetRef {
                line,
                column,
                end_line,
                end_column,
                normalized: normalize_asset_ref(raw),
                raw: raw.to_string(),
            });
        }
    }

    if matches!(mode, TextCheckMode::Html | TextCheckMode::OnboardingHtml)
        && masked.contains("embed")
    {
        for m in embedded_asset_uri_re().find_iter(&masked) {
            if seen_asset_spans
                .iter()
                .any(|&(s, e)| m.start() >= s && m.end() <= e)
            {
                continue;
            }
            let raw = m.as_str().trim();
            if is_ignored_asset_target(raw, mode) {
                continue;
            }
            let (line, column) = line_index.line_col(text, m.start());
            let (end_line, end_column) = line_index.line_col(text, m.end());
            asset_refs.push(ScannedAssetRef {
                line,
                column,
                end_line,
                end_column,
                normalized: normalize_asset_ref(raw),
                raw: raw.to_string(),
            });
        }
    }

    let mut dompurify_hazards = scan_risu_dompurify_hazards(text, &masked, &line_index);
    if mode == TextCheckMode::OnboardingHtml {
        let (ob_writes, ob_hazards) = scan_onboarding_html(text, &masked, &line_index);
        for write in ob_writes {
            defined_chat_vars.push(write.name.clone());
            var_refs.push(TrackedVarRef {
                name: write.name,
                loc: VarLocation {
                    file: file.to_string(),
                    line: write.line,
                    scope: "chat".into(),
                    access: "write".into(),
                },
                column: write.column,
                end_line: Some(write.end_line),
                end_column: Some(write.end_column),
            });
        }
        dompurify_hazards.extend(ob_hazards);
    }

    CachedTextUnit {
        hash,
        cbs_findings,
        defined_chat_vars,
        defined_temp_vars,
        var_refs,
        asset_refs,
        dompurify_hazards,
    }
}

fn analyze_lua_unit(file: &str, code: &str) -> CachedLuaUnit {
    let hash = fnv1a_64(code.as_bytes());
    if code.trim().is_empty() {
        return CachedLuaUnit {
            hash,
            findings: Vec::new(),
            defined_chat_vars: Vec::new(),
            dynamic_writes: Vec::new(),
            var_refs: Vec::new(),
        };
    }

    let mut findings = Vec::new();
    let mut defined_chat_vars = Vec::new();
    let mut dynamic_writes = Vec::new();
    let mut var_refs = Vec::new();

    match analyze_lua_detailed(code) {
        Ok(report) => {
            let line_index = LineIndex::new(code);
            for lint in report.lints {
                findings.push(DiagnosticFinding {
                    section: "lua".into(),
                    code: lint.code.into(),
                    severity: lint.severity,
                    file: file.to_string(),
                    line: lint.line,
                    column: lint.column,
                    end_line: None,
                    end_column: None,
                    message: lint.message,
                });
            }
            for pat in report.dynamic_writes {
                if !dynamic_writes.contains(&pat) {
                    dynamic_writes.push(pat);
                }
            }
            for hit in report.hits {
                if hit.access == "write" && hit.scope == "chat" {
                    defined_chat_vars.push(hit.effective_var.clone());
                }
                let (_, col) = line_index.line_col(code, hit.token_start);
                let (end_line, end_col) = line_index.line_col(code, hit.token_end);
                var_refs.push(TrackedVarRef {
                    name: hit.effective_var,
                    loc: VarLocation {
                        file: file.to_string(),
                        line: hit.line,
                        scope: hit.scope.into(),
                        access: hit.access.into(),
                    },
                    column: col,
                    end_line: Some(end_line),
                    end_column: Some(end_col),
                });
            }
        }
        Err(errors) => {
            for err in errors {
                findings.push(DiagnosticFinding {
                    section: "lua".into(),
                    code: "lua.syntax-error".into(),
                    severity: Severity::Error,
                    file: file.to_string(),
                    line: err.line,
                    column: err.column,
                    end_line: None,
                    end_column: None,
                    message: format!("Lua 문법 오류: {}", err.message),
                });
            }
        }
    }

    CachedLuaUnit {
        hash,
        findings,
        defined_chat_vars,
        dynamic_writes,
        var_refs,
    }
}

fn merge_text_unit(
    file: &str,
    unit: &CachedTextUnit,
    asset_keys: &HashSet<String>,
    acc: &mut DiagnoseAccum,
) {
    acc.findings.extend(unit.cbs_findings.iter().cloned());
    for v in &unit.defined_chat_vars {
        acc.defined_chat_vars.insert(v.clone());
    }
    for v in &unit.defined_temp_vars {
        acc.defined_temp_vars.insert(v.clone());
    }
    for tracked in &unit.var_refs {
        acc.record_var_ref(tracked.clone());
    }
    for hazard in &unit.dompurify_hazards {
        acc.findings.push(DiagnosticFinding {
            section: "html".into(),
            code: hazard.code.into(),
            severity: Severity::Warning,
            file: file.to_string(),
            line: hazard.line,
            column: hazard.column,
            end_line: Some(hazard.end_line),
            end_column: Some(hazard.end_column),
            message: hazard.message.clone(),
        });
    }
    for asset in &unit.asset_refs {
        if !asset_keys.contains(&asset.normalized) {
            acc.findings.push(DiagnosticFinding {
                section: "assets".into(),
                code: "assets.missing-reference".into(),
                severity: Severity::Warning,
                file: file.to_string(),
                line: asset.line,
                column: asset.column,
                end_line: Some(asset.end_line),
                end_column: Some(asset.end_column),
                message: format!(
                    "에셋 참조 '{}'에 해당하는 파일이 assets/ 폴더에 없습니다.",
                    asset.raw
                ),
            });
        }
    }
}

fn check_text_block_cached(
    cache_key: String,
    file: String,
    text: &str,
    mode: TextCheckMode,
    asset_keys: &HashSet<String>,
    cache: Option<&mut IncrementalDiagnosisCache>,
    acc: &mut DiagnoseAccum,
) {
    if text.is_empty() {
        return;
    }
    if let Some(cache) = cache {
        acc.seen_text_keys.insert(cache_key.clone());
        let h = text_unit_hash(text, mode);
        let needs_rebuild = cache
            .text_units
            .get(&cache_key)
            .is_none_or(|entry| entry.hash != h);
        if needs_rebuild {
            let built = analyze_text_unit(&file, text, mode);
            cache.text_units.insert(cache_key.clone(), built);
        }
        if let Some(unit) = cache.text_units.get(&cache_key) {
            merge_text_unit(&file, unit, asset_keys, acc);
        }
    } else {
        let unit = analyze_text_unit(&file, text, mode);
        merge_text_unit(&file, &unit, asset_keys, acc);
    }
}

pub fn diagnose_document(doc: &WorkspaceDocument) -> DiagnosisReport {
    diagnose_document_inner(doc, None)
}

pub fn diagnose_document_incremental(
    doc: &WorkspaceDocument,
    cache: &mut IncrementalDiagnosisCache,
) -> DiagnosisReport {
    diagnose_document_inner(doc, Some(cache))
}

fn diagnose_document_inner(
    doc: &WorkspaceDocument,
    mut cache: Option<&mut IncrementalDiagnosisCache>,
) -> DiagnosisReport {
    let defined_chat_vars: HashSet<String> =
        parse_risu_variables(&doc.variables).into_keys().collect();

    let mut acc = DiagnoseAccum {
        defined_chat_vars,
        dynamic_chat_writes: Vec::new(),
        defined_temp_vars: HashSet::new(),
        var_refs: BTreeMap::new(),
        first_read_span: HashMap::new(),
        findings: Vec::new(),
        seen_text_keys: HashSet::new(),
    };
    let mut seen_lua_keys: HashSet<String> = HashSet::new();

    let mut asset_keys: HashSet<String> = HashSet::new();
    for a in &doc.assets {
        let norm_path = normalize_asset_ref(&a.path);
        if let Some(no_ext) = strip_final_extension(&norm_path) {
            asset_keys.insert(no_ext.to_string());
        }
        if let Some(base) = Path::new(&norm_path).file_name().and_then(|s| s.to_str()) {
            asset_keys.insert(base.to_string());
        }
        if !a.name.is_empty() {
            asset_keys.insert(a.name.clone());
        }
        for alias in &a.aliases {
            asset_keys.insert(alias.clone());
            if !a.ext.is_empty() {
                asset_keys.insert(format!("{alias}.{}", a.ext));
            }
        }
        asset_keys.insert(norm_path);
    }

    let (desc_label, first_label) = root_doc_labels(doc.kind);
    let root_blocks = [
        (desc_label, &doc.description, TextCheckMode::Markdown),
        (first_label, &doc.first_message, TextCheckMode::Markdown),
        ("scenario.md", &doc.scenario, TextCheckMode::Markdown),
        ("personality.md", &doc.personality, TextCheckMode::Markdown),
        ("global-note.md", &doc.global_note, TextCheckMode::Markdown),
        (
            "creator-notes.md",
            &doc.creator_notes,
            TextCheckMode::Markdown,
        ),
        (
            "example-message.md",
            &doc.example_message,
            TextCheckMode::Markdown,
        ),
        (
            "styles/background.html",
            &doc.background_html,
            TextCheckMode::Html,
        ),
    ];
    for (label, text, mode) in root_blocks {
        check_text_block_cached(
            format!("root:{label}"),
            label.into(),
            text,
            mode,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }
    check_toggles_and_variables(&doc.toggles, &doc.variables, &mut acc.findings);

    if let Some(ref ob) = doc.onboarding {
        check_onboarding_config(ob, &mut acc.findings);
        for q in &ob.questions {
            let var_name = q.var_name.trim();
            if !var_name.is_empty() {
                acc.defined_chat_vars.insert(var_name.to_string());
                acc.record_var_ref(TrackedVarRef {
                    name: var_name.to_string(),
                    loc: VarLocation {
                        file: "onboarding/config.yaml".into(),
                        line: 1,
                        scope: "chat".into(),
                        access: "write".into(),
                    },
                    column: 1,
                    end_line: None,
                    end_column: None,
                });
            }
        }
        check_text_block_cached(
            "onboarding:index.html".into(),
            "onboarding/index.html".into(),
            &ob.html,
            TextCheckMode::OnboardingHtml,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
        check_text_block_cached(
            "onboarding:floating-button.html".into(),
            "onboarding/floating-button.html".into(),
            &ob.floating_button_html,
            TextCheckMode::OnboardingHtml,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }

    for (idx, g) in doc.greetings.iter().enumerate() {
        check_text_block_cached(
            format!("greet:{idx}:{}", g.file_path),
            g.file_path.clone(),
            &g.content,
            TextCheckMode::Markdown,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }

    for (idx, lore) in doc.lorebook.iter().enumerate() {
        if lore.mode != "folder" {
            let file = if lore.file_path.is_empty() {
                format!("lorebook/{}", lore.comment)
            } else {
                lore.file_path.clone()
            };
            check_text_block_cached(
                format!("lore:{idx}:{file}"),
                file.clone(),
                &lore.content,
                TextCheckMode::Markdown,
                &asset_keys,
                cache.as_deref_mut(),
                &mut acc,
            );
            let parsed_decs = parse_lore_decorators(&lore.content);
            for (dec_line, dec_name) in parsed_decs.unknown {
                acc.findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.unknown-decorator".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: dec_line,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: format!(
                        "알 수 없는 RisuAI 로어북 데코레이터 '@@{dec_name}'입니다(데코레이터 이름은 대소문자를 구분합니다)."
                    ),
                });
            }
            if lore.use_regex {
                if !lore.keys.trim().is_empty() {
                    let (pat, flags, is_literal) = parse_lore_regex_spec(&lore.keys);
                    if is_literal {
                        if let Some(msg) = validate_js_regex_flags(&flags) {
                            acc.findings.push(DiagnosticFinding {
                                section: "lore".into(),
                                code: "lore.invalid-regex".into(),
                                severity: Severity::Error,
                                file: file.clone(),
                                line: 1,
                                column: 1,
                                end_line: None,
                                end_column: None,
                                message: format!("로어북 정규식 키워드 플래그 오류: {msg}"),
                            });
                        }
                    }
                    if let Err(err) = compile_cached_regex(pat, &flags) {
                        if !is_v8_supported_fancy_limitation(&err) {
                            acc.findings.push(DiagnosticFinding {
                                section: "lore".into(),
                                code: "lore.invalid-regex".into(),
                                severity: Severity::Error,
                                file: file.clone(),
                                line: 1,
                                column: 1,
                                end_line: None,
                                end_column: None,
                                message: format!("로어북 정규식 키워드 오류: {err}"),
                            });
                        }
                    }
                }
                if lore.selective && !lore.secondary_keys.trim().is_empty() {
                    let (pat, flags, is_literal) = parse_lore_regex_spec(&lore.secondary_keys);
                    if is_literal {
                        if let Some(msg) = validate_js_regex_flags(&flags) {
                            acc.findings.push(DiagnosticFinding {
                                section: "lore".into(),
                                code: "lore.invalid-regex".into(),
                                severity: Severity::Error,
                                file: file.clone(),
                                line: 1,
                                column: 1,
                                end_line: None,
                                end_column: None,
                                message: format!("로어북 보조 정규식 키워드 플래그 오류: {msg}"),
                            });
                        }
                    }
                    if let Err(err) = compile_cached_regex(pat, &flags) {
                        if !is_v8_supported_fancy_limitation(&err) {
                            acc.findings.push(DiagnosticFinding {
                                section: "lore".into(),
                                code: "lore.invalid-regex".into(),
                                severity: Severity::Error,
                                file,
                                line: 1,
                                column: 1,
                                end_line: None,
                                end_column: None,
                                message: format!("로어북 보조 정규식 키워드 오류: {err}"),
                            });
                        }
                    }
                }
            }
        }
    }
    check_lore_folder_integrity(doc, &mut acc.findings);

    for (idx, p) in doc.prompts.iter().enumerate() {
        let file = if p.file_path.is_empty() {
            format!("prompts/{}", p.id)
        } else {
            p.file_path.clone()
        };
        check_text_block_cached(
            format!("prompt:{idx}:{file}"),
            file.clone(),
            &p.text,
            TextCheckMode::Markdown,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
        if let Some(ref inner) = p.inner_format {
            check_text_block_cached(
                format!("prompt_inner:{idx}:{file}"),
                file,
                inner,
                TextCheckMode::Markdown,
                &asset_keys,
                cache.as_deref_mut(),
                &mut acc,
            );
        }
    }

    for (idx, sec) in doc.lua_triggers.iter().enumerate() {
        let file = if sec.file_path.is_empty() {
            format!(
                "scripts/lua/{}.lua",
                if sec.name.is_empty() {
                    format!("script_{}", idx + 1)
                } else {
                    sec.name.clone()
                }
            )
        } else {
            sec.file_path.clone()
        };
        if !sec.content.trim().is_empty() {
            let cache_key = format!("lua:{idx}:{file}");
            let unit_owned;
            let unit_ref: &CachedLuaUnit = if let Some(c) = cache.as_deref_mut() {
                seen_lua_keys.insert(cache_key.clone());
                let h = fnv1a_64(sec.content.as_bytes());
                let needs_rebuild = c
                    .lua_units
                    .get(&cache_key)
                    .is_none_or(|entry| entry.hash != h);
                if needs_rebuild {
                    let built = analyze_lua_unit(&file, &sec.content);
                    c.lua_units.insert(cache_key.clone(), built);
                }
                c.lua_units.get(&cache_key).expect("cached lua unit")
            } else {
                unit_owned = analyze_lua_unit(&file, &sec.content);
                &unit_owned
            };
            acc.findings.extend(unit_ref.findings.iter().cloned());
            for v in &unit_ref.defined_chat_vars {
                acc.defined_chat_vars.insert(v.clone());
            }
            for pat in &unit_ref.dynamic_writes {
                if !acc.dynamic_chat_writes.contains(pat) {
                    acc.dynamic_chat_writes.push(pat.clone());
                }
            }
            for tracked in &unit_ref.var_refs {
                acc.record_var_ref(tracked.clone());
            }
        }
    }

    let valid_regex_types = [
        "editinput",
        "editoutput",
        "editdisplay",
        "editprocess",
        "edittrans",
        "disabled",
    ];
    for (idx, rule) in doc.regex_scripts.iter().enumerate() {
        let file = if rule.file_path.is_empty() {
            format!("scripts/regex/{}", rule.comment)
        } else {
            rule.file_path.clone()
        };
        let norm_type = normalize_regex_type(&rule.regex_type);
        if !valid_regex_types.contains(&norm_type.as_str()) {
            acc.findings.push(DiagnosticFinding {
                section: "regex".into(),
                code: "regex.invalid-type".into(),
                severity: Severity::Warning,
                file: file.clone(),
                line: 1,
                column: 1,
                end_line: None,
                end_column: None,
                message: format!("알 수 없는 정규식 타입입니다: '{}'", rule.regex_type),
            });
        }
        let parsed_flag = parse_risu_regex_flag(&rule.flag, rule.able_flag);
        if rule.able_flag && !rule.flag.is_empty() {
            if let Some(msg) = parsed_flag.invalid_error {
                acc.findings.push(DiagnosticFinding {
                    section: "regex".into(),
                    code: "regex.invalid-flag".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: 1,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: msg,
                });
            }
        }
        if !rule.in_pattern.is_empty() {
            if parsed_flag.cbs && rule.in_pattern.contains("{{") {
                check_text_block_cached(
                    format!("regex_in:{idx}:{file}"),
                    file.clone(),
                    &rule.in_pattern,
                    TextCheckMode::RegexOut,
                    &asset_keys,
                    cache.as_deref_mut(),
                    &mut acc,
                );
            } else if let Err(err) = compile_cached_regex(&rule.in_pattern, &parsed_flag.js_flags) {
                if !is_v8_supported_fancy_limitation(&err) {
                    acc.findings.push(DiagnosticFinding {
                        section: "regex".into(),
                        code: "regex.invalid-pattern".into(),
                        severity: Severity::Error,
                        file: file.clone(),
                        line: 1,
                        column: 1,
                        end_line: None,
                        end_column: None,
                        message: format!("정규식 패턴 컴파일 실패: {err}"),
                    });
                }
            }
        }
        check_text_block_cached(
            format!("regex_out:{idx}:{file}"),
            file,
            &rule.out_pattern,
            TextCheckMode::RegexOut,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }

    if let Some(c) = cache {
        c.text_units.retain(|k, _| acc.seen_text_keys.contains(k));
        c.lua_units.retain(|k, _| seen_lua_keys.contains(k));
    }

    for trig in &doc.trigger_scripts {
        let Some(obj) = trig.as_object() else {
            continue;
        };
        if let Some(effects) = obj.get("effect").and_then(|v| v.as_array()) {
            for eff in effects {
                let Some(eo) = eff.as_object() else {
                    continue;
                };
                let etype = eo
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(etype.as_str(), "v2setvar" | "setvar") {
                    if let Some(var_name) = eo.get("var").and_then(|v| v.as_str()) {
                        if !var_name.is_empty() {
                            acc.defined_chat_vars.insert(var_name.to_string());
                        }
                    }
                }
            }
        }
    }

    for (var_name, locs) in &acc.var_refs {
        if let Some(first_chat) = locs.iter().find(|l| l.scope == "chat") {
            let defined = acc.defined_chat_vars.contains(var_name)
                || acc
                    .dynamic_chat_writes
                    .iter()
                    .any(|pat| pat.matches(var_name));
            if !defined {
                let (file, line, col, end_line, end_col) = acc
                    .first_read_span
                    .get(&(var_name.clone(), "chat"))
                    .cloned()
                    .unwrap_or_else(|| (first_chat.file.clone(), first_chat.line, 1, None, None));
                acc.findings.push(DiagnosticFinding {
                    section: "variables".into(),
                    code: "vars.undefined-read".into(),
                    severity: Severity::Warning,
                    file,
                    line,
                    column: col,
                    end_line,
                    end_column: end_col,
                    message: format!(
                        "변수 '{var_name}'은(는) 읽기만 있고 기본값이나 쓰기 호출이 발견되지 않았습니다."
                    ),
                });
            }
        }
        if let Some(first_temp) = locs.iter().find(|l| l.scope == "temp") {
            if !acc.defined_temp_vars.contains(var_name) {
                let (file, line, col, end_line, end_col) = acc
                    .first_read_span
                    .get(&(var_name.clone(), "temp"))
                    .cloned()
                    .unwrap_or_else(|| (first_temp.file.clone(), first_temp.line, 1, None, None));
                acc.findings.push(DiagnosticFinding {
                    section: "variables".into(),
                    code: "vars.undefined-read".into(),
                    severity: Severity::Warning,
                    file,
                    line,
                    column: col,
                    end_line,
                    end_column: end_col,
                    message: format!(
                        "임시 변수 '{var_name}'은(는) 읽기만 있고 settempvar 호출이 발견되지 않았습니다."
                    ),
                });
            }
        }
    }

    let error_count = acc
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warning_count = acc
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();

    DiagnosisReport {
        ok: error_count == 0,
        error_count,
        warning_count,
        findings: acc.findings,
        var_references: acc.var_refs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{AssetEntry, LorebookItem, LuaTriggerItem, RegexItem};

    #[test]
    fn reports_missing_assets_across_cbs_macros_and_img_tags_while_ignoring_comments() {
        let mut doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "{{img::hero.v2}} {{bg::missing_bg}} <img src=\"assets/other/hero.v2.png\"> {{// {{img::commented_out}} <img src=\"commented_html.png\"> }} <!-- <img src=\"html_comment.png\"> -->"
                .into(),
            ..Default::default()
        };
        let empty_rep = diagnose_document(&doc);
        let missing_empty: Vec<&DiagnosticFinding> = empty_rep
            .findings
            .iter()
            .filter(|f| f.code == "assets.missing-reference")
            .collect();
        assert_eq!(missing_empty.len(), 3, "findings={:?}", empty_rep.findings);

        doc.assets.push(AssetEntry {
            path: "assets/other/hero.v2.png".into(),
            name: "hero.v2".into(),
            ext: "png".into(),
            aliases: Vec::new(),
            size_bytes: 128,
            is_icon: false,
        });
        let rep = diagnose_document(&doc);
        let missing: Vec<&DiagnosticFinding> = rep
            .findings
            .iter()
            .filter(|f| f.code == "assets.missing-reference")
            .collect();
        assert_eq!(missing.len(), 1);
        assert!(missing[0].message.contains("missing_bg"));
    }

    #[test]
    fn reports_risup_labels_lua_line_regex_flags_and_secondary_lore_regex() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risup,
            description: "{{getvar::undef_chat}} {{settempvar::undef_chat::1}}".into(),
            first_message: "{{gettempvar::undef_temp}}".into(),
            creator_notes: "{{#when::1}}unclosed".into(),
            toggles: "mode=Mode=select=A,B\n".into(),
            lorebook: vec![LorebookItem {
                file_path: "lorebook/r.md".into(),
                keys: "valid".into(),
                secondary_keys: "[unclosed".into(),
                selective: true,
                use_regex: true,
                mode: "normal".into(),
                ..Default::default()
            }],
            lua_triggers: vec![LuaTriggerItem {
                file_path: "scripts/lua/bad.lua".into(),
                content: "local a = 1\nlocal b = 2\nlocal c = (\n".into(),
                ..Default::default()
            }],
            regex_scripts: vec![
                RegexItem {
                    file_path: "scripts/regex/r.yaml".into(),
                    regex_type: "editRequest".into(),
                    flag: "gxz".into(),
                    able_flag: true,
                    in_pattern: "foo".into(),
                    ..Default::default()
                },
                RegexItem {
                    file_path: "scripts/regex/meta.yaml".into(),
                    regex_type: "editdisplay".into(),
                    flag: "gm<order 10><move_top><cbs>".into(),
                    able_flag: true,
                    in_pattern: r"(?<=\s+)foo".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let rep = diagnose_document(&doc);
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "vars.undefined-read" && f.file == "main-prompt.md"));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "vars.undefined-read" && f.file == "jailbreak.md"));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "cbs.unclosed-block" && f.file == "creator-notes.md"));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "lore.invalid-regex" && f.file == "lorebook/r.md"));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "lua.syntax-error" && f.line >= 3));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "regex.invalid-flag" && f.file == "scripts/regex/r.yaml"));
        assert!(!rep
            .findings
            .iter()
            .any(|f| f.file == "scripts/regex/meta.yaml"));
        assert!(!rep.findings.iter().any(|f| f.code == "regex.invalid-type"));
    }

    #[test]
    fn toggle_keys_do_not_mask_undefined_chat_var_reads() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            toggles: "hard_mode=Hard Mode=check\n".into(),
            first_message: "{{getvar::hard_mode}} {{getglobalvar::toggle_hard_mode}}".into(),
            ..Default::default()
        };
        let rep = diagnose_document(&doc);
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "vars.undefined-read" && f.message.contains("hard_mode")));
    }

    #[test]
    fn ignores_markdown_code_examples_regex_backrefs_placeholders_and_dynamic_lua_writes() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            global_note: "- Use `<img src=\"{이름}_{복장}_{감정}\">` or `{{img::TAG}}`.\n```html\n<img src=\"example_only.png\">\n```\n<img src=\"real_missing.png\"> {{getvar::cv_riha_desire}} {{getvar::cv_riha_typo}}".into(),
            lua_triggers: vec![LuaTriggerItem {
                file_path: "scripts/lua/affection.lua".into(),
                content: "print('debug')\nsetChatVar(id, \"cv_\" .. c.key .. \"_desire\", 10)\n".into(),
                ..Default::default()
            }],
            regex_scripts: vec![RegexItem {
                file_path: "scripts/regex/img.yaml".into(),
                regex_type: "editdisplay".into(),
                in_pattern: r"\[IMG:([^\]]+)\]".into(),
                out_pattern: "<img src=\"$1\"> {{img::$1}}".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let rep = diagnose_document(&doc);
        let asset_warnings: Vec<&DiagnosticFinding> = rep
            .findings
            .iter()
            .filter(|f| f.code == "assets.missing-reference")
            .collect();
        assert_eq!(asset_warnings.len(), 1, "findings={:?}", rep.findings);
        assert!(asset_warnings[0].message.contains("real_missing.png"));
        assert_eq!(asset_warnings[0].line, 5);

        let var_warnings: Vec<&DiagnosticFinding> = rep
            .findings
            .iter()
            .filter(|f| f.code == "vars.undefined-read")
            .collect();
        assert_eq!(var_warnings.len(), 1);
        assert!(var_warnings[0].message.contains("cv_riha_typo"));
        assert!(!rep.findings.iter().any(|f| f.section == "lua"));
    }

    #[test]
    fn detects_vanilla_risu_dompurify_hazards_and_bare_else() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "{{#when::1}}A{{else}}B{{/when}}".into(),
            background_html: r#"<button risu-btn="mk:lang:kr">KR</button><input name="title"><input name="form_title"><button risu-btn="set|a|1">OK</button>"#
                .into(),
            ..Default::default()
        };
        let rep = diagnose_document(&doc);
        assert!(rep.ok);
        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "cbs.bare-else-without-colon" && f.severity == Severity::Warning));
        assert_eq!(
            rep.findings
                .iter()
                .filter(|f| f.code == "html.dompurify-uri-scheme")
                .count(),
            1
        );
        assert_eq!(
            rep.findings
                .iter()
                .filter(|f| f.code == "html.dompurify-clobber-attr")
                .count(),
            1
        );
    }

    #[test]
    fn validates_toggles_lore_decorators_and_folder_integrity_without_style_policing() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risum,
            background_html: "<style>@import url('https://fonts.googleapis.com/css2?family=Noto+Sans+KR'); :root { --accent: red; } .card { width: 520px; }</style>".into(),
            toggles: "=Group=group\ndup=One=check\ndup=Two=toggle\n=End=groupEnd\n==caption\n==divider\n"
                .into(),
            variables: "{{setdefaultvar::hp::100}}\nmp=50\n".into(),
            lorebook: vec![
                LorebookItem {
                    id: "f1".into(),
                    mode: "folder".into(),
                    comment: "Folder 1".into(),
                    ..Default::default()
                },
                LorebookItem {
                    file_path: "lorebook/01.md".into(),
                    comment: "Entry 1".into(),
                    folder_id: Some("missing_folder".into()),
                    use_regex: true,
                    keys: "/?(?:시엘|알퀘이드)/u".into(),
                    content: "@@indicator phi\n@@Depth 2\nBody".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let rep = diagnose_document(&doc);
        assert!(!rep.ok);
        assert!(rep.findings.iter().any(|f| f.code == "toggles.duplicate-key"));
        assert!(!rep.findings.iter().any(|f| f.code == "toggles.invalid-syntax"));
        assert!(!rep.findings.iter().any(|f| f.code == "toggles.unclosed-group"));
        assert!(rep.findings.iter().any(|f| f.code == "variables.cbs-syntax"));
        assert!(rep.findings.iter().any(|f| f.code == "lore.folder-order-mismatch"));
        assert!(rep.findings.iter().any(|f| f.code == "lore.unknown-decorator"));
        assert!(!rep.findings.iter().any(|f| f.code == "lore.invalid-regex"));
        assert!(!rep.findings.iter().any(|f| f.section == "ui"));

        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("lorebook")).unwrap();
        fs::write(
            tmp.path().join("uifumi.yaml"),
            "format_version: 2\nkind: charx\nname: tmp\n",
        )
        .unwrap();
        fs::write(
            tmp.path().join("lorebook/_order.yaml"),
            "folders:\n  - id: f1\n    name: Main\norder:\n  - folder:f1\n  - folder:ghost\n",
        )
        .unwrap();
        let ws_rep = diagnose_workspace(tmp.path()).unwrap();
        assert!(ws_rep
            .findings
            .iter()
            .any(|f| f.code == "lore.folder-order-mismatch" && f.file == "lorebook/_order.yaml"));
    }

    #[test]
    fn diagnoses_character_onboarding_html_vars_assets_and_config() {
        use crate::workspace::{CharacterOnboarding, OnboardingOption, OnboardingQuestion};

        // 1. Valid onboarding: question varName + risu-change-var-name prevent undefined-read,
        //    onboarding attributes with clobber-like names or colons do NOT false-positive,
        //    and valid assets across CBS, <img>, and embeded:// are resolved.
        let clean_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "Class={{getvar::hero_class}} / Title={{getvar::title}}".into(),
            assets: vec![
                AssetEntry {
                    aliases: vec![],
                    name: "hero".into(),
                    path: "assets/other/hero.png".into(),
                    ext: "png".into(),
                    size_bytes: 16,
                    is_icon: false,
                },
                AssetEntry {
                    aliases: vec![],
                    name: "banner".into(),
                    path: "assets/other/banner.png".into(),
                    ext: "png".into(),
                    size_bytes: 16,
                    is_icon: false,
                },
                AssetEntry {
                    aliases: vec![],
                    name: "fab_icon".into(),
                    path: "assets/other/fab_icon.webp".into(),
                    ext: "webp".into(),
                    size_bytes: 16,
                    is_icon: false,
                },
            ],
            onboarding: Some(CharacterOnboarding {
                enabled: true,
                mode: "form".into(),
                title: "Start".into(),
                description: "Choose".into(),
                questions: vec![OnboardingQuestion {
                    id: "q1".into(),
                    title: "Class".into(),
                    question_type: "single".into(),
                    var_name: "hero_class".into(),
                    options: vec![OnboardingOption {
                        label: "Knight".into(),
                        value: "knight".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                html: concat!(
                    "<div style=\"background:url(embeded://assets/other/hero.png)\">",
                    "<img src=\"banner.png\">{{img::hero}}",
                    "<button risu-change-var-name=\"title\" risu-change-var-value=\"route:harbor\" ",
                    "risu-change-var-mode=\"set\" risu-onboarding-action=\"done\">Begin</button>",
                    "</div>"
                )
                .into(),
                full_custom_html: false,
                floating_button: true,
                floating_button_html: "<button>{{img::fab_icon}}</button>".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let clean_rep = diagnose_document(&clean_doc);
        assert!(
            clean_rep.findings.is_empty(),
            "expected zero findings on clean onboarding, got: {:?}",
            clean_rep.findings
        );
        assert!(clean_rep.var_references.contains_key("hero_class"));
        assert!(clean_rep.var_references.contains_key("title"));

        // 2. Broken onboarding: catches invalid config, bad onboarding attributes, forbidden tags,
        //    unclosed <style>, CBS errors, and missing assets in html & floatingButtonHTML.
        let broken_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            onboarding: Some(CharacterOnboarding {
                enabled: true,
                mode: "wizard".into(),
                questions: vec![OnboardingQuestion {
                    id: "q_bad".into(),
                    title: "Broken".into(),
                    question_type: "slider".into(),
                    var_name: "".into(),
                    ..Default::default()
                }],
                html: concat!(
                    "<style>.card{color:red}\n",
                    "<script>alert(1)</script>\n",
                    "<button risu-change-var-name=\"\" risu-change-var-mode=\"append\" risu-onboarding-action=\"reset\">X</button>\n",
                    "{{img::ghost}} url(embeded://assets/other/nope.png) {{#when::1}}unclosed"
                )
                .into(),
                floating_button: true,
                floating_button_html: "<img src=\"missing_fab.png\">".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let broken_rep = diagnose_document(&broken_doc);
        assert!(!broken_rep.ok);
        let has = |code: &str, file: &str| {
            broken_rep
                .findings
                .iter()
                .any(|f| f.code == code && f.file == file)
        };
        assert!(has("onboarding.invalid-mode", "onboarding/config.yaml"));
        assert!(has("onboarding.invalid-question-type", "onboarding/config.yaml"));
        assert!(has("html.onboarding-empty-var-name", "onboarding/index.html"));
        assert_eq!(
            broken_rep
                .findings
                .iter()
                .filter(|f| f.code == "html.onboarding-invalid-attr"
                    && f.file == "onboarding/index.html")
                .count(),
            2,
            "findings={:?}",
            broken_rep.findings
        );
        assert!(has("html.onboarding-forbidden-tag", "onboarding/index.html"));
        assert!(has("html.unclosed-style", "onboarding/index.html"));
        assert!(has("assets.missing-reference", "onboarding/index.html"));
        assert!(has("assets.missing-reference", "onboarding/floating-button.html"));
        assert!(broken_rep
            .findings
            .iter()
            .any(|f| f.section == "cbs" && f.file == "onboarding/index.html"));

        // 3. Active form mode with empty question var_name emits onboarding.empty-var-name.
        let empty_var_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            onboarding: Some(CharacterOnboarding {
                enabled: true,
                mode: "form".into(),
                questions: vec![OnboardingQuestion {
                    id: "q_empty".into(),
                    title: "MissingVar".into(),
                    question_type: "text".into(),
                    var_name: " ".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let empty_var_rep = diagnose_document(&empty_var_doc);
        assert!(empty_var_rep.findings.iter().any(|f| {
            f.code == "onboarding.empty-var-name" && f.file == "onboarding/config.yaml"
        }));

        // 4. Uimori #659 / DOMPurify onboarding hardening: catches forbidden attrs (onclick,
        //    autofocus, action) without false-flagging class="btn action" or risu-onboarding-action,
        //    warns on full_custom_html without risu-onboarding-action, and warns on empty active content.
        let hardened_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            onboarding: Some(CharacterOnboarding {
                enabled: true,
                mode: "html".into(),
                full_custom_html: true,
                html: concat!(
                    "<div class=\"btn action\">",
                    "<button onclick=\"alert(1)\" autofocus>Go</button>",
                    "<form action=\"/evil\"><input risu-change-var-name=\"hero\"></form>",
                    "</div>"
                )
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let hardened_rep = diagnose_document(&hardened_doc);
        assert!(hardened_rep.ok, "warnings should not flip ok: {:?}", hardened_rep.findings);
        let forbidden_attrs: Vec<&DiagnosticFinding> = hardened_rep
            .findings
            .iter()
            .filter(|f| f.code == "html.onboarding-forbidden-attr")
            .collect();
        assert_eq!(forbidden_attrs.len(), 3, "findings={:?}", hardened_rep.findings);
        assert!(hardened_rep.findings.iter().any(|f| {
            f.code == "onboarding.full-custom-missing-action" && f.file == "onboarding/index.html"
        }));

        let empty_html_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            onboarding: Some(CharacterOnboarding {
                enabled: true,
                mode: "html".into(),
                html: "   ".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let empty_html_rep = diagnose_document(&empty_html_doc);
        assert!(empty_html_rep.findings.iter().any(|f| {
            f.code == "onboarding.empty-content" && f.file == "onboarding/config.yaml"
        }));
    }
}
