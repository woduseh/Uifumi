use super::{
    estimate_tokens, lore::PromptLore, turn::TurnCbs, CompiledPromptMessage, SimulatedPromptBlock,
};
use crate::workspace::{ArtifactKind, PromptBlockItem, WorkspaceDocument};
use std::collections::BTreeMap;

// An empty selection still uses the block compiler. Only a preset with
// no blocks at all falls back to formattingOrder or the card layout.
pub(super) fn selected_blocks<'a>(
    doc: &'a WorkspaceDocument,
    filter: Option<&str>,
) -> Option<Vec<&'a PromptBlockItem>> {
    if doc.kind != ArtifactKind::Risup || doc.prompts.is_empty() {
        return None;
    }
    let f = filter.unwrap_or("").trim();
    Some(
        doc.prompts
            .iter()
            .filter(|p| {
                f.is_empty()
                    || p.id == f
                    || p.file_path.ends_with(f)
                    || p.name.as_deref() == Some(f)
            })
            .collect(),
    )
}

pub(super) fn block_source(p: &PromptBlockItem) -> Option<&str> {
    if p.text.is_empty() {
        p.inner_format.as_deref().filter(|s| !s.is_empty())
    } else {
        Some(&p.text)
    }
}

fn block_role<'a>(p: &'a PromptBlockItem, kind: &str) -> Option<&'a str> {
    match kind {
        "persona" | "description" | "authornote" | "memory" | "lorebook" | "posteverything" => {
            p.role2.as_deref().or(p.role.as_deref())
        }
        _ => p.role.as_deref(),
    }
}

fn global_note_source(p: &PromptBlockItem, kind: &str, doc: &WorkspaceDocument) -> Option<String> {
    (matches!(kind, "plain" | "jailbreak" | "cot")
        && p.type2.as_deref() == Some("globalNote")
        && !doc.global_note.is_empty())
    .then(|| doc.global_note.replace("{{original}}", &p.text))
}

pub(super) fn render_text(
    cbs: &mut TurnCbs<'_>,
    before_text: &str,
    after_lua: &str,
) -> (String, Vec<SimulatedPromptBlock>) {
    let input = cbs.input;
    let Some(blocks) = input
        .blocks
        .as_ref()
        .filter(|_| input.req.input_text.is_none() && after_lua == before_text)
    else {
        return (cbs.eval(after_lua), Vec::new());
    };

    let mut preview = Vec::with_capacity(blocks.len());
    for p in blocks {
        let kind = p.block_type.to_ascii_lowercase();
        let (active, rendered_text) = if kind == "cache" {
            (false, String::new())
        } else {
            let note = global_note_source(p, &kind, input.doc);
            let source = note.as_deref().or_else(|| block_source(p)).or_else(|| {
                p.default_text
                    .as_deref()
                    .filter(|s| kind == "authornote" && !s.is_empty())
            });
            if let Some(src) = source {
                let rendered = cbs.eval(src);
                (!rendered.trim().is_empty(), rendered)
            } else {
                (true, String::new())
            }
        };
        preview.push(SimulatedPromptBlock {
            id: p.id.clone(),
            file_path: p.file_path.clone(),
            block_type: p.block_type.clone(),
            role: block_role(p, &kind).map(str::to_string),
            name: p.name.clone(),
            active,
            estimated_tokens: if active {
                estimate_tokens(&rendered_text)
            } else {
                0
            },
            rendered_text,
        });
    }
    let text = preview
        .iter()
        .filter(|p| p.active && !p.rendered_text.is_empty())
        .map(|p| p.rendered_text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    (text, preview)
}

pub(super) fn normalize_prompt_role(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "user" => "user",
        "assistant" | "char" | "bot" | "model" => "assistant",
        _ => "system",
    }
}

