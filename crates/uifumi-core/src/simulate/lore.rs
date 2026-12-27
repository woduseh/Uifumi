use super::{
    cbs_eval::splitmix64,
    compile_cached_regex, estimate_tokens,
    lore_decorators::{parse_lore_decorators, LoreDecorators},
    prompt::normalize_prompt_role,
    turn::TurnCbs,
    ActivatedLore, SimulateRequest,
};
use crate::{lua_eval::parse_local_lorebook_items, workspace::LorebookItem};
use std::collections::HashMap;

pub(crate) fn parse_lore_regex_spec(raw: &str) -> (&str, String, bool) {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        if let Some(last_slash) = trimmed.rfind('/') {
            if last_slash > 0 {
                let flags = &trimmed[last_slash + 1..];
                if flags.chars().all(|c| c.is_ascii_alphabetic()) {
                    let body = &trimmed[1..last_slash];
                    let pat = if body.starts_with(['?', '*', '+', '{']) {
                        &trimmed[..last_slash]
                    } else {
                        body
                    };
                    return (pat, flags.to_string(), true);
                }
            }
        }
    }
    (trimmed, "i".to_string(), false)
}

fn token_matches_haystack(lower_haystack: &str, token: &str, full_word: bool) -> bool {
    let needle = token.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    if !full_word {
        return lower_haystack.contains(&needle);
    }
    lower_haystack.split_whitespace().any(|word| {
        word == needle || word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_') == needle
    })
}

fn match_lore_keys(
    haystack: &str,
    lower_haystack: &str,
    keys: &str,
    use_regex: bool,
    full_word: bool,
) -> Option<String> {
    let trimmed = keys.trim();
    if trimmed.is_empty() {
        return None;
    }
    if use_regex {
        let (pat, flags, _) = parse_lore_regex_spec(trimmed);
        if let Ok(re) = compile_cached_regex(pat, &flags) {
            if re.is_match(haystack) {
                return Some(format!("regex:{trimmed}"));
            }
        }
        return None;
    }
    for token in trimmed
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        if token_matches_haystack(lower_haystack, token, full_word) {
            return Some(format!("key:{token}"));
        }
    }
    None
}

// RisuAI / CCv3 selectiveLogic codes:
// 0 = AND ANY, 1 = NOT ALL, 2 = NOT ANY, 3 = AND ALL.
fn match_secondary_lore_keys(
    haystack: &str,
    lower_haystack: &str,
    secondary_keys: &str,
    use_regex: bool,
    selective_logic: i64,
    full_word: bool,
) -> Option<String> {
    let trimmed = secondary_keys.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }

    if use_regex {
        let (pat, flags, _) = parse_lore_regex_spec(trimmed);
        let matched = compile_cached_regex(pat, &flags)
            .ok()
            .map(|re| re.is_match(haystack))
            .unwrap_or(false);
        return match selective_logic {
            1 | 2 => (!matched).then(|| format!("not-regex:{trimmed}")),
            _ => matched.then(|| format!("regex:{trimmed}")),
        };
    }

    let tokens: Vec<&str> = trimmed
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Some(String::new());
    }

    let matched_tokens: Vec<&str> = tokens
        .iter()
        .copied()
        .filter(|tok| token_matches_haystack(lower_haystack, tok, full_word))
        .collect();

    match selective_logic {
        1 => (matched_tokens.len() < tokens.len()).then(|| format!("not-all:{trimmed}")),
        2 => matched_tokens
            .is_empty()
            .then(|| format!("not-any:{trimmed}")),
        3 => (matched_tokens.len() == tokens.len()).then(|| format!("all:{trimmed}")),
        _ => matched_tokens.first().map(|first| format!("key:{first}")),
    }
}

