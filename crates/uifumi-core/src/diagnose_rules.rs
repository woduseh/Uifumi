use crate::{
    cbs::Severity,
    diagnose::DiagnosticFinding,
    workspace::{ArtifactKind, RawSidecar, WorkspaceDocument},
};
use regex::Regex;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::OnceLock,
};

fn forbidden_ui_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)<script\b|<iframe\b|<link\b[^>]*stylesheet|@import\b|url\(\s*['"]?https?://"#)
            .unwrap()
    })
}

fn html_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[a-zA-Z][^>]*>").unwrap())
}

fn inline_style_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<style\b").unwrap())
}

fn editprocess_cache_bust_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\{\{\s*(?:chat_?index|lastmessageid)\s*\}\}").unwrap())
}

fn root_selector_part_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^:root(?:$|[^A-Za-z0-9_-])").unwrap())
}

fn style_block_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<style\b[^>]*>([\s\S]*?)</style>").unwrap())
}

fn fixed_width_px_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(?:^|[;\s])width\s*:\s*(\d+)px\b").unwrap())
}

fn max_width_pct_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)max-width\s*:\s*100%").unwrap())
}

fn first_class_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\.([A-Za-z0-9_-]+)(?:[\s:>+~.#\[]|$)").unwrap())
}

fn generic_lore_comment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(?:Entry\s*\d+|New Lore|Unnamed|로어\s*\d+)$").unwrap())
}

fn toggle_structural_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^=[^=]+=(?:group|divider|caption)$").unwrap())
}

fn vars_cbs_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\{\{\s*setdefaultvar::").unwrap())
}

const GENERIC_MODULE_CLASSES: &[&str] = &[
    "card",
    "bar",
    "box",
    "btn",
    "button",
    "container",
    "header",
    "footer",
    "badge",
    "modal",
    "panel",
    "wrapper",
    "title",
    "row",
    "col",
];

fn line_at_byte(text: &str, byte_idx: usize) -> usize {
    let clamped = byte_idx.min(text.len());
    text.as_bytes()[..clamped]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

fn strip_css_comments_preserving_lines(css: &str) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0usize;
    let n = bytes.len();
    while i < n {
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            out.push(' ');
            out.push(' ');
            i += 2;
            while i < n {
                if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    out.push(' ');
                    out.push(' ');
                    i += 2;
                    break;
                }
                let ch = css[i..].chars().next().unwrap();
                if ch == '\n' {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
                i += ch.len_utf8();
            }
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

const MAX_CSS_RULE_DEPTH: usize = 64;

fn walk_css_rules<'a>(
    clean: &'a str,
    base_line: usize,
    depth_level: usize,
    out: &mut Vec<(&'a str, &'a str, usize)>,
) {
    if depth_level >= MAX_CSS_RULE_DEPTH {
        return;
    }
    let bytes = clean.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        while i < n && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b';' | b'}') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let header_start = i;
        let mut in_quote: Option<u8> = None;
        while i < n {
            let b = bytes[i];
            if let Some(q) = in_quote {
                if b == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if b == q {
                    in_quote = None;
                }
                i += 1;
                continue;
            }
            if b == b'"' || b == b'\'' {
                in_quote = Some(b);
                i += 1;
                continue;
            }
            if b == b'{' || b == b';' {
                break;
            }
            i += 1;
        }
        if i >= n || bytes[i] == b';' {
            i += 1;
            continue;
        }
        let selector = clean[header_start..i].trim();
        let block_start = i + 1;
        let mut depth = 1usize;
        i += 1;
        in_quote = None;
        while i < n && depth > 0 {
            let b = bytes[i];
            if let Some(q) = in_quote {
                if b == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if b == q {
                    in_quote = None;
                }
                i += 1;
                continue;
            }
            if b == b'"' || b == b'\'' {
                in_quote = Some(b);
                i += 1;
                continue;
            }
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
            }
            i += 1;
        }
        let body_end = if depth == 0 {
            i.saturating_sub(1)
        } else {
            i
        };
        let body = &clean[block_start..body_end.max(block_start)];
        let header_line = base_line + line_at_byte(clean, header_start) - 1;
        let sel_low = selector.to_ascii_lowercase();
        let is_nested_at = sel_low.starts_with("@media")
            || sel_low.starts_with("@supports")
            || sel_low.starts_with("@layer")
            || sel_low.starts_with("@container")
            || sel_low.starts_with("@document")
            || sel_low.starts_with("@scope");
        if is_nested_at {
            let body_base_line = base_line + line_at_byte(clean, block_start) - 1;
            walk_css_rules(body, body_base_line, depth_level + 1, out);
        } else if !selector.starts_with('@') {
            out.push((selector, body, header_line));
        }
    }
}

