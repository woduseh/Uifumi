use crate::{
    cbs::{LineIndex, Severity},
    diagnose::DiagnosticFinding,
    workspace::{CharacterOnboarding, WorkspaceDocument},
};
use regex::Regex;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
    sync::OnceLock,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RisuToggleControlKind {
    Switch,
    Text,
    Textarea,
    Select(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RisuToggleControl {
    pub key: String,
    pub label: String,
    pub kind: RisuToggleControlKind,
    pub line: usize,
}

impl RisuToggleControl {
    pub fn default_value(&self) -> &'static str {
        match self.kind {
            RisuToggleControlKind::Text | RisuToggleControlKind::Textarea => "",
            RisuToggleControlKind::Switch | RisuToggleControlKind::Select(_) => "0",
        }
    }
}

pub fn parse_risu_variables(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                // RisuAI (`parseKeyValue` + `.find`) and Uimori (#626) keep the first declaration.
                map.entry(key.to_string())
                    .or_insert_with(|| v.trim().to_string());
            }
        }
    }
    map
}

pub fn parse_risu_toggles_detailed(
    raw: &str,
    mut findings: Option<&mut Vec<DiagnosticFinding>>,
) -> Vec<RisuToggleControl> {
    let mut controls = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut open_group: Option<(usize, String)> = None;

    for (idx, raw_line) in raw.replace("\r\n", "\n").lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_no = idx + 1;
        let parts: Vec<&str> = line.split('=').collect();
        let ctrl_type = parts.get(2).map(|s| s.trim()).unwrap_or("");

        if matches!(ctrl_type, "group" | "groupEnd" | "caption" | "divider") {
            if ctrl_type == "group" {
                if let Some((prev_line, prev_raw)) = open_group.replace((line_no, line.to_string()))
                {
                    if let Some(ref mut out) = findings {
                        out.push(DiagnosticFinding {
                            section: "toggles".into(),
                            code: "toggles.unclosed-group".into(),
                            severity: Severity::Warning,
                            file: "toggles.txt".into(),
                            line: prev_line,
                            column: 1,
                            end_line: None,
                            end_column: None,
                            message: format!(
                                "toggles.txt의 그룹 '{prev_raw}'이(가) 다음 그룹 전에 '==groupEnd'로 닫히지 않았습니다."
                            ),
                        });
                    }
                }
            } else if ctrl_type == "groupEnd" {
                open_group = None;
            }
            continue;
        }

        if parts.len() < 2 || parts[0].trim().is_empty() {
            if let Some(ref mut out) = findings {
                out.push(DiagnosticFinding {
                    section: "toggles".into(),
                    code: "toggles.invalid-syntax".into(),
                    severity: Severity::Error,
                    file: "toggles.txt".into(),
                    line: line_no,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: format!("잘못된 toggles.txt 구문입니다: '{line}'"),
                });
            }
            continue;
        }

        let key = parts[0].trim();
        let label = parts[1].trim().to_string();
        if !seen_keys.insert(key.to_string()) {
            if let Some(ref mut out) = findings {
                out.push(DiagnosticFinding {
                    section: "toggles".into(),
                    code: "toggles.duplicate-key".into(),
                    severity: Severity::Error,
                    file: "toggles.txt".into(),
                    line: line_no,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: format!("toggles.txt에 중복된 토글 키 '{key}'가 있습니다."),
                });
            }
        }

        let kind = match ctrl_type {
            "" | "check" | "toggle" => RisuToggleControlKind::Switch,
            "text" => RisuToggleControlKind::Text,
            "textarea" => RisuToggleControlKind::Textarea,
            "select" => {
                let opts_joined = parts.get(3..).map(|s| s.join("=")).unwrap_or_default();
                let opts: Vec<String> = if opts_joined.is_empty() {
                    Vec::new()
                } else {
                    opts_joined.split(',').map(|s| s.trim().to_string()).collect()
                };
                RisuToggleControlKind::Select(opts)
            }
            other => {
                if let Some(ref mut out) = findings {
                    out.push(DiagnosticFinding {
                        section: "toggles".into(),
                        code: "toggles.unknown-type".into(),
                        severity: Severity::Warning,
                        file: "toggles.txt".into(),
                        line: line_no,
                        column: 1,
                        end_line: None,
                        end_column: None,
                        message: format!(
                            "알 수 없는 토글 컨트롤 타입 '{other}'입니다(RisuAI에서는 기본 스위치로 폴백됩니다)."
                        ),
                    });
                }
                RisuToggleControlKind::Switch
            }
        };

        controls.push(RisuToggleControl {
            key: key.to_string(),
            label,
            kind,
            line: line_no,
        });
    }

    if let Some((open_line, open_raw)) = open_group {
        if let Some(ref mut out) = findings {
            out.push(DiagnosticFinding {
                section: "toggles".into(),
                code: "toggles.unclosed-group".into(),
                severity: Severity::Warning,
                file: "toggles.txt".into(),
                line: open_line,
                column: 1,
                end_line: None,
                end_column: None,
                message: format!(
                    "toggles.txt의 그룹 '{open_raw}'이(가) '==groupEnd'로 닫히지 않았습니다."
                ),
            });
        }
    }

    controls
}

