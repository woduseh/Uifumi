use crate::{
    cbs::{analyze_cbs, Severity},
    codec_charx::normalize_regex_type,
    lua_analysis::analyze_lua,
    simulate::{compile_fancy_regex, parse_default_toggles, parse_default_vars},
    workspace::{load_workspace, ArtifactKind, WorkspaceDocument},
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
#[cfg_attr(test, derive(ts_rs::TS))]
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

fn asset_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:<img[^>]+src=["']([^"']+)["']|\{\{(?:raw|image|img|asset)::([^}]+)\}\})"#)
            .unwrap()
    })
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
    let stripped = raw.strip_prefix("embeded://").unwrap_or(raw);
    stripped.replace('\\', "/").trim_start_matches('/').to_string()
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

fn root_doc_labels(kind: ArtifactKind) -> (&'static str, &'static str) {
    match kind {
        ArtifactKind::Risup => ("main-prompt.md", "jailbreak.md"),
        ArtifactKind::Charx | ArtifactKind::Risum => ("description.md", "first-message.md"),
    }
}

pub fn diagnose_workspace(workspace_dir: &Path) -> Result<DiagnosisReport> {
    let doc = load_workspace(workspace_dir)?;
    Ok(diagnose_document(&doc))
}

struct DiagnoseAccum {
    defined_chat_vars: HashSet<String>,
    defined_temp_vars: HashSet<String>,
    var_refs: BTreeMap<String, Vec<VarLocation>>,
    findings: Vec<DiagnosticFinding>,
}