pub(crate) fn check_regex_runtime_rules(
    file: &str,
    norm_type: &str,
    out_pattern: &str,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if norm_type == "disabled" {
        return;
    }
    if norm_type == "editdisplay" {
        if html_tag_re().is_match(out_pattern) && out_pattern.contains('\n') {
            findings.push(DiagnosticFinding {
                section: "regex".into(),
                code: "regex.editdisplay-multiline-html".into(),
                severity: Severity::Warning,
                file: file.into(),
                line: 1,
                column: 1,
                message: "editdisplay HTML 치환문에 개행이 포함되어 Shadow DOM 마크다운 <p> 분절을 유발할 수 있습니다. 단일 연속 줄로 압축하세요.".into(),
            });
        }
        if inline_style_tag_re().is_match(out_pattern) {
            findings.push(DiagnosticFinding {
                section: "regex".into(),
                code: "regex.editdisplay-inline-style".into(),
                severity: Severity::Warning,
                file: file.into(),
                line: 1,
                column: 1,
                message: "영속 <style> 블록은 editdisplay 정규식 출력 대신 styles/background.html에 배치하세요.".into(),
            });
        }
    }

    if norm_type == "editprocess" && editprocess_cache_bust_re().is_match(out_pattern) {
        findings.push(DiagnosticFinding {
            section: "regex".into(),
            code: "regex.editprocess-cache-bust".into(),
            severity: Severity::Warning,
            file: file.into(),
            line: 1,
            column: 1,
            message: "editprocess 정규식이 chatindex/lastmessageid에 의존해 과거 턴을 매 요청마다 변이시키면 KV 프롬프트 캐시가 무효화됩니다.".into(),
        });
    }

    let trimmed = out_pattern.trim_start();
    if trimmed.starts_with("@@") {
        let directive = trimmed.split_whitespace().next().unwrap_or("");
        if !matches!(directive, "@@move_top" | "@@move_bottom") {
            findings.push(DiagnosticFinding {
                section: "regex".into(),
                code: "regex.unsupported-at-directive".into(),
                severity: Severity::Warning,
                file: file.into(),
                line: 1,
                column: 1,
                message: format!(
                    "Uimori는 @@move_top·@@move_bottom만 실행하며 '{directive}' 지시는 건너뜁니다."
                ),
            });
        }
    }

    if let Some(m) = forbidden_ui_re().find(out_pattern) {
        findings.push(DiagnosticFinding {
            section: "ui".into(),
            code: "ui.forbidden-element".into(),
            severity: Severity::Error,
            file: file.into(),
            line: line_at_byte(out_pattern, m.start()),
            column: 1,
            message: format!(
                "Uimori Shadow DOM에서는 <script>·<iframe>·외부 CSS·@import·외부 URL('{}')이 차단됩니다.",
                m.as_str()
            ),
        });
    }
}