fn parse_example_messages(raw: &str, char_name: &str, user_name: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut active_idx: Option<usize> = None;
    let char_prefix = (!char_name.is_empty()).then(|| format!("{}:", char_name.to_lowercase()));
    let user_prefix = (!user_name.is_empty()).then(|| format!("{}:", user_name.to_lowercase()));

    for line in raw.split('\n') {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("<start>") {
            out.push(("system".into(), "[Start a new chat]".into()));
            active_idx = None;
            continue;
        }
        let lower = trimmed.to_lowercase();
        let matched = if lower.starts_with("{{char}}:") {
            Some(("assistant", "{{char}}:".len()))
        } else if lower.starts_with("<bot>:") {
            Some(("assistant", "<bot>:".len()))
        } else if char_prefix.as_deref().is_some_and(|p| lower.starts_with(p)) {
            Some(("assistant", char_name.len() + 1))
        } else if lower.starts_with("{{user}}:") {
            Some(("user", "{{user}}:".len()))
        } else if lower.starts_with("<user>:") {
            Some(("user", "<user>:".len()))
        } else if user_prefix.as_deref().is_some_and(|p| lower.starts_with(p)) {
            Some(("user", user_name.len() + 1))
        } else {
            None
        };

        if let Some((role, prefix_len)) = matched {
            let body = trimmed
                .get(prefix_len..)
                .unwrap_or("")
                .trim_start()
                .to_string();
            out.push((role.into(), body));
            active_idx = Some(out.len() - 1);
        } else if let Some(idx) = active_idx {
            out[idx].1.push('\n');
            out[idx].1.push_str(trimmed);
        }
    }
    out
}

fn match_thought_block(data: &str, open_idx: usize) -> Option<usize> {
    const OPEN: &str = "<Thoughts>";
    const CLOSE: &str = "</Thoughts>";
    let mut depth = 1usize;
    let mut cursor = open_idx + OPEN.len();
    while cursor < data.len() {
        let next_open = data[cursor..].find(OPEN).map(|r| cursor + r);
        let next_close = data[cursor..].find(CLOSE).map(|r| cursor + r);
        let Some(close_idx) = next_close else {
            break;
        };
        if let Some(oi) = next_open {
            if oi < close_idx {
                depth += 1;
                cursor = oi + OPEN.len();
                continue;
            }
        }
        depth -= 1;
        cursor = close_idx + CLOSE.len();
        if depth == 0 {
            return Some(cursor);
        }
    }
    data[open_idx + OPEN.len()..]
        .find(CLOSE)
        .map(|r| open_idx + OPEN.len() + r + CLOSE.len())
}

// Balanced nested `<Thoughts>...</Thoughts>` stripping matching upstream RisuAI PR #1664
// (`src/ts/parser/chatML.ts`) and Uimori (`core/risu-native-messages.ts`).
fn strip_balanced_thought_blocks(data: &str) -> String {
    const OPEN: &str = "<Thoughts>";
    if !data.contains(OPEN) {
        return data.to_string();
    }
    let mut out = String::with_capacity(data.len());
    let mut cursor = 0usize;
    while cursor < data.len() {
        let Some(rel) = data[cursor..].find(OPEN) else {
            out.push_str(&data[cursor..]);
            break;
        };
        let open_idx = cursor + rel;
        let Some(end) = match_thought_block(data, open_idx) else {
            out.push_str(&data[cursor..]);
            break;
        };
        out.push_str(&data[cursor..open_idx]);
        cursor = end;
    }
    out
}

fn parse_chatml_messages(rendered: &str) -> Option<Vec<(String, String)>> {
    let trimmed = rendered.trim();
    if !trimmed.starts_with("<|im_start|>") {
        return None;
    }
    let mut out = Vec::new();
    for part in trimmed.split("<|im_start|>").filter(|s| !s.is_empty()) {
        let mut matched: Option<(&str, usize)> = None;
        for role_tok in ["system", "user", "assistant", "bot", "char"] {
            if let Some(after) = part.strip_prefix(role_tok) {
                if after.starts_with("<|im_sep|>") {
                    matched = Some((role_tok, role_tok.len() + "<|im_sep|>".len()));
                    break;
                }
                if after.starts_with([' ', '\r', '\n']) {
                    matched = Some((role_tok, role_tok.len() + 1));
                    break;
                }
            }
        }
        let (raw_role, skip) = matched?;
        let norm_role = normalize_prompt_role(raw_role);
        let body_raw = part[skip..].trim();
        let body_no_end = body_raw.strip_suffix("<|im_end|>").unwrap_or(body_raw);
        let cleaned = strip_balanced_thought_blocks(body_no_end);
        out.push((norm_role.to_string(), cleaned.trim().to_string()));
    }
    Some(out)
}