pub fn parse_risu_default_toggles(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for ctrl in parse_risu_toggles_detailed(raw, None) {
        map.insert(ctrl.key.clone(), ctrl.default_value().to_string());
    }
    map
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParsedRisuRegexFlag {
    pub js_flags: String,
    pub order: i64,
    pub move_top: bool,
    pub move_bottom: bool,
    pub no_end_nl: bool,
    pub cbs: bool,
    pub invalid_error: Option<String>,
}

pub(crate) fn parse_risu_regex_flag(raw_flag: &str, able_flag: bool) -> ParsedRisuRegexFlag {
    let effective = if able_flag { raw_flag } else { "g" };

    let mut parsed = ParsedRisuRegexFlag::default();
    let mut stripped = String::with_capacity(effective.len());
    let mut rest = effective;
    while let Some(open_idx) = rest.find('<') {
        stripped.push_str(&rest[..open_idx]);
        if let Some(close_rel) = rest[open_idx + 1..].find('>') {
            let metas = &rest[open_idx + 1..open_idx + 1 + close_rel];
            for meta in metas.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(num_str) = meta.strip_prefix("order ") {
                    parsed.order = num_str.trim().parse::<i64>().unwrap_or(0);
                } else {
                    match meta {
                        "move_top" => parsed.move_top = true,
                        "move_bottom" => parsed.move_bottom = true,
                        "no_end_nl" => parsed.no_end_nl = true,
                        "cbs" => parsed.cbs = true,
                        _ => {}
                    }
                }
            }
            rest = &rest[open_idx + 1 + close_rel + 1..];
        } else {
            stripped.push_str(&rest[open_idx..]);
            rest = "";
            break;
        }
    }
    stripped.push_str(rest);

    let mut seen = HashSet::new();
    for ch in stripped.chars() {
        if !matches!(ch, 'g' | 'i' | 'm' | 's' | 'u' | 'v' | 'y' | 'd') {
            if parsed.invalid_error.is_none() {
                parsed.invalid_error = Some(format!("지원하지 않는 정규식 플래그 문자입니다: '{ch}'"));
            }
            continue;
        }
        if seen.insert(ch) {
            parsed.js_flags.push(ch);
        } else if parsed.invalid_error.is_none() {
            parsed.invalid_error = Some(format!("중복된 정규식 플래그 문자입니다: '{ch}'"));
        }
    }

    parsed
}

