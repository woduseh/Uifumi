use crate::{
    cbs::{analyze_cbs, Severity},
    workspace::{load_workspace, WorkspaceDocument},
    Result,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::OnceLock,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticFinding {
    pub section: String,
    pub code: String,
    pub severity: Severity,
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VarLocation {
    pub file: String,
    pub line: usize,
    pub scope: String,
    pub access: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosisReport {
    pub ok: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub findings: Vec<DiagnosticFinding>,
    pub var_references: BTreeMap<String, Vec<VarLocation>>,
}

fn lua_var_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"\b(getState|setState|getChatVar|setChatVar)\s*\([^,)]*,\s*['"]([^'"]+)['"]"#)
            .unwrap()
    })
}

fn asset_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:<img[^>]+src=["']([^"']+)["']|\{\{(?:raw|image|img)::([^}]+)\}\})"#)
            .unwrap()
    })
}

fn parse_defined_vars(variables_txt: &str, toggles_txt: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for line in variables_txt.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, _)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                set.insert(key.to_string());
            }
        }
    }
    for line in toggles_txt.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('=') {
            continue;
        }
        if let Some((k, _)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                set.insert(key.to_string());
                set.insert(format!("toggle_{key}"));
            }
        }
    }
    set
}

pub fn diagnose_workspace(workspace_dir: &Path) -> Result<DiagnosisReport> {
    let doc = load_workspace(workspace_dir)?;
    Ok(diagnose_document(&doc))
}

fn check_text_block(
    file: String,
    text: &str,
    asset_keys: &HashSet<String>,
    defined_vars: &mut HashSet<String>,
    var_refs: &mut BTreeMap<String, Vec<VarLocation>>,
    findings: &mut Vec<DiagnosticFinding>,
) {
    if text.is_empty() {
        return;
    }
    let analysis = analyze_cbs(text);
    for issue in analysis.issues {
        findings.push(DiagnosticFinding {
            section: "cbs".into(),
            code: issue.code,
            severity: issue.severity,
            file: file.clone(),
            line: issue.line,
            column: issue.column,
            message: issue.message,
        });
    }
    for usage in analysis.usages {
        if usage.access == "write" || usage.access == "update" {
            defined_vars.insert(usage.name.clone());
        }
        var_refs.entry(usage.name).or_default().push(VarLocation {
            file: file.clone(),
            line: usage.line,
            scope: usage.scope,
            access: usage.access,
        });
    }

    if !asset_keys.is_empty() {
        for (idx, line) in text.lines().enumerate() {
            for cap in asset_ref_re().captures_iter(line) {
                let raw = cap
                    .get(1)
                    .or_else(|| cap.get(2))
                    .map(|m| m.as_str().trim())
                    .unwrap_or("");
                if raw.is_empty()
                    || raw.starts_with("http://")
                    || raw.starts_with("https://")
                    || raw.starts_with("data:")
                    || raw.contains("{{")
                {
                    continue;
                }
                let bare = raw
                    .trim_start_matches("embeded://")
                    .split('.')
                    .next()
                    .unwrap_or(raw);
                if !asset_keys.contains(raw) && !asset_keys.contains(bare) {
                    findings.push(DiagnosticFinding {
                        section: "assets".into(),
                        code: "assets.missing-reference".into(),
                        severity: Severity::Warning,
                        file: file.clone(),
                        line: idx + 1,
                        column: 1,
                        message: format!(
                            "에셋 참조 '{raw}'에 해당하는 파일이 assets/ 폴더에 없습니다."
                        ),
                    });
                }
            }
        }
    }
}

