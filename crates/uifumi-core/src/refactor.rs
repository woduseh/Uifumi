use crate::{
    cbs::{
        collect_cbs_var_spans, is_asset_cbs_macro, normalize_fn, parse_cbs_cst,
        segment_is_plain_ident, trimmed_subspan, CbsNode, CbsRefKind, Span,
    },
    lua_analysis::try_rename_lua_var_scoped,
    store::WorkspaceEdit,
    workspace::{ArtifactKind, WorkspaceDocument},
    Result, UifumiError,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::OnceLock,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum RenameScope {
    #[default]
    All,
    Chat,
    Temp,
    Toggle,
}

impl RenameScope {
    pub fn from_str_opt(raw: Option<&str>) -> Result<Self> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("all") => Ok(Self::All),
            Some("chat") => Ok(Self::Chat),
            Some("temp") => Ok(Self::Temp),
            Some("toggle") | Some("global") => Ok(Self::Toggle),
            Some(other) => Err(UifumiError::Format(format!(
                "지원하지 않는 변수 스코프 '{other}'입니다(허용: all, chat, temp, toggle)."
            ))),
        }
    }

    fn includes_chat(self) -> bool {
        matches!(self, Self::All | Self::Chat)
    }

    fn includes_temp(self) -> bool {
        matches!(self, Self::All | Self::Temp)
    }

    fn includes_toggle(self) -> bool {
        matches!(self, Self::All | Self::Toggle)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AssetRenameReport {
    pub path: String,
    pub updated_files: Vec<String>,
    pub occurrences: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct VarRenameReport {
    pub old_name: String,
    pub new_name: String,
    pub updated_files: Vec<String>,
    pub occurrences: usize,
}

pub struct AssetRefReplacement {
    pub old_stem: String,
    pub new_stem: String,
    pub old_filename: String,
    pub new_filename: String,
    pub old_rel: String,
    pub new_rel: String,
}

fn img_src_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(<img\b[^>]*?\bsrc\s*=\s*["'])([^"']+)(["'])"#).unwrap())
}

fn embedded_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"embedd?ed://[^\s"'<>)}\]]+"#).unwrap())
}

fn onboarding_var_name_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[\s/])risu-change-var-name\s*=\s*(?:"([^"<>]*)"|'([^'<>]*)')"#)
            .unwrap()
    })
}

fn root_doc_labels(kind: ArtifactKind) -> (&'static str, &'static str) {
    match kind {
        ArtifactKind::Risup => ("main-prompt.md", "jailbreak.md"),
        ArtifactKind::Charx | ArtifactKind::Risum => ("description.md", "first-message.md"),
    }
}

fn apply_span_edits(text: &str, mut edits: Vec<(Span, String)>) -> (String, usize) {
    if edits.is_empty() {
        return (text.to_string(), 0);
    }
    edits.sort_by_key(|(sp, _)| std::cmp::Reverse(sp.start));
    let mut out = text.to_string();
    let count = edits.len();
    for (sp, rep) in edits {
        out.replace_range(sp.start..sp.end, &rep);
    }
    (out, count)
}

fn collect_cbs_asset_edits(
    text: &str,
    nodes: &[CbsNode],
    target_map: &HashMap<String, String>,
    edits: &mut Vec<(Span, String)>,
) {
    for node in nodes {
        match node {
            CbsNode::Text { .. }
            | CbsNode::Comment { .. }
            | CbsNode::StrayCloser { .. }
            | CbsNode::StrayElse { .. } => {}
            CbsNode::Block {
                header_segments,
                then_body,
                else_body,
                ..
            } => {
                for seg in header_segments {
                    collect_cbs_asset_edits(text, &seg.nodes, target_map, edits);
                }
                collect_cbs_asset_edits(text, then_body, target_map, edits);
                if let Some(eb) = else_body {
                    collect_cbs_asset_edits(text, eb, target_map, edits);
                }
            }
            CbsNode::Macro {
                segments, closed, ..
            } => {
                if *closed && segments.len() >= 2 {
                    let func = normalize_fn(segments[0].span.slice(text));
                    if is_asset_cbs_macro(&func) && segment_is_plain_ident(&segments[1]) {
                        let target_sp = trimmed_subspan(text, segments[1].span);
                        if let Some(next_val) = target_map.get(target_sp.slice(text)) {
                            edits.push((target_sp, next_val.clone()));
                            continue;
                        }
                    }
                }
                for seg in segments {
                    collect_cbs_asset_edits(text, &seg.nodes, target_map, edits);
                }
            }
        }
    }
}