fn vars_cbs_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\{\{\s*setdefaultvar::").unwrap())
}

pub(crate) fn check_toggles_and_variables(
    toggles: &str,
    variables: &str,
    findings: &mut Vec<DiagnosticFinding>,
) {
    let _ = parse_risu_toggles_detailed(toggles, Some(findings));

    for (idx, raw) in variables.replace("\r\n", "\n").lines().enumerate() {
        let line = raw.trim();
        if !line.is_empty() && vars_cbs_re().is_match(line) {
            findings.push(DiagnosticFinding {
                section: "variables".into(),
                code: "variables.cbs-syntax".into(),
                severity: Severity::Warning,
                file: "variables.txt".into(),
                line: idx + 1,
                column: 1,
                end_line: None,
                end_column: None,
                message: "variables.txt에서는 {{setdefaultvar::...}} 대신 'key=value' 형식을 사용하세요."
                    .into(),
            });
        }
    }
}

pub(crate) fn check_lore_folder_integrity(
    doc: &WorkspaceDocument,
    findings: &mut Vec<DiagnosticFinding>,
) {
    let mut declared_folders: HashSet<&str> = HashSet::new();
    for item in &doc.lorebook {
        if item.mode == "folder" {
            if !item.keys.is_empty() {
                declared_folders.insert(item.keys.as_str());
            }
            if !item.id.is_empty() {
                declared_folders.insert(item.id.as_str());
            }
        }
    }
    if declared_folders.is_empty() {
        return;
    }

    for lore in &doc.lorebook {
        if lore.mode == "folder" {
            continue;
        }
        if let Some(ref fid) = lore.folder_id {
            let fid_trim = fid.trim();
            if !fid_trim.is_empty() && !declared_folders.contains(fid_trim) {
                let file = if lore.file_path.is_empty() {
                    format!("lorebook/{}", lore.comment)
                } else {
                    lore.file_path.clone()
                };
                findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.folder-order-mismatch".into(),
                    severity: Severity::Warning,
                    file,
                    line: 1,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: format!(
                        "항목의 folder_id '{fid_trim}'가 lorebook/_order.yaml에 선언된 폴더 ID와 일치하지 않습니다."
                    ),
                });
            }
        }
    }
}

#[derive(Deserialize, Default)]
struct LoreOrderFolderId {
    #[serde(default)]
    id: String,
    #[serde(default)]
    entry_id: String,
}

#[derive(Deserialize, Default)]
struct LoreOrderRefCheck {
    #[serde(default)]
    folders: Vec<LoreOrderFolderId>,
    #[serde(default)]
    order: Vec<String>,
}

pub(crate) fn check_lore_order_dangling_folders(
    workspace_dir: &Path,
    findings: &mut Vec<DiagnosticFinding>,
) {
    let order_path = workspace_dir.join("lorebook").join("_order.yaml");
    let Ok(raw) = fs::read_to_string(&order_path) else {
        return;
    };
    let Ok(parsed) = crate::frontmatter::deserialize_yaml_safe::<LoreOrderRefCheck>(&raw) else {
        return;
    };
    if parsed.folders.is_empty() {
        return;
    }
    let mut declared: HashSet<&str> = HashSet::new();
    for f in &parsed.folders {
        if !f.id.trim().is_empty() {
            declared.insert(f.id.trim());
        }
        if !f.entry_id.trim().is_empty() {
            declared.insert(f.entry_id.trim());
        }
    }
    for token in &parsed.order {
        if let Some(fid) = token.trim().strip_prefix("folder:") {
            let fid = fid.trim();
            if !fid.is_empty() && !declared.contains(fid) {
                findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.folder-order-mismatch".into(),
                    severity: Severity::Warning,
                    file: "lorebook/_order.yaml".into(),
                    line: 1,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: format!(
                        "order의 'folder:{fid}'가 lorebook/_order.yaml의 folders: 목록에 선언되지 않았습니다."
                    ),
                });
            }
        }
    }
}

fn risu_uri_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:^|[\s/])(risu-(?:btn|trigger|form))\s*=\s*["']\s*([A-Za-z][A-Za-z0-9+.-]*:[^"']*)["']"#,
        )
        .unwrap()
    })
}