fn push_compiled_msg(
    out: &mut Vec<CompiledPromptMessage>,
    role: &str,
    source: impl Into<String>,
    content: String,
) {
    if content.trim().is_empty() {
        return;
    }
    let tok = estimate_tokens(&content);
    out.push(CompiledPromptMessage {
        role: normalize_prompt_role(role).to_string(),
        content,
        source: source.into(),
        estimated_tokens: tok,
    });
}

fn slice_chat_range<'a>(
    turns: &'a [CompiledPromptMessage],
    range_start: Option<i64>,
    range_end: Option<&serde_json::Value>,
) -> &'a [CompiledPromptMessage] {
    if range_start == Some(-1000) {
        return turns;
    }
    let len = turns.len() as isize;
    let start = match range_start {
        Some(n) if n < 0 => (len + n as isize).max(0) as usize,
        Some(n) => (n as usize).min(turns.len()),
        None => 0,
    };
    let end = match range_end {
        Some(serde_json::Value::String(s)) if s.eq_ignore_ascii_case("end") => turns.len(),
        Some(serde_json::Value::Number(num)) => {
            let n = num.as_i64().unwrap_or(len as i64);
            if n < 0 {
                (len + n as isize).max(0) as usize
            } else {
                (n as usize).min(turns.len())
            }
        }
        _ => turns.len(),
    };
    turns.get(start..end).unwrap_or_default()
}

fn conversation(cbs: &mut TurnCbs<'_>, lore: &mut PromptLore) -> Vec<CompiledPromptMessage> {
    let req = cbs.input.req;
    let doc = cbs.input.doc;
    let mut base = Vec::with_capacity(req.chat_history.len() + 1);
    for msg in &req.chat_history {
        push_compiled_msg(&mut base, &msg.role, "chat_history", msg.content.clone());
    }
    if !req.message.is_empty() {
        push_compiled_msg(&mut base, "user", "user_message", req.message.clone());
    } else if base.is_empty() && doc.kind != ArtifactKind::Risup && !doc.first_message.is_empty() {
        let text = cbs.eval(&doc.first_message);
        push_compiled_msg(&mut base, "assistant", "first_message", text);
    }
    if lore.reverse_depth.is_empty() && lore.depth.is_empty() {
        return base;
    }

    // Both depth conventions refer to the original conversation. At a
    // shared position, reverse-depth entries precede ordinary depth entries.
    let mut turns = Vec::with_capacity(base.len() + lore.depth.len() + lore.reverse_depth.len());
    let mut buckets = BTreeMap::<usize, Vec<_>>::new();
    for (d, role, text) in lore.reverse_depth.drain(..) {
        buckets
            .entry(d.min(base.len()))
            .or_default()
            .push((role, text));
    }
    for (d, role, text) in lore.depth.drain(..) {
        buckets
            .entry(base.len().saturating_sub(d))
            .or_default()
            .push((role, text));
    }
    let mut base = base.into_iter();
    let mut cursor = 0;
    for (at, items) in buckets {
        turns.extend(base.by_ref().take(at - cursor));
        cursor = at;
        for (role, text) in items {
            push_compiled_msg(&mut turns, role, "lorebook:at_depth", text);
        }
    }
    turns.extend(base);
    turns
}

struct PromptParts {
    examples: Vec<CompiledPromptMessage>,
    conversation: Vec<CompiledPromptMessage>,
    description: String,
    global_note: String,
    persona: String,
    author_note: String,
}

pub(super) fn compile(
    mut cbs: TurnCbs<'_>,
    mut lore: PromptLore,
    preview: &[SimulatedPromptBlock],
) -> Vec<CompiledPromptMessage> {
    let input = cbs.input;
    let doc = input.doc;
    let req = input.req;

    // Even when a layout omits a field, these expansions can write variables
    // used by subsequent fields and advance the shared seeded draw counter.
    let conversation = conversation(&mut cbs, &mut lore);
    let mut examples = Vec::new();
    for (role, raw) in
        parse_example_messages(&doc.example_message, &doc.manifest.name, &req.user_name)
    {
        push_compiled_msg(&mut examples, &role, "example_message", cbs.eval(&raw));
    }
    let parts = PromptParts {
        examples,
        conversation,
        description: cbs.eval(&doc.description),
        global_note: cbs.eval(&doc.global_note),
        persona: cbs.eval(req.persona_prompt.as_deref().unwrap_or("")),
        author_note: cbs.eval(req.author_note.as_deref().unwrap_or("")),
    };
    if let Some(blocks) = &input.blocks {
        return compile_blocks(&mut cbs, blocks, preview, parts, lore);
    }

    let mut messages =
        if doc.kind == ArtifactKind::Risup && !doc.manifest.formatting_order.is_empty() {
            compile_formatting_order(&mut cbs, parts, &mut lore)
        } else {
            compile_card(&mut cbs, parts, &mut lore)
        };
    append_end_lore(&mut messages, lore);
    messages
}