fn lore_extra_bool(lore: &LorebookItem, camel: &str, snake: &str) -> bool {
    let direct = lore
        .extra
        .get(snake)
        .or_else(|| lore.extra.get(camel))
        .and_then(|v| v.as_bool());
    if let Some(b) = direct {
        return b;
    }
    lore.extra
        .get("extensions")
        .and_then(|e| e.as_object())
        .and_then(|ext| ext.get(camel).or_else(|| ext.get(snake)))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn lore_scan_depth(lore: &LorebookItem, default_depth: usize) -> usize {
    let direct = lore
        .extra
        .get("scan_depth")
        .or_else(|| lore.extra.get("scanDepth"))
        .and_then(|v| v.as_u64());
    if let Some(d) = direct {
        return d as usize;
    }
    lore.extra
        .get("extensions")
        .and_then(|e| e.as_object())
        .and_then(|ext| ext.get("scanDepth").or_else(|| ext.get("scan_depth")))
        .and_then(|v| v.as_u64())
        .map(|d| d as usize)
        .unwrap_or(default_depth)
}

fn lore_depth_role(lore: &LorebookItem) -> &'static str {
    let raw = lore.extra.get("role").or_else(|| {
        lore.extra
            .get("extensions")
            .and_then(|e| e.as_object())
            .and_then(|ext| ext.get("role"))
    });
    match raw {
        Some(serde_json::Value::String(s)) => normalize_prompt_role(s),
        Some(serde_json::Value::Number(n)) => match n.as_i64() {
            Some(1) => "user",
            Some(2) => "assistant",
            _ => "system",
        },
        _ => "system",
    }
}

fn lore_passes_probability(lore: &LorebookItem, decorator_prob: Option<i64>, seed: u64) -> bool {
    let eff_prob = if let Some(p) = decorator_prob {
        if p >= 100 {
            return true;
        }
        if p <= 0 {
            return false;
        }
        p
    } else {
        if lore.use_probability == Some(false) || lore.probability >= 100 {
            return true;
        }
        if lore.probability <= 0 {
            return lore.use_probability != Some(true);
        }
        lore.probability
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ seed;
    for part in [&lore.id, &lore.file_path, &lore.comment, &lore.keys] {
        for &b in part.as_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let roll = (splitmix64(hash) % 100) as i64;
    roll < eff_prob
}

fn match_lore_entry(
    lore: &LorebookItem,
    dec: &LoreDecorators,
    hay: &str,
    lower_hay: &str,
    chat_length: usize,
    fm_index: i64,
) -> Option<String> {
    if dec.force_activate == Some(false) {
        return None;
    }
    if let Some(after) = dec.activate_only_after {
        if (chat_length as i64) < after {
            return None;
        }
    }
    if let Some(every) = dec.activate_only_every {
        if every <= 0 || (chat_length as i64) % every != 0 {
            return None;
        }
    }
    if let Some(greet) = dec.is_greeting {
        if greet != fm_index + 1 {
            return None;
        }
    }

    let full_word = dec.full_word.unwrap_or(false);
    for group in &dec.exclude_keys {
        if group
            .iter()
            .any(|k| token_matches_haystack(lower_hay, k, full_word))
        {
            return None;
        }
    }
    for group in &dec.exclude_keys_all {
        if !group.is_empty()
            && group
                .iter()
                .all(|k| token_matches_haystack(lower_hay, k, full_word))
        {
            return None;
        }
    }

    if dec.force_activate == Some(true) {
        return Some("decorator:@@activate".to_string());
    }

    let mut base_reason = if lore.always_active || lore.mode == "constant" {
        "alwaysActive".to_string()
    } else {
        let primary = match_lore_keys(hay, lower_hay, &lore.keys, lore.use_regex, full_word)?;
        if lore.selective && !lore.secondary_keys.trim().is_empty() {
            let logic = lore.selective_logic.unwrap_or(0);
            let sec = match_secondary_lore_keys(
                hay,
                lower_hay,
                &lore.secondary_keys,
                lore.use_regex,
                logic,
                full_word,
            )?;
            if sec.is_empty() {
                primary
            } else {
                format!("{primary} + {sec}")
            }
        } else {
            primary
        }
    };

    for group in &dec.additional_keys {
        if group.is_empty() {
            continue;
        }
        let hit = group
            .iter()
            .find(|k| token_matches_haystack(lower_hay, k, full_word))?;
        base_reason.push_str(&format!(" + add:{hit}"));
    }

    Some(base_reason)
}

fn lore_var_id(lore: &LorebookItem, idx: usize) -> String {
    if !lore.id.is_empty() {
        lore.id.clone()
    } else if !lore.comment.is_empty() {
        lore.comment.clone()
    } else {
        format!("lore_{idx}")
    }
}

// Most entries scan the same suffix of the conversation. Keep just the
// latest window rather than joining and lowercasing it per entry.
struct ScanHistory<'a> {
    req: &'a SimulateRequest,
    messages: Vec<&'a str>,
    depth: Option<usize>,
    text: String,
    lower: String,
}

impl<'a> ScanHistory<'a> {
    fn new(req: &'a SimulateRequest) -> Self {
        let messages = req
            .chat_history
            .iter()
            .map(|m| m.content.as_str())
            .chain((!req.message.is_empty()).then_some(req.message.as_str()))
            .collect::<Vec<_>>();
        Self {
            req,
            messages,
            depth: None,
            text: String::new(),
            lower: String::new(),
        }
    }

    fn window(&mut self, lore: &LorebookItem, dec: &LoreDecorators) -> (&str, &str) {
        if (lore.always_active || lore.mode == "constant" || dec.force_activate == Some(true))
            && dec.exclude_keys.is_empty()
            && dec.exclude_keys_all.is_empty()
            && dec.additional_keys.is_empty()
        {
            return ("", "");
        }
        let len = self.messages.len();
        let depth = if dec.scan_depth_all {
            len
        } else {
            dec.scan_depth
                .unwrap_or_else(|| lore_scan_depth(lore, self.req.scan_depth.unwrap_or(10)))
                .min(len)
        };
        if self.depth != Some(depth) {
            self.text = if depth == 0 {
                self.req.message.clone()
            } else {
                self.messages[len - depth..].join("\n")
            };
            self.lower = self.text.to_lowercase();
            self.depth = Some(depth);
        }
        (&self.text, &self.lower)
    }
}

struct RenderedLore<'a> {
    index: usize,
    item: &'a LorebookItem,
    dec: &'a LoreDecorators,
    text: String,
}