fn form_control_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<(?:input|textarea|select|button)\b[^>]*>").unwrap())
}

fn name_or_id_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[\s/])(name|id)\s*=\s*(?:"([^"<>]+)"|'([^'<>]+)')"#).unwrap()
    })
}

fn onboarding_binding_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:^|[\s/])(risu-change-var-name|risu-change-var-value|risu-change-var-mode|risu-onboarding-action)\s*=\s*(?:"([^"<>]*)"|'([^'<>]*)')"#,
        )
        .unwrap()
    })
}

fn onboarding_forbidden_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)<\s*(script|iframe|frame|object|embed|base|meta|link)\b").unwrap()
    })
}

fn html_open_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[A-Za-z][A-Za-z0-9-]*\b[^>]*>").unwrap())
}

fn scan_open_tag_attr_names(tag_slice: &str) -> Vec<(&str, usize, usize)> {
    let bytes = tag_slice.as_bytes();
    let len = bytes.len();
    let mut i = 1usize; // skip '<'
    // Skip tag name
    while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' && bytes[i] != b'>' {
        i += 1;
    }
    let mut out = Vec::new();
    while i < len {
        while i < len && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= len || bytes[i] == b'>' {
            break;
        }
        let name_start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name_end = i;
        if name_end > name_start {
            out.push((&tag_slice[name_start..name_end], name_start, name_end));
        }
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
            } else {
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
            }
        }
    }
    out
}

fn is_onboarding_forbidden_attr(attr_lower: &str) -> bool {
    matches!(
        attr_lower,
        "srcdoc" | "formaction" | "action" | "autofocus" | "nonce"
    ) || (attr_lower.starts_with("on")
        && attr_lower.len() >= 4
        && attr_lower[2..].bytes().all(|b| b.is_ascii_lowercase()))
}

fn style_open_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<style\b[^>]*>").unwrap())
}

fn style_close_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)</style\s*>").unwrap())
}

fn is_risu_dom_clobber_name(val: &str) -> bool {
    let low = val.to_ascii_lowercase();
    if low.starts_with("on") && low.len() > 2 && low[2..].bytes().all(|b| b.is_ascii_lowercase()) {
        return true;
    }
    matches!(
        low.as_str(),
        "action"
            | "attributes"
            | "body"
            | "children"
            | "classlist"
            | "classname"
            | "click"
            | "close"
            | "contains"
            | "cookie"
            | "dataset"
            | "dir"
            | "domain"
            | "elements"
            | "encoding"
            | "enctype"
            | "focus"
            | "forms"
            | "head"
            | "hidden"
            | "id"
            | "images"
            | "innerhtml"
            | "innertext"
            | "lang"
            | "length"
            | "links"
            | "location"
            | "method"
            | "name"
            | "nodevalue"
            | "open"
            | "outerhtml"
            | "parentelement"
            | "parentnode"
            | "prefix"
            | "rel"
            | "remove"
            | "reset"
            | "role"
            | "scripts"
            | "scroll"
            | "slot"
            | "style"
            | "submit"
            | "tabindex"
            | "target"
            | "textcontent"
            | "title"
            | "translate"
    )
}

#[derive(Debug, Clone)]
pub(crate) struct DomPurifyHazard {
    pub code: &'static str,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub message: String,
}