fn append_end_lore(messages: &mut Vec<CompiledPromptMessage>, lore: PromptLore) {
    for (role, text) in lore.end {
        push_compiled_msg(messages, role, "lorebook:post_everything", text);
    }
}

fn wrap_slot(cbs: &mut TurnCbs<'_>, p: &PromptBlockItem, value: &str) -> String {
    if value.trim().is_empty() {
        String::new()
    } else if let Some(fmt) = p.inner_format.as_deref().filter(|s| !s.trim().is_empty()) {
        cbs.eval_with_slot(fmt, value)
    } else {
        value.to_owned()
    }
}

fn compile_blocks(
    cbs: &mut TurnCbs<'_>,
    blocks: &[&PromptBlockItem],
    preview: &[SimulatedPromptBlock],
    parts: PromptParts,
    mut lore: PromptLore,
) -> Vec<CompiledPromptMessage> {
    let doc = cbs.input.doc;
    let mut messages = Vec::new();
    let mut emitted_end = false;
    let all_lore = lore
        .before
        .iter()
        .chain(&lore.after)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut chat = parts.examples;
    chat.extend(parts.conversation);

    for (i, p) in blocks.iter().enumerate() {
        // Empty/cache blocks occupy a preview position too. Re-evaluating
        // a cached body would apply addvar and consume random numbers twice.
        let cached = preview.get(i);
        let kind = p.block_type.to_ascii_lowercase();
        let role = block_role(p, &kind).unwrap_or("system");
        let source = p
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(if p.id.is_empty() {
                &p.block_type
            } else {
                &p.id
            });
        match kind.as_str() {
            "cache" => {}
            "chat" => messages.extend_from_slice(slice_chat_range(
                &chat,
                p.range_start,
                p.range_end.as_ref(),
            )),
            "description" | "persona" | "lorebook" => {
                let value = match kind.as_str() {
                    "description" => &parts.description,
                    "persona" => &parts.persona,
                    _ => &all_lore,
                };
                push_compiled_msg(&mut messages, role, source, wrap_slot(cbs, p, value));
            }
            "authornote" => {
                let value = if !parts.author_note.trim().is_empty() {
                    parts.author_note.clone()
                } else {
                    p.default_text
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| cbs.eval(s))
                        .unwrap_or_default()
                };
                push_compiled_msg(&mut messages, role, source, wrap_slot(cbs, p, &value));
            }
            "memory" | "posteverything" | "chatml" => {
                if !p.text.is_empty() {
                    let body = cached
                        .map(|b| b.rendered_text.clone())
                        .unwrap_or_else(|| cbs.eval(&p.text));
                    if kind != "chatml" {
                        push_compiled_msg(&mut messages, role, source, wrap_slot(cbs, p, &body));
                    } else if let Some(parts) = parse_chatml_messages(&body) {
                        for (part_role, text) in parts {
                            push_compiled_msg(&mut messages, &part_role, source, text);
                        }
                    } else {
                        push_compiled_msg(&mut messages, role, source, body);
                    }
                }
                if kind == "posteverything" {
                    emitted_end = true;
                    for (end_role, text) in &lore.end {
                        push_compiled_msg(
                            &mut messages,
                            end_role,
                            "lorebook:post_everything",
                            wrap_slot(cbs, p, text),
                        );
                    }
                }
            }
            "globalnote" => {
                let value = if let Some(pb) = cached.filter(|_| !p.text.is_empty()) {
                    pb.rendered_text.clone()
                } else if !doc.global_note.is_empty() {
                    cbs.eval(&doc.global_note.replace("{{original}}", &p.text))
                } else if !p.text.is_empty() {
                    cbs.eval(&p.text)
                } else {
                    String::new()
                };
                push_compiled_msg(&mut messages, role, source, wrap_slot(cbs, p, &value));
            }
            _ => {
                if let Some(pb) = cached {
                    if pb.active && !p.text.is_empty() {
                        push_compiled_msg(&mut messages, role, source, pb.rendered_text.clone());
                    }
                } else {
                    let note = global_note_source(p, &kind, doc);
                    let raw = note.as_deref().unwrap_or(&p.text);
                    if !raw.is_empty() {
                        push_compiled_msg(&mut messages, role, source, cbs.eval(raw));
                    }
                }
            }
        }
        for name in [p.name.as_deref(), p.type2.as_deref()]
            .into_iter()
            .flatten()
        {
            let key = name.to_ascii_lowercase();
            for text in lore.take_slot(&key) {
                push_compiled_msg(&mut messages, role, format!("lorebook:pt_{key}"), text);
            }
        }
    }
    for (key, items) in lore.remaining_slots() {
        for text in items {
            push_compiled_msg(&mut messages, "system", format!("lorebook:pt_{key}"), text);
        }
    }
    if !emitted_end {
        append_end_lore(&mut messages, lore);
    }
    messages
}