pub fn replace_asset_refs_in_text(text: &str, reps: &[AssetRefReplacement]) -> (String, usize) {
    if text.is_empty() || reps.is_empty() {
        return (text.to_string(), 0);
    }

    let mut target_map: HashMap<String, String> = HashMap::with_capacity(reps.len() * 4);
    let mut has_embed_changes = false;
    for rep in reps {
        if rep.old_stem != rep.new_stem && !rep.old_stem.is_empty() {
            target_map.insert(rep.old_stem.clone(), rep.new_stem.clone());
        }
        if rep.old_filename != rep.new_filename && !rep.old_filename.is_empty() {
            target_map.insert(rep.old_filename.clone(), rep.new_filename.clone());
        }
        if rep.old_rel != rep.new_rel && !rep.old_rel.is_empty() {
            target_map.insert(rep.old_rel.clone(), rep.new_rel.clone());
            for scheme in ["embeded", "embedded"] {
                target_map.insert(
                    format!("{scheme}://{}", rep.old_rel),
                    format!("{scheme}://{}", rep.new_rel),
                );
            }
            has_embed_changes = true;
        }
    }
    if target_map.is_empty() {
        return (text.to_string(), 0);
    }

    let mut current = text.to_string();
    let mut count = 0usize;

    if current.contains("{{") {
        let cst = parse_cbs_cst(&current);
        let mut cbs_edits = Vec::new();
        collect_cbs_asset_edits(&current, &cst, &target_map, &mut cbs_edits);
        if !cbs_edits.is_empty() {
            let (next_cbs, n) = apply_span_edits(&current, cbs_edits);
            current = next_cbs;
            count += n;
        }
    }

    if current.contains("<img") || current.contains("<IMG") {
        let mut next_img = String::with_capacity(current.len());
        let mut last_img = 0usize;
        let mut img_hits = 0usize;
        for cap in img_src_re().captures_iter(&current) {
            let m = cap.get(0).unwrap();
            let before = &cap[1];
            let src = cap[2].trim();
            let after = &cap[3];
            next_img.push_str(&current[last_img..m.start()]);
            if let Some(next_src) = target_map.get(src) {
                next_img.push_str(before);
                next_img.push_str(next_src);
                next_img.push_str(after);
                img_hits += 1;
            } else {
                next_img.push_str(m.as_str());
            }
            last_img = m.end();
        }
        if img_hits > 0 {
            next_img.push_str(&current[last_img..]);
            current = next_img;
            count += img_hits;
        }
    }

    if has_embed_changes && current.contains("embed") {
        let mut next_emb = String::with_capacity(current.len());
        let mut last_emb = 0usize;
        let mut emb_hits = 0usize;
        for m in embedded_ref_re().find_iter(&current) {
            next_emb.push_str(&current[last_emb..m.start()]);
            if let Some(next_uri) = target_map.get(m.as_str()) {
                next_emb.push_str(next_uri);
                emb_hits += 1;
            } else {
                next_emb.push_str(m.as_str());
            }
            last_emb = m.end();
        }
        if emb_hits > 0 {
            next_emb.push_str(&current[last_emb..]);
            current = next_emb;
            count += emb_hits;
        }
    }

    (current, count)
}

pub fn rewrite_asset_refs_in_workspace(
    workspace_dir: &Path,
    reps: &[AssetRefReplacement],
) -> Result<(Vec<String>, usize)> {
    if reps.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let mut edit = WorkspaceEdit::load(workspace_dir)?;
    let (updated_files, total) = rewrite_asset_refs_in_doc(&mut edit.document, reps);
    if total > 0 {
        edit.save(workspace_dir)?;
    }
    Ok((updated_files, total))
}

fn apply_text_field<F: Fn(&str) -> (String, usize)>(
    label: &str,
    field: &mut String,
    f: &F,
    updated: &mut BTreeSet<String>,
    total: &mut usize,
) {
    let (next, n) = f(field);
    if n > 0 && next != *field {
        *field = next;
        *total += n;
        updated.insert(label.to_string());
    }
}