pub(crate) fn scan_risu_dompurify_hazards(
    raw_text: &str,
    masked_text: &str,
    line_index: &LineIndex,
) -> Vec<DomPurifyHazard> {
    let mut out = Vec::new();
    if !masked_text.contains("risu-") && !masked_text.contains('<') {
        return out;
    }

    for cap in risu_uri_attr_re().captures_iter(masked_text) {
        let Some(full) = cap.get(0) else {
            continue;
        };
        let Some(attr_m) = cap.get(1) else {
            continue;
        };
        let attr = attr_m.as_str().trim();
        let val = cap[2].trim();
        if val.contains("..") || val.contains("{{") {
            continue;
        }
        let (line, column) = line_index.line_col(raw_text, attr_m.start());
        let (end_line, end_column) = line_index.line_col(raw_text, full.end());
        out.push(DomPurifyHazard {
            code: "html.dompurify-uri-scheme",
            line,
            column,
            end_line,
            end_column,
            message: format!(
                "{attr}=\"{val}\" 값은 RFC 3986 URI 스킴 형태로 인식되어 바닐라 RisuAI DOMPurify가 속성을 삭제합니다. 첫 콜론 앞에 밑줄을 넣거나 구분자를 바꾸세요(예: ns_action:arg, ns|arg)."
            ),
        });
    }

    for tag_m in form_control_tag_re().find_iter(masked_text) {
        let tag_slice = tag_m.as_str();
        for cap in name_or_id_attr_re().captures_iter(tag_slice) {
            let Some(full_m) = cap.get(0) else {
                continue;
            };
            let Some(key_m) = cap.get(1) else {
                continue;
            };
            let attr_key = key_m.as_str();
            let val = cap
                .get(2)
                .or_else(|| cap.get(3))
                .map(|m| m.as_str().trim())
                .unwrap_or("");
            if val.is_empty() || val.contains("..") || val.contains('{') {
                continue;
            }
            if is_risu_dom_clobber_name(val) {
                let abs_start = tag_m.start() + key_m.start();
                let abs_end = tag_m.start() + full_m.end();
                let (line, column) = line_index.line_col(raw_text, abs_start);
                let (end_line, end_column) = line_index.line_col(raw_text, abs_end);
                out.push(DomPurifyHazard {
                    code: "html.dompurify-clobber-attr",
                    line,
                    column,
                    end_line,
                    end_column,
                    message: format!(
                        "바닐라 RisuAI DOMPurify(SANITIZE_DOM)가 DOM clobbering 방지를 위해 {attr_key}=\"{val}\" 속성을 삭제합니다. 접두사가 붙은 필드 이름을 사용하세요(예: form_{val})."
                    ),
                });
            }
        }
    }

    out
}