fn check_text_block(
    file: String,
    text: &str,
    asset_keys: &HashSet<String>,
    acc: &mut DiagnoseAccum,
) {
    if text.is_empty() {
        return;
    }
    let analysis = analyze_cbs(text);
    for issue in analysis.issues {
        acc.findings.push(DiagnosticFinding {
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
            if usage.scope == "temp" {
                acc.defined_temp_vars.insert(usage.name.clone());
            } else {
                acc.defined_chat_vars.insert(usage.name.clone());
            }
        }
        acc.var_refs.entry(usage.name).or_default().push(VarLocation {
            file: file.clone(),
            line: usage.line,
            scope: usage.scope,
            access: usage.access,
        });
    }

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
                || raw.starts_with("blob:")
                || raw.starts_with("//")
                || raw.starts_with('#')
                || raw.contains("{{")
            {
                continue;
            }
            let norm = normalize_asset_ref(raw);
            if !asset_keys.contains(&norm) {
                acc.findings.push(DiagnosticFinding {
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

pub fn diagnose_document(doc: &WorkspaceDocument) -> DiagnosisReport {
    let mut defined_chat_vars: HashSet<String> = parse_default_vars(&doc.variables)
        .into_keys()
        .collect();
    for key in parse_default_toggles(&doc.toggles).into_keys() {
        defined_chat_vars.insert(format!("toggle_{key}"));
        defined_chat_vars.insert(key);
    }

    let mut acc = DiagnoseAccum {
        defined_chat_vars,
        defined_temp_vars: HashSet::new(),
        var_refs: BTreeMap::new(),
        findings: Vec::new(),
    };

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
        asset_keys.insert(norm_path);
    }

    let (desc_label, first_label) = root_doc_labels(doc.kind);
    check_text_block(desc_label.into(), &doc.description, &asset_keys, &mut acc);
    check_text_block(first_label.into(), &doc.first_message, &asset_keys, &mut acc);
    check_text_block("global-note.md".into(), &doc.global_note, &asset_keys, &mut acc);
    check_text_block("creator-notes.md".into(), &doc.creator_notes, &asset_keys, &mut acc);
    check_text_block("example-message.md".into(), &doc.example_message, &asset_keys, &mut acc);
    check_text_block(
        "styles/background.html".into(),
        &doc.background_html,
        &asset_keys,
        &mut acc,
    );

    for g in &doc.greetings {
        check_text_block(g.file_path.clone(), &g.content, &asset_keys, &mut acc);
    }
    for lore in &doc.lorebook {
        if lore.mode != "folder" {
            let file = if lore.file_path.is_empty() {
                format!("lorebook/{}", lore.comment)
            } else {
                lore.file_path.clone()
            };
            check_text_block(file.clone(), &lore.content, &asset_keys, &mut acc);
            if lore.use_regex {
                if !lore.keys.trim().is_empty() {
                    if let Err(err) = compile_fancy_regex(lore.keys.trim(), "i") {
                        acc.findings.push(DiagnosticFinding {
                            section: "lore".into(),
                            code: "lore.invalid-regex".into(),
                            severity: Severity::Error,
                            file: file.clone(),
                            line: 1,
                            column: 1,
                            message: format!("로어북 정규식 키워드 오류: {err}"),
                        });
                    }
                }
                if lore.selective && !lore.secondary_keys.trim().is_empty() {
                    if let Err(err) = compile_fancy_regex(lore.secondary_keys.trim(), "i") {
                        acc.findings.push(DiagnosticFinding {
                            section: "lore".into(),
                            code: "lore.invalid-regex".into(),
                            severity: Severity::Error,
                            file,
                            line: 1,
                            column: 1,
                            message: format!("로어북 보조 정규식 키워드 오류: {err}"),
                        });
                    }
                }
            }
        }
    }
    for p in &doc.prompts {
        let file = if p.file_path.is_empty() {
            format!("prompts/{}", p.id)
        } else {
            p.file_path.clone()
        };
        check_text_block(file.clone(), &p.text, &asset_keys, &mut acc);
        if let Some(ref inner) = p.inner_format {
            check_text_block(file, inner, &asset_keys, &mut acc);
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
            match analyze_lua(&sec.content) {
                Ok(hits) => {
                    for hit in hits {
                        if hit.access == "write" {
                            acc.defined_chat_vars.insert(hit.effective_var.clone());
                        }
                        acc.var_refs
                            .entry(hit.effective_var)
                            .or_default()
                            .push(VarLocation {
                                file: file.clone(),
                                line: hit.line,
                                scope: hit.scope.into(),
                                access: hit.access.into(),
                            });
                    }
                }
                Err(errors) => {
                    for err in errors {
                        acc.findings.push(DiagnosticFinding {
                            section: "lua".into(),
                            code: "lua.syntax-error".into(),
                            severity: Severity::Error,
                            file: file.clone(),
                            line: err.line,
                            column: err.column,
                            message: format!("Lua 문법 오류: {}", err.message),
                        });
                    }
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
        let norm_type = normalize_regex_type(&rule.regex_type);
        if !valid_regex_types.contains(&norm_type.as_str()) {
            acc.findings.push(DiagnosticFinding {
                section: "regex".into(),
                code: "regex.invalid-type".into(),
                severity: Severity::Warning,
                file: file.clone(),
                line: 1,
                column: 1,
                message: format!("알 수 없는 정규식 타입입니다: '{}'", rule.regex_type),
            });
        }
        if rule.able_flag && !rule.flag.is_empty() {
            if let Some(msg) = validate_js_regex_flags(&rule.flag) {
                acc.findings.push(DiagnosticFinding {
                    section: "regex".into(),
                    code: "regex.invalid-flag".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: 1,
                    column: 1,
                    message: msg,
                });
            }
        }
        if !rule.in_pattern.is_empty() {
            let eff_flag = if rule.able_flag {
                rule.flag.as_str()
            } else {
                "g"
            };
            if let Err(err) = compile_fancy_regex(&rule.in_pattern, eff_flag) {
                acc.findings.push(DiagnosticFinding {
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
        check_text_block(file, &rule.out_pattern, &asset_keys, &mut acc);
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
            if !acc.defined_chat_vars.contains(var_name) {
                acc.findings.push(DiagnosticFinding {
                    section: "variables".into(),
                    code: "vars.undefined-read".into(),
                    severity: Severity::Warning,
                    file: first_chat.file.clone(),
                    line: first_chat.line,
                    column: 1,
                    message: format!(
                        "변수 '{var_name}'은(는) 읽기만 있고 기본값이나 쓰기 호출이 발견되지 않았습니다."
                    ),
                });
            }
        }
        if let Some(first_temp) = locs.iter().find(|l| l.scope == "temp") {
            if !acc.defined_temp_vars.contains(var_name) {
                acc.findings.push(DiagnosticFinding {
                    section: "variables".into(),
                    code: "vars.undefined-read".into(),
                    severity: Severity::Warning,
                    file: first_temp.file.clone(),
                    line: first_temp.line,
                    column: 1,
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
    fn reports_missing_assets_even_when_empty_and_handles_dotted_names() {
        let mut doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "{{img::hero.v2}} {{raw::missing_sprite}} <img src=\"assets/other/hero.v2.png\">".into(),
            ..Default::default()
        };
        let empty_rep = diagnose_document(&doc);
        let missing_empty: Vec<&DiagnosticFinding> = empty_rep
            .findings
            .iter()
            .filter(|f| f.code == "assets.missing-reference")
            .collect();
        assert_eq!(missing_empty.len(), 3);

        doc.assets.push(AssetEntry {
            path: "assets/other/hero.v2.png".into(),
            name: "hero.v2".into(),
            ext: "png".into(),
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
        assert!(missing[0].message.contains("missing_sprite"));
    }

    #[test]
    fn reports_risup_labels_lua_line_regex_flags_and_secondary_lore_regex() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risup,
            description: "{{getvar::undef_chat}} {{settempvar::undef_chat::1}}".into(),
            first_message: "{{gettempvar::undef_temp}}".into(),
            creator_notes: "{{#when::1}}unclosed".into(),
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
            regex_scripts: vec![RegexItem {
                file_path: "scripts/regex/r.yaml".into(),
                regex_type: "editRequest".into(),
                flag: "gxz".into(),
                able_flag: true,
                in_pattern: "foo".into(),
                ..Default::default()
            }],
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
            .any(|f| f.code == "regex.invalid-flag"));
        assert!(!rep.findings.iter().any(|f| f.code == "regex.invalid-type"));
    }
}
