use crate::{
    cbs::{
        find_calc_dollar_vars, normalize_fn, parse_cbs_cst, segment_is_plain_ident,
        trimmed_subspan, CbsNode, MacroSegment, Span,
    },
    lua_analysis::rename_lua_var,
    workspace::{load_workspace, save_workspace, WorkspaceDocument},
    Result, UifumiError,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path, sync::OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetRenameReport {
    pub path: String,
    pub updated_files: Vec<String>,
    pub occurrences: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

fn match_asset_target(target: &str, rep: &AssetRefReplacement) -> Option<String> {
    if target == rep.old_stem && rep.old_stem != rep.new_stem {
        Some(rep.new_stem.clone())
    } else if target == rep.old_filename && rep.old_filename != rep.new_filename {
        Some(rep.new_filename.clone())
    } else if target == rep.old_rel && rep.old_rel != rep.new_rel {
        Some(rep.new_rel.clone())
    } else if target == format!("embeded://{}", rep.old_rel) && rep.old_rel != rep.new_rel {
        Some(format!("embeded://{}", rep.new_rel))
    } else {
        None
    }
}

fn collect_cbs_asset_edits(
    text: &str,
    nodes: &[CbsNode],
    rep: &AssetRefReplacement,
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
                    collect_cbs_asset_edits(text, &seg.nodes, rep, edits);
                }
                collect_cbs_asset_edits(text, then_body, rep, edits);
                if let Some(eb) = else_body {
                    collect_cbs_asset_edits(text, eb, rep, edits);
                }
            }
            CbsNode::Macro {
                segments, closed, ..
            } => {
                if *closed && segments.len() >= 2 {
                    let func = normalize_fn(segments[0].span.slice(text));
                    if matches!(func.as_str(), "raw" | "img" | "image" | "asset")
                        && segment_is_plain_ident(&segments[1])
                    {
                        let target_sp = trimmed_subspan(text, segments[1].span);
                        if let Some(next_val) = match_asset_target(target_sp.slice(text), rep) {
                            edits.push((target_sp, next_val));
                            continue;
                        }
                    }
                }
                for seg in segments {
                    collect_cbs_asset_edits(text, &seg.nodes, rep, edits);
                }
            }
        }
    }
}