pub fn rewrite_asset_refs_in_doc(
    doc: &mut WorkspaceDocument,
    reps: &[AssetRefReplacement],
) -> (Vec<String>, usize) {
    let mut updated = BTreeSet::new();
    let mut total = 0usize;
    let xform = |s: &str| replace_asset_refs_in_text(s, reps);
    let (desc_label, first_label) = root_doc_labels(doc.kind);

    apply_text_field(desc_label, &mut doc.description, &xform, &mut updated, &mut total);
    apply_text_field(first_label, &mut doc.first_message, &xform, &mut updated, &mut total);
    apply_text_field("scenario.md", &mut doc.scenario, &xform, &mut updated, &mut total);
    apply_text_field("personality.md", &mut doc.personality, &xform, &mut updated, &mut total);
    apply_text_field("global-note.md", &mut doc.global_note, &xform, &mut updated, &mut total);
    apply_text_field("creator-notes.md", &mut doc.creator_notes, &xform, &mut updated, &mut total);
    apply_text_field("example-message.md", &mut doc.example_message, &xform, &mut updated, &mut total);
    apply_text_field(
        "styles/background.html",
        &mut doc.background_html,
        &xform,
        &mut updated,
        &mut total,
    );
    if let Some(ref mut ob) = doc.onboarding {
        apply_text_field(
            "onboarding/index.html",
            &mut ob.html,
            &xform,
            &mut updated,
            &mut total,
        );
        apply_text_field(
            "onboarding/floating-button.html",
            &mut ob.floating_button_html,
            &xform,
            &mut updated,
            &mut total,
        );
    }

    for g in &mut doc.greetings {
        let label = g.file_path.clone();
        apply_text_field(&label, &mut g.content, &xform, &mut updated, &mut total);
    }
    for l in &mut doc.lorebook {
        if l.mode != "folder" {
            let label = l.file_path.clone();
            apply_text_field(&label, &mut l.content, &xform, &mut updated, &mut total);
        }
    }
    for rx in &mut doc.regex_scripts {
        let label = rx.file_path.clone();
        apply_text_field(&label, &mut rx.out_pattern, &xform, &mut updated, &mut total);
    }
    for p in &mut doc.prompts {
        let label = p.file_path.clone();
        apply_text_field(&label, &mut p.text, &xform, &mut updated, &mut total);
        if let Some(ref mut inner) = p.inner_format {
            apply_text_field(&label, inner, &xform, &mut updated, &mut total);
        }
    }
    for lua in &mut doc.lua_triggers {
        let label = lua.file_path.clone();
        apply_text_field(&label, &mut lua.content, &xform, &mut updated, &mut total);
    }

    (updated.into_iter().collect(), total)
}

fn rewrite_var_in_cbs_text(
    text: &str,
    old_name: &str,
    new_name: &str,
    scope: RenameScope,
) -> (String, usize) {
    if text.is_empty() {
        return (String::new(), 0);
    }
    let old_toggle = format!("toggle_{old_name}");
    let new_toggle = format!("toggle_{new_name}");
    let nodes = parse_cbs_cst(text);
    let mut var_spans = Vec::new();
    collect_cbs_var_spans(text, &nodes, &mut var_spans);

    let mut edits = Vec::new();
    for item in var_spans {
        match item.kind {
            CbsRefKind::ChatVar if scope.includes_chat() => {
                if item.name == old_name {
                    edits.push((item.span, new_name.to_string()));
                }
            }
            CbsRefKind::TempVar if scope.includes_temp() => {
                if item.name == old_name {
                    edits.push((item.span, new_name.to_string()));
                }
            }
            CbsRefKind::Toggle if scope.includes_toggle() => {
                if item.name == old_name {
                    edits.push((item.span, new_name.to_string()));
                }
            }
            CbsRefKind::GlobalVar if scope.includes_toggle() => {
                if item.name == old_name {
                    edits.push((item.span, new_name.to_string()));
                } else if item.name == old_toggle {
                    edits.push((item.span, new_toggle.clone()));
                }
            }
            _ => {}
        }
    }
    apply_span_edits(text, edits)
}

fn mask_cbs_comments_in_buf(nodes: &[CbsNode], buf: &mut [u8]) {
    for node in nodes {
        match node {
            CbsNode::Comment { span, .. } => {
                let end = span.end.min(buf.len());
                for b in &mut buf[span.start.min(end)..end] {
                    if *b != b'\n' {
                        *b = b' ';
                    }
                }
            }
            CbsNode::Block {
                header_segments,
                then_body,
                else_body,
                ..
            } => {
                for seg in header_segments {
                    mask_cbs_comments_in_buf(&seg.nodes, buf);
                }
                mask_cbs_comments_in_buf(then_body, buf);
                if let Some(eb) = else_body {
                    mask_cbs_comments_in_buf(eb, buf);
                }
            }
            CbsNode::Macro { segments, .. } => {
                for seg in segments {
                    mask_cbs_comments_in_buf(&seg.nodes, buf);
                }
            }
            CbsNode::Text { .. } | CbsNode::StrayCloser { .. } | CbsNode::StrayElse { .. } => {}
        }
    }
}