fn ordered_entries<'a>(
    global: &'a [LorebookItem],
    local: &'a [LorebookItem],
) -> Vec<&'a LorebookItem> {
    let mut entries = global
        .iter()
        .filter(|l| l.mode != "folder" && l.enabled != Some(false))
        .collect::<Vec<_>>();
    for item in local {
        if let Some(existing) = entries.iter_mut().find(|l| l.comment == item.comment) {
            *existing = item;
        } else {
            entries.push(item);
        }
    }
    entries.sort_by_key(|l| l.insert_order);
    entries
}

pub(super) fn activate(cbs: &mut TurnCbs<'_>) -> (Vec<ActivatedLore>, PromptLore) {
    let input = cbs.input;
    let local = parse_local_lorebook_items(cbs.overrides.get("__uimori_local_lore"));
    let entries = ordered_entries(&input.doc.lorebook, &local)
        .into_iter()
        .map(|l| (l, parse_lore_decorators(&l.content)))
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return (Vec::new(), PromptLore::default());
    }
    let mut history = ScanHistory::new(input.req);
    let chat_length = history.messages.len() + 1;
    let mut activated = vec![false; entries.len()];
    let mut active_lore = Vec::new();
    let mut rendered = Vec::new();
    let mut frontier: Option<(String, String)> = None;

    let max_round = if input.req.enable_recursion { 4 } else { 0 };
    for round in 0..=max_round {
        let start = rendered.len();
        for (index, (item, parsed)) in entries.iter().enumerate() {
            let dec = &parsed.decorators;
            if activated[index]
                || (round > 0
                    && (dec.unrecursive
                        || lore_extra_bool(item, "excludeRecursion", "exclude_recursion")))
            {
                continue;
            }
            // RisuAI PR #1552: persistence is scoped to this entry, even in later rounds.
            let once = dec
                .dont_activate_after_match
                .then(|| format!("__internal_da_{}", lore_var_id(item, index)));
            if once.as_deref().and_then(|key| cbs.lookup(key)) == Some("true") {
                continue;
            }
            let keep = dec
                .keep_activate_after_match
                .then(|| format!("__internal_ka_{}", lore_var_id(item, index)));
            let reason = if let Some((text, lower)) = &frontier {
                match_lore_entry(item, dec, text, lower, chat_length, input.fm_index)
                    .map(|r| format!("recursion({round}):{r}"))
            } else if dec.force_activate != Some(false)
                && keep.as_deref().and_then(|key| cbs.lookup(key)) == Some("true")
            {
                Some("decorator:@@keep_activate_after_match".to_string())
            } else {
                let (text, lower) = history.window(item, dec);
                match_lore_entry(item, dec, text, lower, chat_length, input.fm_index)
            };
            let Some(reason) = reason else { continue };
            if !lore_passes_probability(item, dec.probability, cbs.state.seed) {
                continue;
            }
            activated[index] = true;
            for key in [keep, once].into_iter().flatten() {
                cbs.overrides.insert(key, "true".into());
            }
            let text = cbs.eval(&parsed.body);
            active_lore.push(ActivatedLore {
                comment: item.comment.clone(),
                file_path: item.file_path.clone(),
                insert_order: item.insert_order,
                reason,
                estimated_tokens: estimate_tokens(&text),
            });
            rendered.push(RenderedLore {
                index,
                item,
                dec,
                text,
            });
        }

        if round == max_round {
            break;
        }
        let next = rendered[start..]
            .iter()
            .filter(|r| {
                !r.dec.no_recursive_search
                    && !lore_extra_bool(r.item, "preventRecursion", "prevent_recursion")
            })
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>();
        if next.is_empty() {
            break;
        }
        let text = next.join("\n");
        let lower = text.to_lowercase();
        frontier = Some((text, lower));
    }

    inject_lore(&mut rendered);
    (active_lore, PromptLore::place(rendered))
}