fn replace_asset_refs_in_text(text: &str, reps: &[AssetRefReplacement]) -> (String, usize) {
    if text.is_empty() || reps.is_empty() {
        return (text.to_string(), 0);
    }
    let mut current = text.to_string();
    let mut count = 0usize;

    for rep in reps {
        let cst = parse_cbs_cst(&current);
        let mut cbs_edits = Vec::new();
        collect_cbs_asset_edits(&current, &cst, rep, &mut cbs_edits);
        if !cbs_edits.is_empty() {
            let (next_cbs, n) = apply_span_edits(&current, cbs_edits);
            current = next_cbs;
            count += n;
        }

        let mut next_img = String::with_capacity(current.len());
        let mut last_img = 0usize;
        for cap in img_src_re().captures_iter(&current) {
            let m = cap.get(0).unwrap();
            let before = &cap[1];
            let src = cap[2].trim();
            let after = &cap[3];
            next_img.push_str(&current[last_img..m.start()]);
            if let Some(next_src) = match_asset_target(src, rep) {
                next_img.push_str(&format!("{before}{next_src}{after}"));
                count += 1;
            } else {
                next_img.push_str(m.as_str());
            }
            last_img = m.end();
        }
        next_img.push_str(&current[last_img..]);
        current = next_img;

        let old_embed = format!("embeded://{}", rep.old_rel);
        let new_embed = format!("embeded://{}", rep.new_rel);
        if old_embed != new_embed && current.contains(&old_embed) {
            let matches = current.matches(&old_embed).count();
            current = current.replace(&old_embed, &new_embed);
            count += matches;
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
    let mut doc = load_workspace(workspace_dir)?;
    let (updated_files, total) = rewrite_asset_refs_in_doc(&mut doc, reps);
    if total > 0 {
        save_workspace(workspace_dir, &doc)?;
    }
    Ok((updated_files, total))
}

fn apply_text_field(
    label: &str,
    field: &mut String,
    f: &dyn Fn(&str) -> (String, usize),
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

    apply_text_field("description.md", &mut doc.description, &xform, &mut updated, &mut total);
    apply_text_field("first-message.md", &mut doc.first_message, &xform, &mut updated, &mut total);
    apply_text_field("global-note.md", &mut doc.global_note, &xform, &mut updated, &mut total);
    apply_text_field("creator-notes.md", &mut doc.creator_notes, &xform, &mut updated, &mut total);
    apply_text_field("example-message.md", &mut doc.example_message, &xform, &mut updated, &mut total);
    apply_text_field("styles/background.html", &mut doc.background_html, &xform, &mut updated, &mut total);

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

fn collect_when_var_edits(
    text: &str,
    segments: &[MacroSegment],
    old_name: &str,
    new_name: &str,
    edits: &mut Vec<(Span, String)>,
) {
    if segments.len() < 2 {
        return;
    }
    let cond_segs = &segments[1..];
    let mut idx = 0usize;
    while idx < cond_segs.len() {
        let tok = cond_segs[idx].span.slice(text).trim();
        if tok.eq_ignore_ascii_case("var") && idx + 1 < cond_segs.len() {
            let name_seg = &cond_segs[idx + 1];
            let name_sp = trimmed_subspan(text, name_seg.span);
            if segment_is_plain_ident(name_seg) && name_sp.slice(text) == old_name {
                edits.push((name_sp, new_name.to_string()));
            }
            idx += 2;
            continue;
        }
        if idx + 2 < cond_segs.len() {
            let op = cond_segs[idx + 1].span.slice(text).trim();
            if op.eq_ignore_ascii_case("vis") || op.eq_ignore_ascii_case("visnot") {
                let lhs_seg = &cond_segs[idx];
                let lhs_sp = trimmed_subspan(text, lhs_seg.span);
                if segment_is_plain_ident(lhs_seg) && lhs_sp.slice(text) == old_name {
                    edits.push((lhs_sp, new_name.to_string()));
                }
                idx += 3;
                continue;
            }
        }
        idx += 1;
    }
}

fn collect_cbs_var_edits(
    text: &str,
    nodes: &[CbsNode],
    old_name: &str,
    new_name: &str,
    edits: &mut Vec<(Span, String)>,
) {
    for node in nodes {
        match node {
            CbsNode::Text { .. }
            | CbsNode::Comment { .. }
            | CbsNode::StrayCloser { .. }
            | CbsNode::StrayElse { .. } => {}
            CbsNode::Block {
                kind,
                header_segments,
                then_body,
                else_body,
                ..
            } => {
                if matches!(kind.as_str(), "when" | "if") {
                    collect_when_var_edits(text, header_segments, old_name, new_name, edits);
                }
                for seg in header_segments {
                    collect_cbs_var_edits(text, &seg.nodes, old_name, new_name, edits);
                }
                collect_cbs_var_edits(text, then_body, old_name, new_name, edits);
                if let Some(eb) = else_body {
                    collect_cbs_var_edits(text, eb, old_name, new_name, edits);
                }
            }
            CbsNode::Macro {
                segments, closed, ..
            } => {
                if !closed {
                    continue;
                }
                if segments.len() >= 2 {
                    let func = normalize_fn(segments[0].span.slice(text));
                    if func == "calc" {
                        for seg in &segments[1..] {
                            for sub in &seg.nodes {
                                if let CbsNode::Text { span: tsp } = sub {
                                    for (vname, vsp) in find_calc_dollar_vars(text, *tsp) {
                                        if vname == old_name {
                                            edits.push((vsp, new_name.to_string()));
                                        }
                                    }
                                }
                            }
                        }
                    } else if matches!(
                        func.as_str(),
                        "getvar"
                            | "var"
                            | "setvar"
                            | "setdefaultvar"
                            | "addvar"
                            | "gettempvar"
                            | "tempvar"
                            | "settempvar"
                    ) && segment_is_plain_ident(&segments[1])
                    {
                        let arg_sp = trimmed_subspan(text, segments[1].span);
                        if arg_sp.slice(text) == old_name {
                            edits.push((arg_sp, new_name.to_string()));
                        }
                    }
                }
                for seg in segments {
                    collect_cbs_var_edits(text, &seg.nodes, old_name, new_name, edits);
                }
            }
        }
    }
}

fn rewrite_var_in_cbs_text(text: &str, old_name: &str, new_name: &str) -> (String, usize) {
    if text.is_empty() {
        return (String::new(), 0);
    }
    let nodes = parse_cbs_cst(text);
    let mut edits = Vec::new();
    collect_cbs_var_edits(text, &nodes, old_name, new_name, &mut edits);
    apply_span_edits(text, edits)
}

fn rewrite_var_in_kv_file(raw: &str, old_name: &str, new_name: &str) -> (String, usize) {
    if raw.is_empty() {
        return (String::new(), 0);
    }
    let mut count = 0usize;
    let mut lines = Vec::new();
    for line in raw.lines() {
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
    let mut out = lines.join("\n");
    if raw.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    (out, count)
}

pub fn rename_workspace_variable(
    workspace_dir: &Path,
    old_name: &str,
    new_name: &str,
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

    let mut doc = load_workspace(workspace_dir)?;
    let mut updated = BTreeSet::new();
    let mut total = 0usize;

    let cbs_fn = |s: &str| rewrite_var_in_cbs_text(s, old_trimmed, new_trimmed);
    let lua_fn = |s: &str| rename_lua_var(s, old_trimmed, new_trimmed);
    let kv_fn = |s: &str| rewrite_var_in_kv_file(s, old_trimmed, new_trimmed);

    apply_text_field("variables.txt", &mut doc.variables, &kv_fn, &mut updated, &mut total);
    apply_text_field("toggles.txt", &mut doc.toggles, &kv_fn, &mut updated, &mut total);
    apply_text_field("description.md", &mut doc.description, &cbs_fn, &mut updated, &mut total);
    apply_text_field("first-message.md", &mut doc.first_message, &cbs_fn, &mut updated, &mut total);
    apply_text_field("global-note.md", &mut doc.global_note, &cbs_fn, &mut updated, &mut total);
    apply_text_field("styles/background.html", &mut doc.background_html, &cbs_fn, &mut updated, &mut total);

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
        apply_text_field(&label, &mut rx.out_pattern, &cbs_fn, &mut updated, &mut total);
    }
    for p in &mut doc.prompts {
        let label = p.file_path.clone();
        apply_text_field(&label, &mut p.text, &cbs_fn, &mut updated, &mut total);
        if let Some(ref mut inner) = p.inner_format {
            apply_text_field(&label, inner, &cbs_fn, &mut updated, &mut total);
        }
    }
    for lua in &mut doc.lua_triggers {
        let label = lua.file_path.clone();
        apply_text_field(&label, &mut lua.content, &lua_fn, &mut updated, &mut total);
    }

    if total > 0 {
        save_workspace(workspace_dir, &doc)?;
    }

    Ok(VarRenameReport {
        old_name: old_trimmed.to_string(),
        new_name: new_trimmed.to_string(),
        updated_files: updated.into_iter().collect(),
        occurrences: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{init_workspace, ArtifactKind, LuaTriggerItem, RegexItem};
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn renames_variable_across_variables_cbs_regex_and_lua_while_skipping_comments() {
        let dir = std::env::temp_dir().join(format!("uifumi_var_rename_{}", Uuid::new_v4()));
        init_workspace(&dir, ArtifactKind::Charx, "RefBot").unwrap();

        let mut doc = load_workspace(&dir).unwrap();
        doc.variables = "hp=100\nmp=50\n".into();
        doc.first_message =
            "{{// {{getvar::hp}} }}HP={{getvar::hp}} / Calc={{calc::$hp + 10}} / {{#when::hp::vis::100}}Full{{/when}}"
                .into();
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
            content: "-- comment: getChatVar(id, 'hp')\nlocal v = getChatVar(id, 'hp')\nsetChatVar(id, \"hp\", 80)\n".into(),
            ..Default::default()
        });
        save_workspace(&dir, &doc).unwrap();

        let report = rename_workspace_variable(&dir, "hp", "health").unwrap();
        assert_eq!(report.occurrences, 7, "report: {report:?}");
        assert!(report.updated_files.contains(&"variables.txt".to_string()));
        assert!(report
            .updated_files
            .contains(&"first-message.md".to_string()));

        let after = load_workspace(&dir).unwrap();
        assert!(after.variables.contains("health=100"));
        assert!(!after.variables.contains("hp=100"));
        assert!(after.first_message.contains("{{// {{getvar::hp}} }}"));
        assert!(after.first_message.contains("{{getvar::health}}"));
        assert!(after.first_message.contains("$health + 10"));
        assert!(after.first_message.contains("{{#when::health::vis::100}}"));
        assert!(after.regex_scripts[0].out_pattern.contains("{{getvar::health}}"));
        assert!(after.lua_triggers[0]
            .content
            .contains("-- comment: getChatVar(id, 'hp')"));
        assert!(after.lua_triggers[0]
            .content
            .contains("getChatVar(id, 'health')"));
        assert!(after.lua_triggers[0]
            .content
            .contains("setChatVar(id, \"health\", 80)"));

        let _ = fs::remove_dir_all(&dir);
    }
}