pub(crate) fn check_background_html_rules(
    kind: ArtifactKind,
    background_html: &str,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if background_html.trim().is_empty() {
        return;
    }
    let rel = "styles/background.html";
    let norm = background_html.replace("\r\n", "\n");
    for (idx, line) in norm.lines().enumerate() {
        let line_no = idx + 1;
        if let Some(m) = forbidden_ui_re().find(line) {
            findings.push(DiagnosticFinding {
                section: "ui".into(),
                code: "ui.forbidden-element".into(),
                severity: Severity::Error,
                file: rel.into(),
                line: line_no,
                column: 1,
                message: format!(
                    "Uimori Shadow DOM에서는 <script>·<iframe>·외부 CSS·@import·외부 URL('{}')이 차단됩니다.",
                    m.as_str()
                ),
            });
        }
    }

    let mut css_chunks: Vec<(&str, usize)> = Vec::new();
    for cap in style_block_re().captures_iter(&norm) {
        if let Some(inner) = cap.get(1) {
            css_chunks.push((inner.as_str(), line_at_byte(&norm, inner.start())));
        }
    }
    if css_chunks.is_empty() && !html_tag_re().is_match(&norm) {
        css_chunks.push((norm.as_str(), 1));
    }

    for (chunk, base_line) in css_chunks {
        let clean = strip_css_comments_preserving_lines(chunk);
        let mut rules = Vec::new();
        walk_css_rules(&clean, base_line, 0, &mut rules);
        for (selector, body, line_no) in rules {
            if selector
                .split(',')
                .any(|part| root_selector_part_re().is_match(part.trim()))
            {
                findings.push(DiagnosticFinding {
                    section: "ui".into(),
                    code: "ui.shadow-dom-root-selector".into(),
                    severity: Severity::Warning,
                    file: rel.into(),
                    line: line_no,
                    column: 1,
                    message: "Shadow DOM styles/background.html에서는 :root 대신 고유 접두사 래퍼 클래스에 CSS 변수를 선언하세요.".into(),
                });
            }
            if let Some(cap) = fixed_width_px_re().captures(body) {
                if let Ok(px) = cap[1].parse::<u32>() {
                    if px >= 420 && !max_width_pct_re().is_match(body) {
                        findings.push(DiagnosticFinding {
                            section: "ui".into(),
                            code: "ui.fixed-wide-pixel-width".into(),
                            severity: Severity::Warning,
                            file: rel.into(),
                            line: line_no,
                            column: 1,
                            message: format!(
                                "max-width: 100% 없는 고정 폭({px}px)은 모바일 Shadow DOM 뷰포트에서 넘칠 수 있습니다."
                            ),
                        });
                    }
                }
            }
            if kind == ArtifactKind::Risum {
                for part in selector.split(',') {
                    let trimmed = part.trim();
                    if let Some(cap) = first_class_re().captures(trimmed) {
                        let cls = &cap[1];
                        if GENERIC_MODULE_CLASSES.contains(&cls) {
                            findings.push(DiagnosticFinding {
                                section: "ui".into(),
                                code: "ui.generic-module-class".into(),
                                severity: Severity::Warning,
                                file: rel.into(),
                                line: line_no,
                                column: 1,
                                message: format!(
                                    "접두사 없는 일반 CSS 클래스 '.{cls}'는 다중 모듈 병합 시 충돌합니다. 모듈 고유 접두사를 붙이세요."
                                ),
                            });
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn check_toggles_and_variables(
    toggles: &str,
    variables: &str,
    findings: &mut Vec<DiagnosticFinding>,
) {
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut open_group: Option<(usize, String)> = None;
    for (idx, raw) in toggles.replace("\r\n", "\n").lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let line_no = idx + 1;
        if line == "==groupEnd" {
            open_group = None;
            continue;
        }
        if line == "==divider" {
            continue;
        }
        if toggle_structural_re().is_match(line) {
            if line.ends_with("=group") {
                if let Some((prev_line, prev_raw)) = open_group.replace((line_no, line.to_string()))
                {
                    findings.push(DiagnosticFinding {
                        section: "toggles".into(),
                        code: "toggles.unclosed-group".into(),
                        severity: Severity::Warning,
                        file: "toggles.txt".into(),
                        line: prev_line,
                        column: 1,
                        message: format!(
                            "toggles.txt의 그룹 '{prev_raw}'이(가) 다음 그룹 전에 '==groupEnd'로 닫히지 않았습니다."
                        ),
                    });
                }
            }
            continue;
        }
        let parts: Vec<&str> = line.split('=').collect();
        if parts.len() < 2 || parts[0].trim().is_empty() {
            findings.push(DiagnosticFinding {
                section: "toggles".into(),
                code: "toggles.invalid-syntax".into(),
                severity: Severity::Error,
                file: "toggles.txt".into(),
                line: line_no,
                column: 1,
                message: format!("잘못된 toggles.txt 구문입니다: '{line}'"),
            });
            continue;
        }
        let key = parts[0].trim();
        if !seen_keys.insert(key.to_string()) {
            findings.push(DiagnosticFinding {
                section: "toggles".into(),
                code: "toggles.duplicate-key".into(),
                severity: Severity::Error,
                file: "toggles.txt".into(),
                line: line_no,
                column: 1,
                message: format!("toggles.txt에 중복된 토글 키 '{key}'가 있습니다."),
            });
        }
        if parts.len() == 2 {
            continue;
        }
        let ctrl_type = parts[2].trim();
        match ctrl_type {
            "text" | "textarea" => {
                if parts.len() > 3 {
                    findings.push(DiagnosticFinding {
                        section: "toggles".into(),
                        code: "toggles.invalid-syntax".into(),
                        severity: Severity::Error,
                        file: "toggles.txt".into(),
                        line: line_no,
                        column: 1,
                        message: format!("'{ctrl_type}' 컨트롤 뒤에 불필요한 '='가 있습니다: '{line}'"),
                    });
                }
            }
            "select" => {
                let opts_joined = parts[3..].join("=");
                let opt_count = opts_joined
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .count();
                if opt_count < 2 {
                    findings.push(DiagnosticFinding {
                        section: "toggles".into(),
                        code: "toggles.invalid-syntax".into(),
                        severity: Severity::Error,
                        file: "toggles.txt".into(),
                        line: line_no,
                        column: 1,
                        message: format!("select 토글은 쉼표로 구분된 옵션이 최소 2개 필요합니다: '{line}'"),
                    });
                }
            }
            _ => {
                findings.push(DiagnosticFinding {
                    section: "toggles".into(),
                    code: "toggles.invalid-syntax".into(),
                    severity: Severity::Error,
                    file: "toggles.txt".into(),
                    line: line_no,
                    column: 1,
                    message: format!("알 수 없는 토글 컨트롤 타입 '{ctrl_type}'입니다(허용: text, textarea, select)."),
                });
            }
        }
    }

    if let Some((open_line, open_raw)) = open_group {
        findings.push(DiagnosticFinding {
            section: "toggles".into(),
            code: "toggles.unclosed-group".into(),
            severity: Severity::Warning,
            file: "toggles.txt".into(),
            line: open_line,
            column: 1,
            message: format!(
                "toggles.txt의 그룹 '{open_raw}'이(가) '==groupEnd'로 닫히지 않았습니다. 템플릿 결합 시 후속 토글이 흡수되지 않도록 끝에 '==groupEnd'를 추가하세요."
            ),
        });
    }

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
                message: "variables.txt에서는 {{setdefaultvar::...}} 대신 Unpacked v2 'key=value' 형식을 사용하세요.".into(),
            });
        }
    }
}

pub(crate) fn check_lore_hygiene(
    doc: &WorkspaceDocument,
    nondet_by_lore: &HashMap<usize, Vec<(usize, String)>>,
    findings: &mut Vec<DiagnosticFinding>,
) {
    let mut folder_always: HashMap<&str, bool> = HashMap::new();
    for item in &doc.lorebook {
        if item.mode == "folder" {
            if !item.keys.is_empty() {
                folder_always.insert(item.keys.as_str(), item.always_active);
            }
            if !item.id.is_empty() {
                folder_always.insert(item.id.as_str(), item.always_active);
            }
        }
    }

    let mut always_folders_with_cond: HashSet<&str> = HashSet::new();

    for (idx, lore) in doc.lorebook.iter().enumerate() {
        if lore.mode == "folder" {
            continue;
        }
        let file = if lore.file_path.is_empty() {
            format!("lorebook/{}", lore.comment)
        } else {
            lore.file_path.clone()
        };

        let comment = lore.comment.trim();
        if !lore.file_path.is_empty()
            && (comment.is_empty() || generic_lore_comment_re().is_match(comment))
        {
            findings.push(DiagnosticFinding {
                section: "lore".into(),
                code: "lore.generic-or-empty-comment".into(),
                severity: Severity::Warning,
                file: file.clone(),
                line: 1,
                column: 1,
                message: "로어북 항목에 구체적인 comment를 적으세요(빈 이름이나 일반 이름은 Uimori 선택 효율을 떨어뜨립니다).".into(),
            });
        }

        if let Some(ref fid) = lore.folder_id {
            let fid_trim = fid.trim();
            if !fid_trim.is_empty() && !folder_always.is_empty() && !folder_always.contains_key(fid_trim)
            {
                findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.folder-order-mismatch".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: 1,
                    column: 1,
                    message: format!(
                        "항목의 folder_id '{fid_trim}'가 lorebook/_order.yaml에 선언된 폴더 ID와 일치하지 않습니다."
                    ),
                });
            }
        }

        let mut has_activate_dec = false;
        for (lidx, raw_line) in lore.content.replace("\r\n", "\n").lines().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !trimmed.starts_with("@@") {
                break;
            }
            let line_no = lidx + 1;
            if trimmed == "@@activate" || trimmed.starts_with("@@activate ") {
                has_activate_dec = true;
            }
            let low = trimmed.to_ascii_lowercase();
            if low == "@@indicator phi" || low.starts_with("@@indicator phi ") {
                findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.deprecated-indicator-phi".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: line_no,
                    column: 1,
                    message: "구형 @@indicator phi 대신 @@indicator replace_global_note를 사용하세요.".into(),
                });
            }
            let token = trimmed.split_whitespace().next().unwrap_or("");
            if matches!(
                token,
                "@@position"
                    | "@@inject_at"
                    | "@@inject_lore"
                    | "@@inject_lora"
                    | "@@probability"
                    | "@@scan_depth"
            ) {
                findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.uimori-unsupported-decorator".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: line_no,
                    column: 1,
                    message: format!("데코레이터 '{token}'는 Uimori 런타임에서 적용되지 않고 무시됩니다."),
                });
            }
        }

        let is_always = lore.always_active || has_activate_dec;
        if is_always {
            if let Some(macros) = nondet_by_lore.get(&idx) {
                for (line_no, macro_name) in macros {
                    findings.push(DiagnosticFinding {
                        section: "lore".into(),
                        code: "lore.constant-nondeterministic-cbs".into(),
                        severity: Severity::Warning,
                        file: file.clone(),
                        line: *line_no,
                        column: 1,
                        message: format!(
                            "상시 활성 로어북의 비결정론 CBS '{{{{{macro_name}}}}}'는 매 턴 KV 프롬프트 캐시를 무효화합니다. '{{{{rollp}}}}' 또는 '{{{{pick}}}}'을 사용하세요."
                        ),
                    });
                }
            }
        } else if let Some(ref fid) = lore.folder_id {
            if folder_always.get(fid.trim()).copied().unwrap_or(false) {
                always_folders_with_cond.insert(fid.trim());
            }
        }
    }

    let mut sorted_folders: Vec<&str> = always_folders_with_cond.into_iter().collect();
    sorted_folders.sort_unstable();
    for fid in sorted_folders {
        findings.push(DiagnosticFinding {
            section: "lore".into(),
            code: "lore.folder-always-active-with-conditional-child".into(),
            severity: Severity::Warning,
            file: "lorebook/_order.yaml".into(),
            line: 1,
            column: 1,
            message: format!(
                "폴더 '{fid}'가 always_active: true이지만 조건부(always_active: false) 항목을 포함하고 있습니다."
            ),
        });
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
                    message: format!(
                        "order의 'folder:{fid}'가 lorebook/_order.yaml의 folders: 목록에 선언되지 않았습니다."
                    ),
                });
            }
        }
    }
}