fn inject_lore(entries: &mut [RenderedLore<'_>]) {
    // Snapshot all payloads before editing targets. Injecting into another
    // injector must not change what that entry contributes to its own target.
    let pending = entries
        .iter_mut()
        .filter_map(|entry| {
            let target = entry.dec.inject_lore.as_deref()?;
            Some((
                entry.index,
                target,
                entry.dec,
                std::mem::take(&mut entry.text),
            ))
        })
        .collect::<Vec<_>>();
    for (index, target, dec, payload) in pending {
        let Some(dest) = entries.iter_mut().find(|r| {
            r.index != index
                && ((!r.item.comment.is_empty() && r.item.comment == target)
                    || format!("lorebook {}", r.index) == target)
        }) else {
            continue;
        };
        let text = &mut dest.text;
        if let Some(param) = dec.inject_replace.as_deref() {
            *text = if param.is_empty() {
                payload
            } else {
                text.replace(param, &payload)
            };
        } else if let Some(param) = dec.inject_prepend.as_deref() {
            if let Some(at) = (!param.is_empty()).then(|| text.find(param)).flatten() {
                text.insert_str(at, &payload);
            } else {
                *text = format!("{payload}\n{text}");
            }
        } else {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&payload);
        }
    }
}

#[derive(Default)]
pub(super) struct PromptLore {
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub depth: Vec<(usize, &'static str, String)>,
    pub reverse_depth: Vec<(usize, &'static str, String)>,
    pub end: Vec<(&'static str, String)>,
    slots: HashMap<String, Vec<String>>,
    slot_order: Vec<String>,
}

impl PromptLore {
    fn place(entries: Vec<RenderedLore<'_>>) -> Self {
        let mut out = Self::default();
        for RenderedLore {
            item, dec, text, ..
        } in entries
        {
            if dec.inject_lore.is_some() || text.trim().is_empty() {
                continue;
            }
            let role = dec.role.unwrap_or_else(|| lore_depth_role(item));
            if dec.end {
                out.end.push((role, text));
            } else if let Some(d) = dec.depth {
                out.depth.push((d.max(0) as usize, role, text));
            } else if let Some(d) = dec.reverse_depth {
                out.reverse_depth.push((d.max(0) as usize, role, text));
            } else if let Some(pos) = dec.position.as_deref() {
                if let Some(key) = pos.strip_prefix("pt_") {
                    let key = key.to_ascii_lowercase();
                    out.slots
                        .entry(key.clone())
                        .or_insert_with(|| {
                            out.slot_order.push(key);
                            Vec::new()
                        })
                        .push(text);
                } else if pos == "before_desc" {
                    out.before.push(text);
                } else {
                    out.after.push(text);
                }
            } else {
                match item.position.as_str() {
                    "after_char" => out.after.push(text),
                    "at_depth" => out.depth.push((item.depth.max(0) as usize, role, text)),
                    _ => out.before.push(text),
                }
            }
        }
        out
    }

    pub fn take_slot(&mut self, key: &str) -> Vec<String> {
        self.slots.remove(key).unwrap_or_default()
    }

    // Uifumi keeps unplaced pt_* groups. Hash iteration would shuffle these
    // between identical seeded runs, so preserve their first activation order.
    pub fn remaining_slots(&mut self) -> impl Iterator<Item = (String, Vec<String>)> + '_ {
        self.slot_order
            .drain(..)
            .filter_map(|key| self.slots.remove(&key).map(|items| (key, items)))
    }
}