fn rewrite_onboarding_var_attr(text: &str, old_name: &str, new_name: &str) -> (String, usize) {
    if text.is_empty() || !text.to_ascii_lowercase().contains("risu-change-var-name") {
        return (text.to_string(), 0);
    }
    let mut buf = text.as_bytes().to_vec();
    if text.contains("{{") {
        let nodes = parse_cbs_cst(text);
        mask_cbs_comments_in_buf(&nodes, &mut buf);
    }
    let mut cursor = 0usize;
    while let Some(rel) = text[cursor..].find("<!--") {
        let start = cursor + rel;
        let end = text[start + 4..]
            .find("-->")
            .map(|c| start + 4 + c + 3)
            .unwrap_or(text.len());
        let end_clamped = end.min(buf.len());
        for b in &mut buf[start..end_clamped] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
        cursor = end;
    }
    let masked = String::from_utf8(buf).unwrap_or_else(|_| text.to_string());

    let mut edits = Vec::new();
    for cap in onboarding_var_name_attr_re().captures_iter(&masked) {
        let Some(val_m) = cap.get(1).or_else(|| cap.get(2)) else {
            continue;
        };
        let raw_val = val_m.as_str();
        if raw_val.trim() == old_name {
            let lead = raw_val.len() - raw_val.trim_start().len();
            let trail = raw_val.len() - raw_val.trim_end().len();
            let start = val_m.start() + lead;
            let end = val_m.end().saturating_sub(trail).max(start);
            edits.push((Span { start, end }, new_name.to_string()));
        }
    }
    apply_span_edits(text, edits)
}

fn rewrite_var_in_kv_file(raw: &str, old_name: &str, new_name: &str) -> (String, usize) {
    if raw.is_empty() {
        return (String::new(), 0);
    }
    let line_sep = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let mut count = 0usize;
    let mut lines = Vec::new();
    for raw_line in raw.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') && !trimmed.starts_with('=') {
            if let Some((k, rest)) = line.split_once('=') {
                if k.trim() == old_name {
                    count += 1;
                    lines.push(format!("{new_name}={rest}"));
                    continue;
                }
            }
        }
        lines.push(line.to_string());
    }
    let out = lines.join(line_sep);
    (out, count)
}

fn rewrite_var_in_conditions(conditions: &mut [Value], old_name: &str, new_name: &str) -> usize {
    let mut count = 0usize;
    for cond in conditions {
        let Some(obj) = cond.as_object_mut() else {
            continue;
        };
        let is_var_cond = obj
            .get("type")
            .and_then(|v| v.as_str())
            .map(|t| matches!(t.to_ascii_lowercase().as_str(), "var" | "value"))
            .unwrap_or(false);
        if is_var_cond && obj.get("var").and_then(|v| v.as_str()) == Some(old_name) {
            obj.insert("var".into(), Value::String(new_name.to_string()));
            count += 1;
        }
    }
    count
}

fn rewrite_var_in_trigger_scripts(
    triggers: &mut [Value],
    old_name: &str,
    new_name: &str,
    scope: RenameScope,
) -> usize {
    let mut count = 0usize;
    for trig in triggers {
        let Some(obj) = trig.as_object_mut() else {
            continue;
        };
        if scope.includes_chat() {
            if let Some(Value::Array(conds)) = obj.get_mut("conditions") {
                count += rewrite_var_in_conditions(conds, old_name, new_name);
            }
        }
        if let Some(Value::Array(effects)) = obj.get_mut("effect") {
            for eff in effects {
                let Some(eo) = eff.as_object_mut() else {
                    continue;
                };
                if scope.includes_chat() {
                    let etype = eo
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if matches!(etype.as_str(), "v2setvar" | "setvar")
                        && eo.get("var").and_then(|v| v.as_str()) == Some(old_name)
                    {
                        eo.insert("var".into(), Value::String(new_name.to_string()));
                        count += 1;
                    }
                }
                if let Some(Value::String(val_s)) = eo.get("value") {
                    if val_s.contains("{{") {
                        let (next, n) = rewrite_var_in_cbs_text(val_s, old_name, new_name, scope);
                        if n > 0 && next != *val_s {
                            eo.insert("value".into(), Value::String(next));
                            count += n;
                        }
                    }
                }
            }
        }
    }
    count
}

pub fn rename_variable_in_doc(
    doc: &mut WorkspaceDocument,
    old_name: &str,
    new_name: &str,
) -> Result<VarRenameReport> {
    rename_variable_in_doc_scoped(doc, old_name, new_name, RenameScope::All)
}