pub fn diagnose_document(doc: &WorkspaceDocument) -> DiagnosisReport {
    let mut findings = Vec::new();
    let mut var_refs: BTreeMap<String, Vec<VarLocation>> = BTreeMap::new();
    let mut defined_vars = parse_defined_vars(&doc.variables, &doc.toggles);

    let asset_keys: HashSet<String> = doc
        .assets
        .iter()
        .flat_map(|a| {
            let base = Path::new(&a.path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            vec![
                a.path.clone(),
                a.name.clone(),
                base,
                format!("embeded://{}", a.path),
            ]
        })
        .collect();

    check_text_block("description.md".into(), &doc.description, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
    check_text_block("first-message.md".into(), &doc.first_message, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
    check_text_block("global-note.md".into(), &doc.global_note, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
    check_text_block("styles/background.html".into(), &doc.background_html, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);

    for g in &doc.greetings {
        check_text_block(g.file_path.clone(), &g.content, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
    }
    for lore in &doc.lorebook {
        if lore.mode != "folder" {
            check_text_block(lore.file_path.clone(), &lore.content, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
            if lore.use_regex && !lore.keys.trim().is_empty() {
                if let Err(err) = Regex::new(lore.keys.trim()) {
                    findings.push(DiagnosticFinding {
                        section: "lore".into(),
                        code: "lore.invalid-regex".into(),
                        severity: Severity::Error,
                        file: lore.file_path.clone(),
                        line: 1,
                        column: 1,
                        message: format!("로어북 정규식 키워드 오류: {err}"),
                    });
                }
            }
        }
    }
    for p in &doc.prompts {
        check_text_block(p.file_path.clone(), &p.text, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
        if let Some(ref inner) = p.inner_format {
            check_text_block(p.file_path.clone(), inner, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
        }
    }

    for (idx, sec) in doc.lua_sections.iter().enumerate() {
        let file = format!("scripts/lua/{:03}_{}.lua", idx + 1, sec.name);
        if !sec.content.trim().is_empty() {
            if let Err(errors) = full_moon::parse(&sec.content) {
                for err in errors {
                    findings.push(DiagnosticFinding {
                        section: "lua".into(),
                        code: "lua.syntax-error".into(),
                        severity: Severity::Error,
                        file: file.clone(),
                        line: 1,
                        column: 1,
                        message: format!("Lua 문법 오류: {err}"),
                    });
                }
            }
            for (lno, line) in sec.content.lines().enumerate() {
                for cap in lua_var_re().captures_iter(line) {
                    let fn_name = &cap[1];
                    let var_name = cap[2].to_string();
                    let access = if fn_name.starts_with("set") {
                        defined_vars.insert(var_name.clone());
                        "write"
                    } else {
                        "read"
                    };
                    var_refs.entry(var_name).or_default().push(VarLocation {
                        file: file.clone(),
                        line: lno + 1,
                        scope: "chat".into(),
                        access: access.into(),
                    });
                }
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
    for rule in &doc.regex_scripts {
        let file = if rule.file_path.is_empty() {
            format!("scripts/regex/{}", rule.comment)
        } else {
            rule.file_path.clone()
        };
        if !valid_regex_types.contains(&rule.regex_type.as_str()) {
            findings.push(DiagnosticFinding {
                section: "regex".into(),
                code: "regex.invalid-type".into(),
                severity: Severity::Warning,
                file: file.clone(),
                line: 1,
                column: 1,
                message: format!("알 수 없는 정규식 타입입니다: '{}'", rule.regex_type),
            });
        }
        if !rule.in_pattern.is_empty() {
            if let Err(err) = Regex::new(&rule.in_pattern) {
                let msg = err.to_string();
                if !msg.contains("look-around") && !msg.contains("backreferences") {
                    findings.push(DiagnosticFinding {
                        section: "regex".into(),
                        code: "regex.invalid-pattern".into(),
                        severity: Severity::Error,
                        file: file.clone(),
                        line: 1,
                        column: 1,
                        message: format!("정규식 패턴 컴파일 실패: {err}"),
                    });
                }
            }
        }
        check_text_block(file, &rule.out_pattern, &asset_keys, &mut defined_vars, &mut var_refs, &mut findings);
    }

    for (var_name, locs) in &var_refs {
        let is_global = locs.iter().all(|l| l.scope == "global");
        if is_global || defined_vars.contains(var_name) {
            continue;
        }
        if let Some(first) = locs.first() {
            findings.push(DiagnosticFinding {
                section: "variables".into(),
                code: "vars.undefined-read".into(),
                severity: Severity::Warning,
                file: first.file.clone(),
                line: first.line,
                column: 1,
                message: format!(
                    "변수 '{var_name}'은(는) 읽기만 있고 기본값이나 쓰기 호출이 발견되지 않았습니다."
                ),
            });
        }
    }

    let error_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();

    DiagnosisReport {
        ok: error_count == 0,
        error_count,
        warning_count,
        findings,
        var_references: var_refs,
    }
}