#[derive(Debug, Clone)]
pub(crate) struct OnboardingVarWrite {
    pub name: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

pub(crate) fn scan_onboarding_html(
    raw_text: &str,
    masked_text: &str,
    line_index: &LineIndex,
) -> (Vec<OnboardingVarWrite>, Vec<DomPurifyHazard>) {
    let mut writes = Vec::new();
    let mut hazards = Vec::new();

    if masked_text.contains("risu-") {
        for cap in onboarding_binding_attr_re().captures_iter(masked_text) {
            let Some(full_m) = cap.get(0) else {
                continue;
            };
            let Some(key_m) = cap.get(1) else {
                continue;
            };
            let attr_lower = key_m.as_str().to_ascii_lowercase();
            let val_m = cap.get(2).or_else(|| cap.get(3));
            let val = val_m.map(|m| m.as_str().trim()).unwrap_or("");

            match attr_lower.as_str() {
                "risu-change-var-name" => {
                    if val.is_empty() {
                        let (line, column) = line_index.line_col(raw_text, key_m.start());
                        let (end_line, end_column) = line_index.line_col(raw_text, full_m.end());
                        hazards.push(DomPurifyHazard {
                            code: "html.onboarding-empty-var-name",
                            line,
                            column,
                            end_line,
                            end_column,
                            message: "`risu-change-var-name` 속성의 대상 변수 이름이 비어 있습니다."
                                .into(),
                        });
                    } else if !val.contains("{{") {
                        let span_start = val_m.map(|m| m.start()).unwrap_or(key_m.start());
                        let span_end = val_m.map(|m| m.end()).unwrap_or(full_m.end());
                        let (line, column) = line_index.line_col(raw_text, span_start);
                        let (end_line, end_column) = line_index.line_col(raw_text, span_end);
                        writes.push(OnboardingVarWrite {
                            name: val.to_string(),
                            line,
                            column,
                            end_line,
                            end_column,
                        });
                    }
                }
                "risu-change-var-mode"
                    if !val.is_empty()
                        && !val.contains("{{")
                        && !matches!(val.to_ascii_lowercase().as_str(), "set" | "toggle") =>
                {
                    let (line, column) = line_index.line_col(raw_text, key_m.start());
                    let (end_line, end_column) = line_index.line_col(raw_text, full_m.end());
                    hazards.push(DomPurifyHazard {
                        code: "html.onboarding-invalid-attr",
                        line,
                        column,
                        end_line,
                        end_column,
                        message: format!(
                            "`risu-change-var-mode` 값은 'set' 또는 'toggle'이어야 합니다(현재: '{val}')."
                        ),
                    });
                }
                "risu-onboarding-action"
                    if !val.is_empty()
                        && !val.contains("{{")
                        && !matches!(val.to_ascii_lowercase().as_str(), "done" | "skip" | "close") =>
                {
                    let (line, column) = line_index.line_col(raw_text, key_m.start());
                    let (end_line, end_column) = line_index.line_col(raw_text, full_m.end());
                    hazards.push(DomPurifyHazard {
                        code: "html.onboarding-invalid-attr",
                        line,
                        column,
                        end_line,
                        end_column,
                        message: format!(
                            "`risu-onboarding-action` 값은 'done', 'skip', 'close' 중 하나여야 합니다(현재: '{val}')."
                        ),
                    });
                }
                _ => {}
            }
        }
    }

    if masked_text.contains('<') {
        for cap in onboarding_forbidden_tag_re().captures_iter(masked_text) {
            let Some(full_m) = cap.get(0) else {
                continue;
            };
            let tag = cap[1].to_ascii_lowercase();
            let (line, column) = line_index.line_col(raw_text, full_m.start());
            let (end_line, end_column) = line_index.line_col(raw_text, full_m.end());
            hazards.push(DomPurifyHazard {
                code: "html.onboarding-forbidden-tag",
                line,
                column,
                end_line,
                end_column,
                message: format!(
                    "온보딩 HTML의 <{tag}> 태그는 보안 정책(DOMPurify)에 의해 제거됩니다."
                ),
            });
        }

        for tag_m in html_open_tag_re().find_iter(masked_text) {
            let tag_slice = tag_m.as_str();
            for (attr_raw, rel_start, rel_end) in scan_open_tag_attr_names(tag_slice) {
                let attr = attr_raw.to_ascii_lowercase();
                if !is_onboarding_forbidden_attr(&attr) {
                    continue;
                }
                let abs_start = tag_m.start() + rel_start;
                let abs_end = tag_m.start() + rel_end;
                let (line, column) = line_index.line_col(raw_text, abs_start);
                let (end_line, end_column) = line_index.line_col(raw_text, abs_end);
                let message = if attr.starts_with("on") {
                    format!(
                        "온보딩 HTML의 인라인 이벤트 속성 '{attr}'은(는) DOMPurify에 의해 제거됩니다. 대신 `risu-change-var-*` 또는 `risu-onboarding-action` 속성을 사용하세요."
                    )
                } else {
                    format!(
                        "온보딩 HTML의 '{attr}' 속성은 보안 정책(DOMPurify)에 의해 제거됩니다."
                    )
                };
                hazards.push(DomPurifyHazard {
                    code: "html.onboarding-forbidden-attr",
                    line,
                    column,
                    end_line,
                    end_column,
                    message,
                });
            }
        }

        let open_count = style_open_tag_re().find_iter(masked_text).count();
        let close_count = style_close_tag_re().find_iter(masked_text).count();
        if open_count > close_count {
            if let Some(m) = style_open_tag_re().find_iter(masked_text).last() {
                let (line, column) = line_index.line_col(raw_text, m.start());
                let (end_line, end_column) = line_index.line_col(raw_text, m.end());
                hazards.push(DomPurifyHazard {
                    code: "html.unclosed-style",
                    line,
                    column,
                    end_line,
                    end_column,
                    message: "닫히지 않은 <style> 태그가 있습니다(</style> 필요).".into(),
                });
            }
        }
    }

    (writes, hazards)
}

pub(crate) fn check_onboarding_config(
    ob: &CharacterOnboarding,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if !matches!(ob.mode.as_str(), "form" | "html") {
        findings.push(DiagnosticFinding {
            section: "onboarding".into(),
            code: "onboarding.invalid-mode".into(),
            severity: Severity::Warning,
            file: "onboarding/config.yaml".into(),
            line: 1,
            column: 1,
            end_line: None,
            end_column: None,
            message: format!(
                "알 수 없는 온보딩 모드 '{}'입니다('form' 또는 'html'만 지원).",
                ob.mode
            ),
        });
    }
    if ob.enabled {
        if ob.mode == "html" {
            if ob.html.trim().is_empty() {
                findings.push(DiagnosticFinding {
                    section: "onboarding".into(),
                    code: "onboarding.empty-content".into(),
                    severity: Severity::Warning,
                    file: "onboarding/config.yaml".into(),
                    line: 1,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: "온보딩이 HTML 모드로 활성화되어 있으나 onboarding/index.html이 비어 있어 RisuAI·Uimori 런타임에서 표시되지 않습니다.".into(),
                });
            } else if ob.full_custom_html
                && !ob
                    .html
                    .to_ascii_lowercase()
                    .contains("risu-onboarding-action")
            {
                findings.push(DiagnosticFinding {
                    section: "onboarding".into(),
                    code: "onboarding.full-custom-missing-action".into(),
                    severity: Severity::Warning,
                    file: "onboarding/index.html".into(),
                    line: 1,
                    column: 1,
                    end_line: None,
                    end_column: None,
                    message: "full_custom_html 모드에서는 기본 헤더·완료 버튼이 숨겨집니다. RisuAI에서 닫기·완료가 가능하도록 risu-onboarding-action=\"done|skip|close\" 요소를 포함하세요(Uimori에서는 폴백 액션 바가 표시됩니다).".into(),
                });
            }
        } else if ob.mode == "form" && ob.questions.is_empty() {
            findings.push(DiagnosticFinding {
                section: "onboarding".into(),
                code: "onboarding.empty-content".into(),
                severity: Severity::Warning,
                file: "onboarding/config.yaml".into(),
                line: 1,
                column: 1,
                end_line: None,
                end_column: None,
                message: "온보딩이 Form 모드로 활성화되어 있으나 질문(questions)이 없어 RisuAI·Uimori 런타임에서 표시되지 않습니다.".into(),
            });
        }
    }
    for (idx, q) in ob.questions.iter().enumerate() {
        if !matches!(q.question_type.as_str(), "single" | "multiple" | "text") {
            findings.push(DiagnosticFinding {
                section: "onboarding".into(),
                code: "onboarding.invalid-question-type".into(),
                severity: Severity::Warning,
                file: "onboarding/config.yaml".into(),
                line: 1,
                column: 1,
                end_line: None,
                end_column: None,
                message: format!(
                    "온보딩 질문 #{}의 타입 '{}'이(가) 유효하지 않습니다('single', 'multiple', 'text'만 지원).",
                    idx + 1,
                    q.question_type
                ),
            });
        }
        if ob.enabled && ob.mode == "form" && q.var_name.trim().is_empty() {
            findings.push(DiagnosticFinding {
                section: "onboarding".into(),
                code: "onboarding.empty-var-name".into(),
                severity: Severity::Warning,
                file: "onboarding/config.yaml".into(),
                line: 1,
                column: 1,
                end_line: None,
                end_column: None,
                message: format!(
                    "온보딩 질문 #{}('{}')에 var_name이 비어 있어 런타임에서 무시됩니다.",
                    idx + 1,
                    if q.title.is_empty() { &q.id } else { &q.title }
                ),
            });
        }
    }
}