fn compile_formatting_order(
    cbs: &mut TurnCbs<'_>,
    parts: PromptParts,
    lore: &mut PromptLore,
) -> Vec<CompiledPromptMessage> {
    let doc = cbs.input.doc;
    let mut messages = Vec::new();
    let mut all_lore = std::mem::take(&mut lore.before);
    all_lore.append(&mut lore.after);
    for (_, items) in lore.remaining_slots() {
        all_lore.extend(items);
    }
    let all_lore = all_lore.join("\n\n");
    let jailbreak = cbs.eval(&doc.first_message);
    for name in doc
        .manifest
        .formatting_order
        .iter()
        .filter_map(|s| s.as_str())
    {
        match name {
            "main" | "description" => {
                push_compiled_msg(&mut messages, "system", name, parts.description.clone())
            }
            "personaPrompt" => {
                push_compiled_msg(&mut messages, "system", "persona", parts.persona.clone())
            }
            "lorebook" => push_compiled_msg(&mut messages, "system", "lorebook", all_lore.clone()),
            "chats" => {
                messages.extend_from_slice(&parts.examples);
                messages.extend_from_slice(
                    &parts.conversation[..parts.conversation.len().saturating_sub(1)],
                );
            }
            "lastChat" => {
                if let Some(last) = parts.conversation.last() {
                    messages.push(last.clone());
                }
            }
            "jailbreak" => {
                push_compiled_msg(&mut messages, "system", "jailbreak", jailbreak.clone())
            }
            "globalNote" => push_compiled_msg(
                &mut messages,
                "system",
                "global_note",
                parts.global_note.clone(),
            ),
            "authorNote" => push_compiled_msg(
                &mut messages,
                "system",
                "author_note",
                parts.author_note.clone(),
            ),
            _ => {}
        }
    }
    messages
}

fn compile_card(
    cbs: &mut TurnCbs<'_>,
    parts: PromptParts,
    lore: &mut PromptLore,
) -> Vec<CompiledPromptMessage> {
    let doc = cbs.input.doc;
    let mut messages = Vec::new();
    let mut after = std::mem::take(&mut lore.after);
    for (_, items) in lore.remaining_slots() {
        after.extend(items);
    }
    push_compiled_msg(
        &mut messages,
        "system",
        "lorebook:before_char",
        lore.before.join("\n\n"),
    );
    push_compiled_msg(&mut messages, "system", "description", parts.description);
    if !doc.personality.trim().is_empty() {
        push_compiled_msg(
            &mut messages,
            "system",
            "personality",
            cbs.eval(&doc.personality),
        );
    }
    if !doc.scenario.trim().is_empty() {
        push_compiled_msg(&mut messages, "system", "scenario", cbs.eval(&doc.scenario));
    }
    push_compiled_msg(&mut messages, "system", "persona", parts.persona);
    push_compiled_msg(
        &mut messages,
        "system",
        "lorebook:after_char",
        after.join("\n\n"),
    );
    push_compiled_msg(&mut messages, "system", "global_note", parts.global_note);
    messages.extend(parts.examples);
    messages.extend(parts.conversation);
    push_compiled_msg(&mut messages, "system", "author_note", parts.author_note);
    if doc.kind == ArtifactKind::Risup && !doc.first_message.is_empty() {
        push_compiled_msg(
            &mut messages,
            "system",
            "jailbreak",
            cbs.eval(&doc.first_message),
        );
    }
    messages
}