pub(crate) fn check_translation_guide_value(
    tg: &serde_json::Value,
    file_label: &str,
    require_fields: bool,
    findings: &mut Vec<DiagnosticFinding>,
) {
    let Some(tg_obj) = tg.as_object() else {
        findings.push(DiagnosticFinding {
            section: "translation_guide".into(),
            code: "translation-guide.invalid-schema".into(),
            severity: Severity::Error,
            file: file_label.into(),
            line: 1,
            column: 1,
            message: "translationGuide는 JSON 객체(Object)여야 합니다.".into(),
        });
        return;
    };
    for key in tg_obj.keys() {
        if !matches!(key.as_str(), "instructions" | "terms") {
            findings.push(DiagnosticFinding {
                section: "translation_guide".into(),
                code: "translation-guide.invalid-schema".into(),
                severity: Severity::Error,
                file: file_label.into(),
                line: 1,
                column: 1,
                message: format!("translationGuide에 허용되지 않는 키 '{key}'가 있습니다."),
            });
        }
    }
    match tg_obj.get("instructions") {
        Some(val) => match val.as_str() {
            Some(instr) => {
                if instr.chars().count() > 20_000 {
                    findings.push(DiagnosticFinding {
                        section: "translation_guide".into(),
                        code: "translation-guide.invalid-schema".into(),
                        severity: Severity::Error,
                        file: file_label.into(),
                        line: 1,
                        column: 1,
                        message: "translationGuide.instructions는 20,000자를 초과할 수 없습니다."
                            .into(),
                    });
                }
            }
            None => {
                findings.push(DiagnosticFinding {
                    section: "translation_guide".into(),
                    code: "translation-guide.invalid-schema".into(),
                    severity: Severity::Error,
                    file: file_label.into(),
                    line: 1,
                    column: 1,
                    message: "translationGuide.instructions는 문자열이어야 합니다.".into(),
                });
            }
        },
        None if require_fields => {
            findings.push(DiagnosticFinding {
                section: "translation_guide".into(),
                code: "translation-guide.invalid-schema".into(),
                severity: Severity::Error,
                file: file_label.into(),
                line: 1,
                column: 1,
                message: "translationGuide에 instructions 문자열 필드가 필요합니다.".into(),
            });
        }
        None => {}
    }
    match tg_obj.get("terms") {
        Some(val) => match val.as_array() {
            Some(terms) => {
                if terms.len() > 500 {
                    findings.push(DiagnosticFinding {
                        section: "translation_guide".into(),
                        code: "translation-guide.invalid-schema".into(),
                        severity: Severity::Error,
                        file: file_label.into(),
                        line: 1,
                        column: 1,
                        message: format!(
                            "translationGuide.terms는 최대 500개까지 허용됩니다(현재 {}개).",
                            terms.len()
                        ),
                    });
                }
                for (tidx, term) in terms.iter().enumerate() {
                    let Some(tobj) = term.as_object() else {
                        findings.push(DiagnosticFinding {
                            section: "translation_guide".into(),
                            code: "translation-guide.invalid-schema".into(),
                            severity: Severity::Error,
                            file: file_label.into(),
                            line: 1,
                            column: 1,
                            message: format!("translationGuide.terms[{tidx}]는 객체여야 합니다."),
                        });
                        continue;
                    };
                    for k in tobj.keys() {
                        if !matches!(k.as_str(), "source" | "target" | "note") {
                            findings.push(DiagnosticFinding {
                                section: "translation_guide".into(),
                                code: "translation-guide.invalid-schema".into(),
                                severity: Severity::Error,
                                file: file_label.into(),
                                line: 1,
                                column: 1,
                                message: format!(
                                    "translationGuide.terms[{tidx}]에 허용되지 않는 키 '{k}'가 있습니다."
                                ),
                            });
                        }
                    }
                    let src_ok = tobj
                        .get("source")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 300);
                    let tgt_ok = tobj
                        .get("target")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 300);
                    if !src_ok || !tgt_ok {
                        findings.push(DiagnosticFinding {
                            section: "translation_guide".into(),
                            code: "translation-guide.invalid-schema".into(),
                            severity: Severity::Error,
                            file: file_label.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "translationGuide.terms[{tidx}]의 source·target은 비공백 300자 이하여야 합니다."
                            ),
                        });
                    }
                    if let Some(note_val) = tobj.get("note") {
                        match note_val.as_str() {
                            Some(note) if note.chars().count() > 2000 => {
                                findings.push(DiagnosticFinding {
                                    section: "translation_guide".into(),
                                    code: "translation-guide.invalid-schema".into(),
                                    severity: Severity::Error,
                                    file: file_label.into(),
                                    line: 1,
                                    column: 1,
                                    message: format!(
                                        "translationGuide.terms[{tidx}].note는 2,000자를 초과할 수 없습니다."
                                    ),
                                });
                            }
                            None => {
                                findings.push(DiagnosticFinding {
                                    section: "translation_guide".into(),
                                    code: "translation-guide.invalid-schema".into(),
                                    severity: Severity::Error,
                                    file: file_label.into(),
                                    line: 1,
                                    column: 1,
                                    message: format!(
                                        "translationGuide.terms[{tidx}].note는 문자열이어야 합니다."
                                    ),
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
            None => {
                findings.push(DiagnosticFinding {
                    section: "translation_guide".into(),
                    code: "translation-guide.invalid-schema".into(),
                    severity: Severity::Error,
                    file: file_label.into(),
                    line: 1,
                    column: 1,
                    message: "translationGuide.terms는 배열이어야 합니다.".into(),
                });
            }
        },
        None if require_fields => {
            findings.push(DiagnosticFinding {
                section: "translation_guide".into(),
                code: "translation-guide.invalid-schema".into(),
                severity: Severity::Error,
                file: file_label.into(),
                line: 1,
                column: 1,
                message: "translationGuide에 terms 배열 필드가 필요합니다.".into(),
            });
        }
        None => {}
    }
}

pub(crate) fn check_raw_sidecar_rules(
    kind: ArtifactKind,
    raw: &RawSidecar,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if kind == ArtifactKind::Risum {
        if let Some(cjs) = raw
            .module_json
            .as_ref()
            .and_then(|v| {
                v.get("module")
                    .and_then(|m| m.get("cjs"))
                    .or_else(|| v.get("cjs"))
            })
            .and_then(|v| v.as_str())
        {
            if !cjs.trim().is_empty() {
                findings.push(DiagnosticFinding {
                    section: "module".into(),
                    code: "module.forbidden-cjs".into(),
                    severity: Severity::Error,
                    file: ".uifumi/raw.json".into(),
                    line: 1,
                    column: 1,
                    message: "신규 .risum 모듈에서는 레거시 cjs 페이로드 대신 scripts/lua/를 사용하세요.".into(),
                });
            }
        }
    }

    let card_tg = raw.card.as_ref().and_then(|c| {
        c.get("data")
            .and_then(|d| d.get("extensions"))
            .or_else(|| c.get("extensions"))
            .and_then(|e| e.get("uimori"))
            .and_then(|u| u.get("translationGuide"))
    });
    if let Some(tg) = card_tg.filter(|v| v.is_object()) {
        check_translation_guide_value(tg, ".uifumi/raw.json", false, findings);
    }

    if kind == ArtifactKind::Risum {
        let mod_tg = raw.module_json.as_ref().and_then(|m| {
            m.get("module")
                .and_then(|inner| inner.get("extensions"))
                .or_else(|| m.get("extensions"))
                .and_then(|e| e.get("uimori"))
                .and_then(|u| u.get("translationGuide"))
        });
        if let Some(tg) = mod_tg.filter(|v| v.is_object()) {
            check_translation_guide_value(tg, ".uifumi/raw.json", false, findings);
        }
    }
}

pub(crate) fn check_charx_legacy_module_fields(
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if doc.kind != ArtifactKind::Charx {
        return;
    }
    let residual_risuai = raw
        .card
        .as_ref()
        .and_then(|c| c.get("data").or(Some(c)))
        .and_then(|d| d.get("extensions"))
        .and_then(|e| e.get("risuai"))
        .and_then(|r| r.as_object());
    let has_residual_toggles = residual_risuai
        .and_then(|r| r.get("toggles"))
        .is_some_and(serde_json::Value::is_string);
    let has_residual_lla = residual_risuai.is_some_and(|r| r.contains_key("lowLevelAccess"));

    if !doc.toggles.trim().is_empty()
        && raw.present_keys.contains("charx.module.customModuleToggle")
        && !raw.present_keys.contains("card.risuai.toggles")
        && !has_residual_toggles
    {
        findings.push(DiagnosticFinding {
            section: "toggles".into(),
            code: "charx.legacy-module-only-toggles".into(),
            severity: Severity::Warning,
            file: "toggles.txt".into(),
            line: 1,
            column: 1,
            message: ".uifumi/raw.json이 레거시 module.risum 전용 customModuleToggle 레이아웃으로 고정돼 있어 card.data.extensions.risuai.toggles에 기록되지 않습니다(RisuAI·PocketRisu가 .charx 임포트 시 무시함).".into(),
        });
    }

    if doc.manifest.low_level_access == Some(true)
        && raw.present_keys.contains("charx.module.lowLevelAccess")
        && !raw.present_keys.contains("card.risuai.lowLevelAccess")
        && !has_residual_lla
    {
        findings.push(DiagnosticFinding {
            section: "manifest".into(),
            code: "charx.legacy-module-only-low-level-access".into(),
            severity: Severity::Warning,
            file: "uifumi.yaml".into(),
            line: 1,
            column: 1,
            message: ".uifumi/raw.json이 레거시 module.risum 전용 lowLevelAccess 레이아웃으로 고정돼 있어 card.data.extensions.risuai.lowLevelAccess에 기록되지 않습니다(RisuAI·PocketRisu·Uimori가 .charx 임포트 시 무시함).".into(),
        });
    }
}
