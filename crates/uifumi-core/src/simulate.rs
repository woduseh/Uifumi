use crate::{
    workspace::{load_workspace, LorebookItem, WorkspaceDocument},
    Result,
};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SimulateRequest {
    #[serde(default)]
    pub message: String,
    #[serde(default = "default_sim_mode")]
    pub mode: String,
    #[serde(default = "default_user_name")]
    pub user_name: String,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    pub input_text: Option<String>,
}

fn default_sim_mode() -> String {
    "editdisplay".into()
}
fn default_user_name() -> String {
    "User".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivatedLore {
    pub comment: String,
    pub file_path: String,
    pub insert_order: i64,
    pub reason: String,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulateResult {
    pub active_lore: Vec<ActivatedLore>,
    pub before_text: String,
    pub after_cbs: String,
    pub after_regex: String,
    pub applied_regex: Vec<String>,
    pub resolved_variables: BTreeMap<String, String>,
    pub estimated_tokens: usize,
}

pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let chars = text.chars().count();
    ((chars as f64) / 3.2).ceil() as usize
}

fn parse_default_vars(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

fn match_lore_keys(haystack: &str, keys: &str, use_regex: bool) -> Option<String> {
    let trimmed = keys.trim();
    if trimmed.is_empty() {
        return None;
    }
    if use_regex {
        if let Ok(re) = RegexBuilder::new(trimmed).case_insensitive(true).build() {
            if re.is_match(haystack) {
                return Some(format!("regex:{trimmed}"));
            }
        }
        return None;
    }
    let lower_hay = haystack.to_lowercase();
    for token in trimmed.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if lower_hay.contains(&token.to_lowercase()) {
            return Some(format!("key:{token}"));
        }
    }
    None
}

fn evaluate_cbs(text: &str, char_name: &str, user_name: &str, vars: &mut BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j + 1 < len && depth > 0 {
                if bytes[j] == b'{' && bytes[j + 1] == b'{' {
                    depth += 1;
                    j += 2;
                } else if bytes[j] == b'}' && bytes[j + 1] == b'}' {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            if depth > 0 {
                out.push_str(&text[i..]);
                break;
            }
            let inner = text[i + 2..j - 2].trim();
            if inner.starts_with("//") {
                i = j;
                continue;
            }
            let lower = inner.to_ascii_lowercase();
            if lower == "char" {
                out.push_str(char_name);
            } else if lower == "user" {
                out.push_str(user_name);
            } else if let Some((fn_name, rest)) = inner.split_once("::") {
                let norm = fn_name.trim().to_ascii_lowercase();
                let eval_rest = evaluate_cbs(rest, char_name, user_name, vars);
                match norm.as_str() {
                    "getvar" | "var" | "gettempvar" | "getglobalvar" => {
                        let key = eval_rest.trim();
                        if let Some(val) = vars.get(key) {
                            out.push_str(val);
                        }
                    }
                    "setvar" | "settempvar" => {
                        if let Some((k, v)) = eval_rest.split_once("::") {
                            vars.insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                    "setdefaultvar" => {
                        if let Some((k, v)) = eval_rest.split_once("::") {
                            vars.entry(k.trim().to_string())
                                .or_insert_with(|| v.trim().to_string());
                        }
                    }
                    "addvar" => {
                        if let Some((k, v)) = eval_rest.split_once("::") {
                            let cur = vars
                                .get(k.trim())
                                .and_then(|s| s.parse::<f64>().ok())
                                .unwrap_or(0.0);
                            let delta = v.trim().parse::<f64>().unwrap_or(0.0);
                            vars.insert(k.trim().to_string(), format!("{}", cur + delta));
                        }
                    }
                    "random" => {
                        if let Some(first) = eval_rest.split("::").next() {
                            out.push_str(first);
                        }
                    }
                    _ => out.push_str(&text[i..j]),
                }
            } else {
                out.push_str(&text[i..j]);
            }
            i = j;
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn simulate_workspace(workspace_dir: &Path, req: &SimulateRequest) -> Result<SimulateResult> {
    let doc = load_workspace(workspace_dir)?;
    Ok(simulate_document(&doc, req))
}

pub fn simulate_document(doc: &WorkspaceDocument, req: &SimulateRequest) -> SimulateResult {
    let mut vars = parse_default_vars(&doc.variables);
    for (k, v) in &req.variables {
        vars.insert(k.clone(), v.clone());
    }

    let mut active_lore: Vec<ActivatedLore> = Vec::new();
    let lore_sorted: Vec<&LorebookItem> = {
        let mut v: Vec<&LorebookItem> = doc
            .lorebook
            .iter()
            .filter(|l| l.mode != "folder")
            .collect();
        v.sort_by_key(|l| l.insert_order);
        v
    };

    for lore in lore_sorted {
        let reason = if lore.always_active || lore.mode == "constant" {
            Some("alwaysActive".to_string())
        } else if let Some(primary) = match_lore_keys(&req.message, &lore.keys, lore.use_regex) {
            if lore.selective && !lore.secondary_keys.trim().is_empty() {
                match_lore_keys(&req.message, &lore.secondary_keys, lore.use_regex)
                    .map(|sec| format!("{primary} + {sec}"))
            } else {
                Some(primary)
            }
        } else {
            None
        };

        if let Some(reason) = reason {
            let evaluated = evaluate_cbs(&lore.content, &doc.manifest.name, &req.user_name, &mut vars);
            active_lore.push(ActivatedLore {
                comment: lore.comment.clone(),
                file_path: lore.file_path.clone(),
                insert_order: lore.insert_order,
                reason,
                estimated_tokens: estimate_tokens(&evaluated),
            });
        }
    }

    let before_text = req
        .input_text
        .clone()
        .unwrap_or_else(|| {
            if !doc.first_message.is_empty() {
                doc.first_message.clone()
            } else {
                req.message.clone()
            }
        });
    let after_cbs = evaluate_cbs(&before_text, &doc.manifest.name, &req.user_name, &mut vars);

    let mut current = after_cbs.clone();
    let mut applied_regex = Vec::new();
    let target_mode = req.mode.to_ascii_lowercase();

    for rule in &doc.regex_scripts {
        if rule.regex_type.to_ascii_lowercase() != target_mode || rule.in_pattern.is_empty() {
            continue;
        }
        let mut builder = RegexBuilder::new(&rule.in_pattern);
        if rule.flag.contains('i') {
            builder.case_insensitive(true);
        }
        if rule.flag.contains('m') {
            builder.multi_line(true);
        }
        if rule.flag.contains('s') {
            builder.dot_matches_new_line(true);
        }
        if let Ok(re) = builder.build() {
            let replaced = re.replace_all(&current, rule.out_pattern.as_str()).to_string();
            if replaced != current {
                applied_regex.push(if rule.comment.is_empty() {
                    rule.in_pattern.clone()
                } else {
                    rule.comment.clone()
                });
                current = replaced;
            }
        }
    }

    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&current) + lore_tokens;

    SimulateResult {
        active_lore,
        before_text,
        after_cbs,
        after_regex: current,
        applied_regex,
        resolved_variables: vars,
        estimated_tokens,
    }
}