pub fn rename_variable_in_doc_scoped(
    doc: &mut WorkspaceDocument,
    old_name: &str,
    new_name: &str,
    scope: RenameScope,
) -> Result<VarRenameReport> {
    let old_trimmed = old_name.trim();
    let new_trimmed = new_name.trim();
    if old_trimmed.is_empty() || new_trimmed.is_empty() {
        return Err(UifumiError::Format(
            "변수 이름은 비워 둘 수 없습니다.".into(),
        ));
    }
    if old_trimmed == new_trimmed {
        return Err(UifumiError::Format(
            "기존 변수 이름과 새 변수 이름이 같습니다.".into(),
        ));
    }
    if new_trimmed.contains(char::is_whitespace) || new_trimmed.contains("::") {
        return Err(UifumiError::Format(
            "새 변수 이름에는 공백이나 '::'를 포함할 수 없습니다.".into(),
        ));
    }

    // Pre-validate Lua ASTs up front so invalid Lua never performs a partial rename or regex corruption.
    let mut lua_replacements: Vec<(usize, String, usize)> = Vec::new();
    if scope.includes_chat() || scope.includes_toggle() {
        for (idx, lua) in doc.lua_triggers.iter().enumerate() {
            if lua.content.trim().is_empty() {
                continue;
            }
            match try_rename_lua_var_scoped(
                &lua.content,
                old_trimmed,
                new_trimmed,
                scope.includes_chat(),
                scope.includes_toggle(),
            ) {
                Ok((next, n)) if n > 0 && next != lua.content => {
                    lua_replacements.push((idx, next, n));
                }
                Ok(_) => {}
                Err(errs) => {
                    let first = &errs[0];
                    return Err(UifumiError::Format(format!(
                        "'{}' ({}행 {}열)에 Lua 문법 오류가 있어 안전한 AST 변수 이름 변경을 중단했습니다: {}",
                        lua.file_path, first.line, first.column, first.message
                    )));
                }
            }
        }
    }

    let mut updated = BTreeSet::new();
    let mut total = 0usize;
    let (desc_label, first_label) = root_doc_labels(doc.kind);

    let cbs_fn = |s: &str| rewrite_var_in_cbs_text(s, old_trimmed, new_trimmed, scope);
    let kv_fn = |s: &str| rewrite_var_in_kv_file(s, old_trimmed, new_trimmed);

    if scope.includes_chat() {
        apply_text_field("variables.txt", &mut doc.variables, &kv_fn, &mut updated, &mut total);
    }
    if scope.includes_toggle() {
        apply_text_field("toggles.txt", &mut doc.toggles, &kv_fn, &mut updated, &mut total);
    }
    apply_text_field(desc_label, &mut doc.description, &cbs_fn, &mut updated, &mut total);
    apply_text_field(first_label, &mut doc.first_message, &cbs_fn, &mut updated, &mut total);
    apply_text_field("scenario.md", &mut doc.scenario, &cbs_fn, &mut updated, &mut total);
    apply_text_field("personality.md", &mut doc.personality, &cbs_fn, &mut updated, &mut total);
    apply_text_field("global-note.md", &mut doc.global_note, &cbs_fn, &mut updated, &mut total);
    apply_text_field("creator-notes.md", &mut doc.creator_notes, &cbs_fn, &mut updated, &mut total);
    apply_text_field("example-message.md", &mut doc.example_message, &cbs_fn, &mut updated, &mut total);
    apply_text_field(
        "styles/background.html",
        &mut doc.background_html,
        &cbs_fn,
        &mut updated,
        &mut total,
    );

    if let Some(ref mut ob) = doc.onboarding {
        if scope.includes_chat() {
            let mut config_hits = 0usize;
            for q in &mut ob.questions {
                if q.var_name.trim() == old_trimmed {
                    q.var_name = new_trimmed.to_string();
                    config_hits += 1;
                }
            }
            if config_hits > 0 {
                total += config_hits;
                updated.insert("onboarding/config.yaml".into());
            }
        }
        let ob_html_fn = |s: &str| {
            let (after_cbs, cbs_n) = rewrite_var_in_cbs_text(s, old_trimmed, new_trimmed, scope);
            if scope.includes_chat() {
                let (after_attr, attr_n) =
                    rewrite_onboarding_var_attr(&after_cbs, old_trimmed, new_trimmed);
                (after_attr, cbs_n + attr_n)
            } else {
                (after_cbs, cbs_n)
            }
        };
        apply_text_field(
            "onboarding/index.html",
            &mut ob.html,
            &ob_html_fn,
            &mut updated,
            &mut total,
        );
        apply_text_field(
            "onboarding/floating-button.html",
            &mut ob.floating_button_html,
            &ob_html_fn,
            &mut updated,
            &mut total,
        );
    }

    for g in &mut doc.greetings {
        let label = g.file_path.clone();
        apply_text_field(&label, &mut g.content, &cbs_fn, &mut updated, &mut total);
    }
    for l in &mut doc.lorebook {
        if l.mode != "folder" {
            let label = l.file_path.clone();
            apply_text_field(&label, &mut l.content, &cbs_fn, &mut updated, &mut total);
        }
    }
    for rx in &mut doc.regex_scripts {
        let label = rx.file_path.clone();
        apply_text_field(&label, &mut rx.in_pattern, &cbs_fn, &mut updated, &mut total);
        apply_text_field(&label, &mut rx.out_pattern, &cbs_fn, &mut updated, &mut total);
    }
    for p in &mut doc.prompts {
        let label = p.file_path.clone();
        apply_text_field(&label, &mut p.text, &cbs_fn, &mut updated, &mut total);
        if let Some(ref mut inner) = p.inner_format {
            apply_text_field(&label, inner, &cbs_fn, &mut updated, &mut total);
        }
    }
    for (idx, next_code, n) in lua_replacements {
        let lua = &mut doc.lua_triggers[idx];
        lua.content = next_code;
        total += n;
        updated.insert(lua.file_path.clone());
    }
    if scope.includes_chat() {
        for lua in &mut doc.lua_triggers {
            let cond_hits = rewrite_var_in_conditions(&mut lua.conditions, old_trimmed, new_trimmed);
            if cond_hits > 0 {
                total += cond_hits;
                updated.insert("scripts/lua/_order.yaml".into());
            }
        }
    }

    let trig_hits =
        rewrite_var_in_trigger_scripts(&mut doc.trigger_scripts, old_trimmed, new_trimmed, scope);
    if trig_hits > 0 {
        total += trig_hits;
        updated.insert("scripts/triggers.json".into());
    }

    Ok(VarRenameReport {
        old_name: old_trimmed.to_string(),
        new_name: new_trimmed.to_string(),
        updated_files: updated.into_iter().collect(),
        occurrences: total,
    })
}

