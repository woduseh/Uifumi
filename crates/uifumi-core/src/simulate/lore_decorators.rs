// Matches @risuai/ccardlib `parseDecorators` and RisuAI `interpretLoreDecorators`.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LoreDecorators {
    pub end: bool,
    pub depth: Option<i64>,
    pub reverse_depth: Option<i64>,
    pub role: Option<&'static str>,
    pub scan_depth: Option<usize>,
    pub scan_depth_all: bool,
    pub probability: Option<i64>,
    pub priority: Option<i64>,
    pub position: Option<String>,
    pub additional_keys: Vec<Vec<String>>,
    pub exclude_keys: Vec<Vec<String>>,
    pub exclude_keys_all: Vec<Vec<String>>,
    pub full_word: Option<bool>,
    pub force_activate: Option<bool>,
    pub activate_only_after: Option<i64>,
    pub activate_only_every: Option<i64>,
    pub is_greeting: Option<i64>,
    pub unrecursive: bool,
    pub recursive: bool,
    pub no_recursive_search: bool,
    pub keep_activate_after_match: bool,
    pub dont_activate_after_match: bool,
    pub inject_lore: Option<String>,
    pub inject_at: Option<String>,
    pub inject_replace: Option<String>,
    pub inject_prepend: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParsedLoreDecorators {
    pub body: String,
    pub decorators: LoreDecorators,
    pub unknown: Vec<(usize, String)>,
}

fn parse_js_int(raw: Option<&str>) -> Option<i64> {
    let s = raw?.trim_start();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if matches!(bytes[0], b'+' | b'-') {
        i = 1;
    }
    let digits_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    s[..i].parse::<i64>().ok()
}

pub(crate) fn parse_lore_decorators(content: &str) -> ParsedLoreDecorators {
    let lines: Vec<&str> = content.split('\n').collect();
    let Some(first_non_empty) = lines.iter().position(|l| !l.trim().is_empty()) else {
        return ParsedLoreDecorators::default();
    };

    let mut decorators = LoreDecorators::default();
    let mut unknown = Vec::new();
    let mut previous_rejected = false;
    let mut body_start = lines.len();

    for (idx, raw_line) in lines.iter().enumerate().skip(first_non_empty) {
        let mut line = raw_line.trim();
        if line == "@@@end" {
            line = "@@end";
        }
        if !line.starts_with("@@") {
            body_start = idx;
            break;
        }
        let is_fallback = line.starts_with("@@@");
        if is_fallback && !previous_rejected {
            continue;
        }
        let prefix_len = if is_fallback { 3 } else { 2 };
        let (name, rest) = match line.find(' ') {
            Some(sp) => (&line[prefix_len..sp], &line[sp + 1..]),
            None => (&line[prefix_len..], ""),
        };
        if name.is_empty() {
            previous_rejected = false;
            continue;
        }
        let args: Vec<String> = rest
            .split(',')
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        let arg0 = args.first().map(|s| s.as_str());

        let rejected = match name {
            "end" => {
                decorators.end = true;
                decorators.depth = Some(0);
                decorators.reverse_depth = None;
                decorators.position = None;
                false
            }
            "activate_only_after" => match parse_js_int(arg0) {
                Some(n) => {
                    decorators.activate_only_after = Some(n);
                    false
                }
                None => true,
            },
            "activate_only_every" => match parse_js_int(arg0) {
                Some(n) => {
                    decorators.activate_only_every = Some(n);
                    false
                }
                None => true,
            },
            "keep_activate_after_match" => {
                decorators.keep_activate_after_match = true;
                false
            }
            "dont_activate_after_match" => {
                decorators.dont_activate_after_match = true;
                false
            }
            "instruct_depth"
            | "reverse_instruct_depth"
            | "instruct_scan_depth"
            | "is_user_icon" => true,
            "depth" => match parse_js_int(arg0) {
                Some(n) => {
                    decorators.depth = Some(n);
                    decorators.reverse_depth = None;
                    decorators.position = None;
                    false
                }
                None => true,
            },
            "reverse_depth" => match parse_js_int(arg0) {
                Some(n) => {
                    decorators.reverse_depth = Some(n);
                    decorators.depth = None;
                    decorators.position = None;
                    false
                }
                None => true,
            },
            "role" => match arg0 {
                Some("user") => {
                    decorators.role = Some("user");
                    false
                }
                Some("assistant") => {
                    decorators.role = Some("assistant");
                    false
                }
                Some("system") => {
                    decorators.role = Some("system");
                    false
                }
                _ => true,
            },
            "scan_depth" => {
                match parse_js_int(arg0) {
                    Some(n) if n >= 0 => {
                        decorators.scan_depth = Some(n as usize);
                        decorators.scan_depth_all = false;
                    }
                    _ => {
                        decorators.scan_depth = None;
                        decorators.scan_depth_all = true;
                    }
                }
                false
            }
            "is_greeting" => match parse_js_int(arg0) {
                Some(n) => {
                    decorators.is_greeting = Some(n);
                    false
                }
                None => true,
            },
            "position" => match arg0 {
                Some(target)
                    if target.starts_with("pt_")
                        || matches!(
                            target,
                            "after_desc" | "before_desc" | "personality" | "scenario"
                        ) =>
                {
                    decorators.position = Some(target.to_string());
                    false
                }
                _ => true,
            },
            "inject_lore" => {
                decorators.inject_lore = Some(args.join(" "));
                decorators.inject_at = None;
                false
            }
            "inject_at" => {
                decorators.inject_at = Some(args.join(" "));
                decorators.inject_lore = None;
                false
            }
            "inject_replace" => {
                decorators.inject_replace = Some(args.join(" "));
                decorators.inject_prepend = None;
                false
            }
            "inject_prepend" => {
                decorators.inject_prepend = Some(args.join(" "));
                decorators.inject_replace = None;
                false
            }
            "ignore_on_max_context" => {
                decorators.priority = Some(-1000);
                false
            }
            "additional_keys" => {
                decorators.additional_keys.push(args);
                false
            }
            "exclude_keys" => {
                decorators.exclude_keys.push(args);
                false
            }
            "exclude_keys_all" => {
                decorators.exclude_keys_all.push(args);
                false
            }
            "match_full_word" => {
                decorators.full_word = Some(true);
                false
            }
            "match_partial_word" => {
                decorators.full_word = Some(false);
                false
            }
            "activate" => {
                decorators.force_activate = Some(true);
                false
            }
            "dont_activate" => {
                decorators.force_activate = Some(false);
                false
            }
            "disable_ui_prompt" => !matches!(
                arg0,
                Some("post_history_instructions") | Some("system_prompt")
            ),
            "probability" => {
                if let Some(p) = parse_js_int(arg0) {
                    decorators.probability = Some(p);
                }
                false
            }
            "priority" => {
                if let Some(p) = parse_js_int(arg0) {
                    decorators.priority = Some(p);
                }
                false
            }
            "unrecursive" => {
                decorators.unrecursive = true;
                decorators.recursive = false;
                false
            }
            "recursive" => {
                decorators.recursive = true;
                decorators.unrecursive = false;
                false
            }
            "no_recursive_search" => {
                decorators.no_recursive_search = true;
                false
            }
            "indicator" => false,
            _ => {
                unknown.push((idx + 1, name.to_string()));
                true
            }
        };
        previous_rejected = rejected;
    }

    let body = if body_start < lines.len() {
        lines[body_start..].join("\n").trim().to_string()
    } else {
        String::new()
    };

    ParsedLoreDecorators {
        body,
        decorators,
        unknown,
    }
}