pub fn rename_workspace_variable(
    workspace_dir: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<VarRenameReport> {
    rename_workspace_variable_scoped(workspace_dir, old_name, new_name, RenameScope::All)
}

pub fn rename_workspace_variable_scoped(
    workspace_dir: &Path,
    old_name: &str,
    new_name: &str,
    scope: RenameScope,
) -> Result<VarRenameReport> {
    let mut edit = WorkspaceEdit::load(workspace_dir)?;
    let report = rename_variable_in_doc_scoped(&mut edit.document, old_name, new_name, scope)?;
    if report.occurrences > 0 {
        edit.save(workspace_dir)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{
        init_workspace, load_workspace, save_workspace, ArtifactKind, LuaTriggerItem, RegexItem,
    };
    use serde_json::json;

    #[test]
    fn renames_variable_across_variables_toggles_cbs_regex_triggers_and_lua() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "RefBot").unwrap();

        let mut doc = load_workspace(dir).unwrap();
        doc.variables = "hp=100\nmp=50\n".into();
        doc.toggles = "hp=체력바=toggle\n".into();
        doc.first_message =
            "{{// {{getvar::hp}} }}HP={{getvar::hp}} / Calc={{calc::$hp + 10}} / {{#when::hp::vis::100}}Full{{/when}} / {{#when::hp::tis::1}}T{{/when}} / {{#when::toggle::hp}}G{{/when}} / {{getglobalvar::toggle_hp}}"
                .into();
        doc.creator_notes = "Note {{getvar::hp}}".into();
        doc.regex_scripts.push(RegexItem {
            id: "r1".into(),
            comment: "hud".into(),
            regex_type: "editdisplay".into(),
            in_pattern: "STATUS".into(),
            out_pattern: "<div>{{getvar::hp}}</div>".into(),
            ..Default::default()
        });
        doc.lua_triggers.push(LuaTriggerItem {
            id: "l1".into(),
            trigger_id: "l1".into(),
            name: "combat".into(),
            event: "output".into(),
            conditions: vec![json!({ "type": "var", "var": "hp", "operator": ">", "value": "0" })],
            content: "-- comment: getChatVar(id, 'hp')\nlocal v = getChatVar(id, 'hp')\nlocal t = getGlobalVar(id, 'toggle_hp')\nsetChatVar(id, \"hp\", 80)\n".into(),
            ..Default::default()
        });
        doc.trigger_scripts.push(json!({
            "comment": "reset",
            "type": "start",
            "conditions": [{ "type": "var", "var": "hp", "operator": "=", "value": "0" }],
            "effect": [{ "type": "v2SetVar", "var": "hp", "operator": "=", "value": "100" }]
        }));
        save_workspace(dir, &doc).unwrap();

        let report = rename_workspace_variable(dir, "hp", "health").unwrap();
        assert_eq!(report.occurrences, 16, "report: {report:?}");
        assert!(report.updated_files.contains(&"variables.txt".to_string()));
        assert!(report.updated_files.contains(&"toggles.txt".to_string()));
        assert!(report.updated_files.contains(&"creator-notes.md".to_string()));
        assert!(report
            .updated_files
            .contains(&"scripts/triggers.json".to_string()));
        assert!(report
            .updated_files
            .contains(&"scripts/lua/_order.yaml".to_string()));

        let after = load_workspace(dir).unwrap();
        assert!(after.variables.contains("health=100"));
        assert!(after.toggles.contains("health=체력바=toggle"));
        assert!(after.first_message.contains("{{// {{getvar::hp}} }}"));
        assert!(after.first_message.contains("{{getvar::health}}"));
        assert!(after.first_message.contains("$health + 10"));
        assert!(after.first_message.contains("{{#when::health::vis::100}}"));
        assert!(after.first_message.contains("{{#when::health::tis::1}}"));
        assert!(after.first_message.contains("{{#when::toggle::health}}"));
        assert!(after.first_message.contains("{{getglobalvar::toggle_health}}"));
        assert!(after.creator_notes.contains("{{getvar::health}}"));
        assert!(after.regex_scripts[0]
            .out_pattern
            .contains("{{getvar::health}}"));
        assert!(after.lua_triggers[0]
            .content
            .contains("-- comment: getChatVar(id, 'hp')"));
        assert!(after.lua_triggers[0]
            .content
            .contains("getChatVar(id, 'health')"));
        assert!(after.lua_triggers[0]
            .content
            .contains("getGlobalVar(id, 'toggle_health')"));
        assert!(after.lua_triggers[0]
            .content
            .contains("setChatVar(id, \"health\", 80)"));
        assert_eq!(after.lua_triggers[0].conditions[0]["var"], "health");
        assert_eq!(after.trigger_scripts[0]["conditions"][0]["var"], "health");
        assert_eq!(after.trigger_scripts[0]["effect"][0]["var"], "health");
    }

    #[test]
    fn scoped_rename_separates_chat_vs_toggle_and_rejects_invalid_lua_without_regex_corruption() {
        let mut doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            variables: "mode=story\r\n".into(),
            toggles: "mode=모드=select=A,B\r\n".into(),
            first_message: "{{getvar::mode}} / {{gettempvar::mode}} / {{#when::toggle::mode}}T{{/when}} / {{getglobalvar::toggle_mode}}".into(),
            lua_triggers: vec![LuaTriggerItem {
                file_path: "scripts/lua/main.lua".into(),
                content: "local a = getChatVar(id, 'mode')\nlocal b = getGlobalVar(id, 'toggle_mode')\n".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let rep = rename_variable_in_doc_scoped(&mut doc, "mode", "game_mode", RenameScope::Chat)
            .unwrap();
        assert_eq!(rep.occurrences, 3);
        assert_eq!(doc.variables, "game_mode=story\r\n");
        assert_eq!(doc.toggles, "mode=모드=select=A,B\r\n");
        assert!(doc.first_message.contains("{{getvar::game_mode}}"));
        assert!(doc.first_message.contains("{{gettempvar::mode}}"));
        assert!(doc.first_message.contains("{{#when::toggle::mode}}"));
        assert!(doc.lua_triggers[0].content.contains("getChatVar(id, 'game_mode')"));
        assert!(doc.lua_triggers[0].content.contains("getGlobalVar(id, 'toggle_mode')"));

        doc.lua_triggers[0].content = "local broken = (\ngetChatVar(id, 'game_mode')".into();
        let err = rename_variable_in_doc(&mut doc, "game_mode", "next_mode").unwrap_err();
        assert!(err.to_string().contains("Lua 문법 오류"));
    }

    #[test]
    fn single_pass_asset_ref_replacement_handles_all_risu_asset_macros() {
        let text = "{{img::a}} {{bg::a}} {{emotion::a}} <img src=\"b.png\"> url(embeded://assets/other/a.png)";
        let reps = vec![
            AssetRefReplacement {
                old_stem: "a".into(),
                new_stem: "alpha".into(),
                old_filename: "a.png".into(),
                new_filename: "alpha.webp".into(),
                old_rel: "assets/other/a.png".into(),
                new_rel: "assets/other/alpha.webp".into(),
            },
            AssetRefReplacement {
                old_stem: "b".into(),
                new_stem: "b".into(),
                old_filename: "b.png".into(),
                new_filename: "b.webp".into(),
                old_rel: "assets/other/b.png".into(),
                new_rel: "assets/other/b.webp".into(),
            },
        ];
        let (out, count) = replace_asset_refs_in_text(text, &reps);
        assert_eq!(count, 5);
        assert_eq!(
            out,
            "{{img::alpha}} {{bg::alpha}} {{emotion::alpha}} <img src=\"b.webp\"> url(embeded://assets/other/alpha.webp)"
        );
    }

    #[test]
    fn renames_variables_and_assets_across_character_onboarding() {
        use crate::workspace::{CharacterOnboarding, OnboardingQuestion};

        let mut doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "Class={{getvar::hero_class}}".into(),
            onboarding: Some(CharacterOnboarding {
                enabled: true,
                mode: "form".into(),
                questions: vec![OnboardingQuestion {
                    id: "q1".into(),
                    title: "Class".into(),
                    question_type: "single".into(),
                    var_name: "hero_class".into(),
                    ..Default::default()
                }],
                html: concat!(
                    "<!-- <button risu-change-var-name=\"hero_class\">ignored</button> -->",
                    "{{// {{getvar::hero_class}} }}",
                    "<button risu-change-var-name=\"hero_class\" risu-change-var-value=\"knight\">",
                    "{{getvar::hero_class}} {{getglobalvar::toggle_hero_class}}",
                    "<img src=\"hero.png\"> {{img::hero}} url(embeded://assets/other/hero.png)",
                    "</button>"
                )
                .into(),
                floating_button: true,
                floating_button_html:
                    "<button data-cur=\"{{getvar::hero_class}}\">{{img::hero}} <img src=\"hero.png\"></button>"
                        .into(),
                ..Default::default()
            }),
            ..Default::default()
        };

        // Toggle-only scope must not touch question var_name or risu-change-var-name.
        let toggle_rep = rename_variable_in_doc_scoped(
            &mut doc,
            "hero_class",
            "hero_toggle",
            RenameScope::Toggle,
        )
        .unwrap();
        assert_eq!(toggle_rep.occurrences, 1);
        assert_eq!(
            doc.onboarding.as_ref().unwrap().questions[0].var_name,
            "hero_class"
        );
        assert!(doc
            .onboarding
            .as_ref()
            .unwrap()
            .html
            .contains("{{getglobalvar::toggle_hero_toggle}}"));

        // Chat scope renames question var_name, risu-change-var-name, and CBS refs in both HTML files.
        let chat_rep = rename_variable_in_doc_scoped(
            &mut doc,
            "hero_class",
            "player_class",
            RenameScope::Chat,
        )
        .unwrap();
        assert_eq!(chat_rep.occurrences, 5, "chat_rep={chat_rep:?}");
        assert!(chat_rep
            .updated_files
            .contains(&"onboarding/config.yaml".to_string()));
        assert!(chat_rep
            .updated_files
            .contains(&"onboarding/index.html".to_string()));
        assert!(chat_rep
            .updated_files
            .contains(&"onboarding/floating-button.html".to_string()));

        let ob = doc.onboarding.as_ref().unwrap();
        assert_eq!(ob.questions[0].var_name, "player_class");
        assert!(ob
            .html
            .contains("<!-- <button risu-change-var-name=\"hero_class\">ignored</button> -->"));
        assert!(ob.html.contains("{{// {{getvar::hero_class}} }}"));
        assert!(ob.html.contains("risu-change-var-name=\"player_class\""));
        assert!(ob.html.contains("{{getvar::player_class}}"));
        assert!(ob
            .floating_button_html
            .contains("data-cur=\"{{getvar::player_class}}\""));

        // Asset rewrite updates both onboarding HTML files.
        let (asset_files, asset_count) = rewrite_asset_refs_in_doc(
            &mut doc,
            &[AssetRefReplacement {
                old_stem: "hero".into(),
                new_stem: "knight".into(),
                old_filename: "hero.png".into(),
                new_filename: "knight.webp".into(),
                old_rel: "assets/other/hero.png".into(),
                new_rel: "assets/other/knight.webp".into(),
            }],
        );
        assert_eq!(asset_count, 5);
        assert!(asset_files.contains(&"onboarding/index.html".to_string()));
        assert!(asset_files.contains(&"onboarding/floating-button.html".to_string()));
        let ob = doc.onboarding.as_ref().unwrap();
        assert!(ob.html.contains("<img src=\"knight.webp\">"));
        assert!(ob.html.contains("{{img::knight}}"));
        assert!(ob.html.contains("url(embeded://assets/other/knight.webp)"));
        assert!(ob.floating_button_html.contains("{{img::knight}}"));
        assert!(ob.floating_button_html.contains("<img src=\"knight.webp\">"));
    }
}
