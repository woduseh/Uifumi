use crate::{
    cbs::{normalize_fn, parse_cbs_cst, segment_is_plain_ident, CbsNode, MacroSegment},
    simulate::{SimChatMessage, SimulationState},
};
use serde_json::{Map, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    sync::OnceLock,
};

fn empty_str_map() -> &'static BTreeMap<String, String> {
    static EMPTY: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    EMPTY.get_or_init(BTreeMap::new)
}

pub(crate) struct CbsEnv<'a> {
    pub char_name: &'a str,
    pub user_name: &'a str,
    pub char_desc: &'a str,
    pub personality: &'a str,
    pub scenario: &'a str,
    pub persona: &'a str,
    pub first_message: &'a str,
    pub example_message: &'a str,
    pub main_prompt: &'a str,
    pub global_note: &'a str,
    pub jailbreak: &'a str,
    pub jailbreak_toggle: bool,
    pub author_note: &'a str,
    pub chat_role: &'a str,
    pub ai_model: &'a str,
    pub max_context: i64,
    pub fm_index: i64,
    pub asset_names: &'a [String],
    pub default_vars: &'a BTreeMap<String, String>,
    pub chat_history: &'a [SimChatMessage],
    pub current_message: &'a str,
    pub default_slot: &'a str,
    pub seed: u64,
    pub unix_time: u64,
    pub call_counter: &'a mut u64,
}

impl<'a> CbsEnv<'a> {
    pub fn new(char_name: &'a str, user_name: &'a str, state: &'a mut SimulationState) -> Self {
        Self {
            char_name,
            user_name,
            char_desc: "",
            personality: "",
            scenario: "",
            persona: "",
            first_message: "",
            example_message: "",
            main_prompt: "",
            global_note: "",
            jailbreak: "",
            jailbreak_toggle: false,
            author_note: "",
            chat_role: "",
            ai_model: "",
            max_context: 0,
            fm_index: -1,
            asset_names: &[],
            default_vars: empty_str_map(),
            chat_history: &[],
            current_message: "",
            default_slot: "",
            seed: state.seed,
            unix_time: state.unix_time,
            call_counter: &mut state.cbs_counter,
        }
    }
}

const MAX_CBS_EVAL_STEPS: usize = 1_000_000;
const MAX_CBS_EVAL_DEPTH: usize = 128;
const MAX_CBS_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_CALC_DEPTH: usize = 128;
const MAX_CBS_CALL_STACK: usize = 20;

pub(crate) struct CbsCtx<'a> {
    pub env: CbsEnv<'a>,
    pub vars: &'a mut BTreeMap<String, String>,
    pub temp_vars: &'a mut BTreeMap<String, String>,
    pub toggles: &'a BTreeMap<String, String>,
    pub slots: BTreeMap<String, String>,
    pub functions: BTreeMap<String, String>,
    pub default_slot: String,
    pub steps: usize,
    pub depth: usize,
    pub call_stack: usize,
    pub force_return: Option<String>,
}

fn lookup_chat_var<'a>(ctx: &'a CbsCtx<'_>, key: &str) -> Option<&'a str> {
    ctx.vars
        .get(key)
        .or_else(|| ctx.env.default_vars.get(key))
        .map(String::as_str)
}

fn lookup_chat_var_or_null<'a>(ctx: &'a CbsCtx<'_>, key: &str) -> &'a str {
    lookup_chat_var(ctx, key).unwrap_or("null")
}

struct UtcDateParts {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
    wday: u32, // 0 = Sunday .. 6 = Saturday
    yday: u32, // 1..=366
}

fn utc_parts_from_ms(ts_ms: i64) -> UtcDateParts {
    let secs = ts_ms.div_euclid(1000);
    let day = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let hour = rem / 3_600;
    let min = (rem / 60) % 60;
    let sec = rem % 60;
    // Howard Hinnant civil-from-days algorithm (UTC).
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y_base = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y_base + i64::from(m <= 2);
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    const CUM_DAYS: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let yday = CUM_DAYS[(m - 1) as usize] + d + u32::from(is_leap && m > 2);
    let wday = (day + 4).rem_euclid(7) as u32;
    UtcDateParts {
        year,
        month: m,
        day: d,
        hour,
        min,
        sec,
        wday,
        yday,
    }
}

fn format_risu_datetime(raw_fmt: &str, ts_ms: i64) -> String {
    let fmt = raw_fmt.strip_prefix(':').unwrap_or(raw_fmt);
    if fmt.is_empty() || fmt.len() > 300 {
        return String::new();
    }
    const MONTHS_LONG: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const MONTHS_SHORT: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const DAYS_LONG: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let p = utc_parts_from_ms(ts_ms);
    let year_str = format!("{:04}", p.year);
    let yy = year_str
        .get(year_str.len().saturating_sub(2)..)
        .unwrap_or(&year_str);
    let h12 = match p.hour % 12 {
        0 => 12,
        n => n,
    };
    let unix_secs = ts_ms.div_euclid(1000);
    let mut out = String::with_capacity(fmt.len() + 16);
    let mut i = 0usize;
    let bytes = fmt.as_bytes();
    while i < bytes.len() {
        let rest = &fmt[i..];
        if rest.starts_with("YYYY") {
            out.push_str(&year_str);
            i += 4;
        } else if rest.starts_with("MMMM") {
            out.push_str(MONTHS_LONG[(p.month - 1) as usize]);
            i += 4;
        } else if rest.starts_with("DDDD") {
            out.push_str(&p.yday.to_string());
            i += 4;
        } else if rest.starts_with("dddd") {
            out.push_str(DAYS_LONG[p.wday as usize]);
            i += 4;
        } else if rest.starts_with("MMM") {
            out.push_str(MONTHS_SHORT[(p.month - 1) as usize]);
            i += 3;
        } else if rest.starts_with("ddd") {
            out.push_str(DAYS_SHORT[p.wday as usize]);
            i += 3;
        } else if rest.starts_with("YY") {
            out.push_str(yy);
            i += 2;
        } else if rest.starts_with("MM") {
            out.push_str(&format!("{:02}", p.month));
            i += 2;
        } else if rest.starts_with("DD") {
            out.push_str(&format!("{:02}", p.day));
            i += 2;
        } else if rest.starts_with("HH") {
            out.push_str(&format!("{:02}", p.hour));
            i += 2;
        } else if rest.starts_with("hh") {
            out.push_str(&format!("{h12:02}"));
            i += 2;
        } else if rest.starts_with("mm") {
            out.push_str(&format!("{:02}", p.min));
            i += 2;
        } else if rest.starts_with("ss") {
            out.push_str(&format!("{:02}", p.sec));
            i += 2;
        } else if rest.starts_with('X') {
            out.push_str(&unix_secs.to_string());
            i += 1;
        } else if rest.starts_with('x') {
            out.push_str(&ts_ms.to_string());
            i += 1;
        } else if rest.starts_with('A') {
            out.push_str(if p.hour >= 12 { "PM" } else { "AM" });
            i += 1;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

// Matches RisuAI `#code` (`case 'normalize'` in parser.svelte.ts / RapidCBS).
fn normalize_code_block(raw: &str) -> String {
    let compact: String = raw
        .trim()
        .chars()
        .filter(|&c| c != '\n' && c != '\t')
        .collect();
    let chars: Vec<char> = compact.chars().collect();
    let mut out = String::with_capacity(compact.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            if chars[i + 1] == 'u' && i + 5 < chars.len() {
                let hex: String = chars[i + 2..i + 6].iter().collect();
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
            }
            match chars[i + 1] {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000C}'),
                'v' => out.push('\u{000B}'),
                'a' => out.push('\u{0007}'),
                'x' => out.push('\0'),
                other => out.push(other),
            }
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

pub(crate) fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn next_seeded_u64(seed: u64, counter: &mut u64, salt: u64) -> u64 {
    let c = *counter;
    *counter = counter.wrapping_add(1);
    splitmix64(seed ^ c.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ salt)
}

fn is_truthy(val: &str) -> bool {
    let t = val.trim().to_ascii_lowercase();
    t == "1" || t == "true"
}

fn to_f64(val: &str) -> Option<f64> {
    val.trim().parse::<f64>().ok()
}

pub(crate) fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return "0".into();
    }
    if (n.fract()).abs() < 1e-9
        && (-9_007_199_254_740_992.0..=9_007_199_254_740_992.0).contains(&n)
    {
        format!("{}", n.round() as i64)
    } else if (n.fract()).abs() < 1e-9 {
        format!("{n}")
    } else {
        let s = format!("{n:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn is_assistant_role(role: &str) -> bool {
    matches!(
        role.trim().to_ascii_lowercase().as_str(),
        "assistant" | "char" | "bot" | "model"
    )
}

fn is_user_role(role: &str) -> bool {
    role.trim().eq_ignore_ascii_case("user")
}

fn format_previous_chat_log(ctx: &CbsCtx<'_>, limit: Option<usize>) -> String {
    let mut rows: Vec<(&str, &str)> = ctx
        .env
        .chat_history
        .iter()
        .map(|m| (m.role.as_str(), m.content.as_str()))
        .collect();
    if !ctx.env.current_message.is_empty() {
        rows.push(("user", ctx.env.current_message));
    }
    let slice = match limit {
        Some(n) if n < rows.len() => &rows[rows.len() - n..],
        _ => &rows[..],
    };
    slice
        .iter()
        .map(|(role, content)| {
            let speaker = if is_user_role(role) {
                ctx.env.user_name
            } else if is_assistant_role(role) {
                ctx.env.char_name
            } else {
                "System"
            };
            format!("{speaker}: {content}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn eval_dice_expr(spec: &str, seed: u64, counter: &mut u64) -> i64 {
    let trimmed = spec.trim().to_ascii_lowercase();
    let (count, sides) = if trimmed.is_empty() {
        (1u32, 20u64)
    } else if let Some((lhs, rhs)) = trimmed.split_once('d') {
        let n = if lhs.trim().is_empty() {
            1
        } else {
            lhs.trim().parse::<u32>().unwrap_or(1)
        }
        .clamp(1, 100);
        let m = rhs.trim().parse::<u64>().unwrap_or(20).clamp(1, 100_000);
        (n, m)
    } else {
        let m = trimmed.parse::<u64>().unwrap_or(20).clamp(1, 100_000);
        (1, m)
    };
    let eff_seed = if seed == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        seed
    };
    let mut total = 0i64;
    for _ in 0..count {
        total += (next_seeded_u64(eff_seed, counter, 0x4449_4345) % sides + 1) as i64;
    }
    total
}

fn eval_rollp_expr(spec: &str, seed: u64, char_name: &str, chat_len: usize) -> String {
    let trimmed = spec.trim();
    let (num, sides) = if let Some((l, r)) = trimmed.split_once(['d', 'D']) {
        let n = if l.trim().is_empty() {
            Some(1i64)
        } else {
            l.trim().parse::<i64>().ok()
        };
        let s = if r.trim().is_empty() {
            Some(6i64)
        } else {
            r.trim().parse::<i64>().ok()
        };
        match (n, s) {
            (Some(n), Some(s)) if n >= 1 && s >= 1 => (n.min(1_000) as u64, s.min(100_000) as u64),
            _ => return "NaN".into(),
        }
    } else {
        match trimmed.parse::<i64>() {
            Ok(s) if s >= 1 => (1u64, s.min(100_000) as u64),
            _ => return "NaN".into(),
        }
    };

    let mut base_hash: u64 = 0xcbf2_9ce4_8422_2325 ^ seed;
    for &b in char_name.as_bytes() {
        base_hash ^= b as u64;
        base_hash = base_hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut total = 0i64;
    for i in 0..num {
        let cid = (chat_len as u64).wrapping_add(i.wrapping_mul(15));
        let h = splitmix64(base_hash ^ cid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        total += (h % sides + 1) as i64;
    }
    total.to_string()
}

fn json_val_to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_json_array(raw: &str) -> Vec<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
        return arr;
    }
    if trimmed.contains("::") {
        return trimmed
            .split("::")
            .map(|s| Value::String(s.trim().to_string()))
            .filter(|v| !v.as_str().unwrap_or("").is_empty())
            .collect();
    }
    trimmed
        .split(',')
        .map(|s| Value::String(s.trim().to_string()))
        .filter(|v| !v.as_str().unwrap_or("").is_empty())
        .collect()
}

fn parse_json_object(raw: &str) -> Map<String, Value> {
    let trimmed = raw.trim();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return map;
    }
    Map::new()
}

fn trim_when_branch(s: &str, keep: bool) -> &str {
    if keep {
        return s;
    }
    let s = s.strip_prefix('\n').unwrap_or(s);
    s.strip_suffix('\n').unwrap_or(s)
}

fn eval_single_comparison(expr: &str) -> Option<bool> {
    for (op, cmp_fn) in [
        (
            ">=",
            (|a: &str, b: &str| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x >= y,
                _ => a >= b,
            }) as fn(&str, &str) -> bool,
        ),
        (
            "<=",
            (|a, b| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x <= y,
                _ => a <= b,
            }) as fn(&str, &str) -> bool,
        ),
        ("!=", (|a, b| a.trim() != b.trim()) as fn(&str, &str) -> bool),
        ("==", (|a, b| a.trim() == b.trim()) as fn(&str, &str) -> bool),
        (
            ">",
            (|a, b| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x > y,
                _ => a > b,
            }) as fn(&str, &str) -> bool,
        ),
        (
            "<",
            (|a, b| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x < y,
                _ => a < b,
            }) as fn(&str, &str) -> bool,
        ),
    ] {
        if let Some((lhs, rhs)) = expr.split_once(op) {
            return Some(cmp_fn(lhs.trim(), rhs.trim()));
        }
    }
    None
}

fn lookup_toggle<'a>(ctx: &'a CbsCtx<'_>, key: &str) -> &'a str {
    ctx.toggles
        .get(key)
        .or_else(|| ctx.vars.get(&format!("toggle_{key}")))
        .map(|s| s.as_str())
        .unwrap_or("")
}

fn eval_segments_joined_refs(
    text: &str,
    segs: &[&MacroSegment],
    ctx: &mut CbsCtx<'_>,
) -> String {
    segs.iter()
        .map(|s| eval_segment(text, s, ctx))
        .collect::<Vec<_>>()
        .join("::")
}

fn eval_when_segments(text: &str, segs: &[&MacroSegment], ctx: &mut CbsCtx<'_>) -> bool {
    if segs.is_empty() {
        return false;
    }

    for (idx, seg) in segs.iter().enumerate() {
        if idx > 0
            && idx + 1 < segs.len()
            && segment_is_plain_ident(seg)
            && seg.span.slice(text).trim().eq_ignore_ascii_case("or")
        {
            return eval_when_segments(text, &segs[..idx], ctx)
                || eval_when_segments(text, &segs[idx + 1..], ctx);
        }
    }
    for (idx, seg) in segs.iter().enumerate() {
        if idx > 0
            && idx + 1 < segs.len()
            && segment_is_plain_ident(seg)
            && seg.span.slice(text).trim().eq_ignore_ascii_case("and")
        {
            return eval_when_segments(text, &segs[..idx], ctx)
                && eval_when_segments(text, &segs[idx + 1..], ctx);
        }
    }

    if segment_is_plain_ident(segs[0]) {
        let first_tok = segs[0].span.slice(text).trim();
        if first_tok.eq_ignore_ascii_case("not") {
            return !eval_when_segments(text, &segs[1..], ctx);
        }
        if first_tok.eq_ignore_ascii_case("var") && segs.len() >= 2 {
            let key = eval_segment(text, segs[1], ctx);
            let val = lookup_chat_var_or_null(ctx, key.trim());
            return is_truthy(val);
        }
        if first_tok.eq_ignore_ascii_case("toggle") && segs.len() >= 2 {
            let key = eval_segment(text, segs[1], ctx);
            return is_truthy(lookup_toggle(ctx, key.trim()));
        }
    }

    if segs.len() >= 3 && segment_is_plain_ident(segs[1]) {
        let op = segs[1].span.slice(text).trim().to_ascii_lowercase();
        if matches!(
            op.as_str(),
            "is" | "==" | "isnot" | "!=" | ">" | "<" | ">=" | "<=" | "vis" | "visnot" | "tis"
                | "tisnot"
        ) {
            let lhs_raw = eval_segment(text, segs[0], ctx);
            let rhs_raw = eval_segments_joined_refs(text, &segs[2..], ctx);
            let lhs = lhs_raw.trim();
            let rhs = rhs_raw.trim();
            return match op.as_str() {
                "is" | "==" => lhs == rhs,
                "isnot" | "!=" => lhs != rhs,
                ">" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a > b,
                    _ => lhs > rhs,
                },
                "<" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a < b,
                    _ => lhs < rhs,
                },
                ">=" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a >= b,
                    _ => lhs >= rhs,
                },
                "<=" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a <= b,
                    _ => lhs <= rhs,
                },
                "vis" => lookup_chat_var_or_null(ctx, lhs).trim() == rhs,
                "visnot" => lookup_chat_var_or_null(ctx, lhs).trim() != rhs,
                "tis" => lookup_toggle(ctx, lhs).trim() == rhs,
                "tisnot" => lookup_toggle(ctx, lhs).trim() != rhs,
                _ => unreachable!(),
            };
        }
    }

    let evaluated = eval_segments_joined_refs(text, segs, ctx);
    eval_single_comparison(&evaluated).unwrap_or_else(|| is_truthy(&evaluated))
}

fn eval_calc_expr(
    expr: &str,
    vars: &BTreeMap<String, String>,
    default_vars: &BTreeMap<String, String>,
) -> f64 {
    let mut expanded = String::with_capacity(expr.len());
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j > i + 1 {
                let name: String = chars[i + 1..j].iter().collect();
                let val = vars
                    .get(&name)
                    .or_else(|| default_vars.get(&name))
                    .and_then(|s| to_f64(s))
                    .unwrap_or(0.0);
                expanded.push_str(&val.to_string());
                i = j;
                continue;
            }
        }
        expanded.push(chars[i]);
        i += 1;
    }

    struct CalcParser<'a> {
        bytes: &'a [u8],
        pos: usize,
        depth: usize,
    }
    impl<'a> CalcParser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn parse_expr(&mut self) -> f64 {
            if self.depth >= MAX_CALC_DEPTH {
                return 0.0;
            }
            self.depth += 1;
            let mut val = self.parse_term();
            loop {
                self.skip_ws();
                if self.pos >= self.bytes.len() {
                    break;
                }
                match self.bytes[self.pos] {
                    b'+' => {
                        self.pos += 1;
                        val += self.parse_term();
                    }
                    b'-' => {
                        self.pos += 1;
                        val -= self.parse_term();
                    }
                    _ => break,
                }
            }
            self.depth -= 1;
            val
        }
        fn parse_term(&mut self) -> f64 {
            let mut val = self.parse_factor();
            loop {
                self.skip_ws();
                if self.pos >= self.bytes.len() {
                    break;
                }
                match self.bytes[self.pos] {
                    b'*' => {
                        self.pos += 1;
                        val *= self.parse_factor();
                    }
                    b'/' => {
                        self.pos += 1;
                        let rhs = self.parse_factor();
                        val = if rhs.abs() < 1e-12 { 0.0 } else { val / rhs };
                    }
                    b'%' => {
                        self.pos += 1;
                        let rhs = self.parse_factor();
                        val = if rhs.abs() < 1e-12 { 0.0 } else { val % rhs };
                    }
                    _ => break,
                }
            }
            val
        }
        fn parse_factor(&mut self) -> f64 {
            if self.depth >= MAX_CALC_DEPTH {
                return 0.0;
            }
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                return 0.0;
            }
            if self.bytes[self.pos] == b'-' {
                self.pos += 1;
                self.depth += 1;
                let v = -self.parse_factor();
                self.depth -= 1;
                return v;
            }
            if self.bytes[self.pos] == b'+' {
                self.pos += 1;
                self.depth += 1;
                let v = self.parse_factor();
                self.depth -= 1;
                return v;
            }
            if self.bytes[self.pos] == b'(' {
                self.pos += 1;
                let v = self.parse_expr();
                self.skip_ws();
                if self.pos < self.bytes.len() && self.bytes[self.pos] == b')' {
                    self.pos += 1;
                }
                return v;
            }
            let start = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'.')
            {
                self.pos += 1;
            }
            std::str::from_utf8(&self.bytes[start..self.pos])
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
        }
    }

    let mut parser = CalcParser {
        bytes: expanded.as_bytes(),
        pos: 0,
        depth: 0,
    };
    parser.parse_expr()
}

fn contains_ascii_ci(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() || nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

// Rewrites legacy V1/V2 `<user>`, `<char>`, `<bot>` tags to `{{...}}` unless a matching XML closer exists.
fn rewrite_legacy_angle_placeholders(text: &str) -> Cow<'_, str> {
    if !text.contains('<') {
        return Cow::Borrowed(text);
    }
    let has_close_user = contains_ascii_ci(text, "</user>");
    let has_close_char = contains_ascii_ci(text, "</char>");
    let has_close_bot = contains_ascii_ci(text, "</bot>");

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out: Option<String> = None;
    let mut last = 0usize;
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            let replacement = if !has_close_user
                && i + 6 <= len
                && bytes[i..i + 6].eq_ignore_ascii_case(b"<user>")
            {
                Some((6usize, "{{user}}"))
            } else if !has_close_char
                && i + 6 <= len
                && bytes[i..i + 6].eq_ignore_ascii_case(b"<char>")
            {
                Some((6usize, "{{char}}"))
            } else if !has_close_bot
                && i + 5 <= len
                && bytes[i..i + 5].eq_ignore_ascii_case(b"<bot>")
            {
                Some((5usize, "{{bot}}"))
            } else {
                None
            };
            if let Some((tag_len, rep)) = replacement {
                let buf = out.get_or_insert_with(|| String::with_capacity(text.len() + 16));
                buf.push_str(&text[last..i]);
                buf.push_str(rep);
                i += tag_len;
                last = i;
                continue;
            }
        }
        i += 1;
    }

    match out {
        Some(mut buf) => {
            buf.push_str(&text[last..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(text),
    }
}

fn eval_variadic_or_array(
    text: &str,
    arg_segs: &[MacroSegment],
    ctx: &mut CbsCtx<'_>,
) -> Vec<String> {
    if arg_segs.is_empty() {
        return Vec::new();
    }
    if arg_segs.len() > 1 {
        return arg_segs
            .iter()
            .map(|s| eval_segment(text, s, ctx))
            .collect();
    }
    let single = eval_segment(text, &arg_segs[0], ctx);
    let trimmed = single.trim();
    if trimmed.starts_with('[') {
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
            return arr.iter().map(json_val_to_str).collect();
        }
    }
    vec![single]
}

fn eval_segment(text: &str, seg: &MacroSegment, ctx: &mut CbsCtx<'_>) -> String {
    eval_cbs_nodes(text, &seg.nodes, ctx)
}

fn eval_segments_joined(text: &str, segs: &[MacroSegment], ctx: &mut CbsCtx<'_>) -> String {
    segs.iter()
        .map(|s| eval_segment(text, s, ctx))
        .collect::<Vec<_>>()
        .join("::")
}

fn eval_branch_nodes(
    text: &str,
    nodes: &[CbsNode],
    keep: bool,
    ctx: &mut CbsCtx<'_>,
    out: &mut String,
) {
    if nodes.is_empty() {
        return;
    }
    if keep {
        for node in nodes {
            eval_single_node(text, node, ctx, out);
        }
        return;
    }
    if nodes.len() == 1 {
        if let CbsNode::Text { span } = &nodes[0] {
            out.push_str(trim_when_branch(span.slice(text), false));
        } else {
            eval_single_node(text, &nodes[0], ctx, out);
        }
        return;
    }
    match &nodes[0] {
        CbsNode::Text { span } => {
            let s = span.slice(text);
            out.push_str(s.strip_prefix('\n').unwrap_or(s));
        }
        other => eval_single_node(text, other, ctx, out),
    }
    for node in &nodes[1..nodes.len() - 1] {
        eval_single_node(text, node, ctx, out);
    }
    match &nodes[nodes.len() - 1] {
        CbsNode::Text { span } => {
            let s = span.slice(text);
            out.push_str(s.strip_suffix('\n').unwrap_or(s));
        }
        other => eval_single_node(text, other, ctx, out),
    }
}

fn eval_single_node(text: &str, node: &CbsNode, ctx: &mut CbsCtx<'_>, out: &mut String) {
    if ctx.force_return.is_some() {
        return;
    }
    ctx.steps = ctx.steps.saturating_add(1);
    if ctx.steps > MAX_CBS_EVAL_STEPS
        || ctx.depth >= MAX_CBS_EVAL_DEPTH
        || out.len() >= MAX_CBS_OUTPUT_BYTES
    {
        return;
    }
    match node {
        CbsNode::Text { span } => out.push_str(span.slice(text)),
        CbsNode::Comment { .. } => {}
        CbsNode::StrayCloser { span, .. } | CbsNode::StrayElse { span } => {
            out.push_str(span.slice(text));
        }
        CbsNode::Block {
            kind,
            open_span,
            open_inner_span,
            header_segments,
            then_body,
            then_span,
            else_body,
            else_body_span,
            close_span,
            ..
        } => {
            if close_span.is_none() {
                out.push_str(open_span.slice(text));
                out.push_str(then_span.slice(text));
                if let Some(eb) = else_body_span {
                    out.push_str(eb.slice(text));
                }
                return;
            }
            let inner = open_inner_span.slice(text).trim();
            match kind.as_str() {
                "puredisplay" | "escape" => {
                    let keep = inner.to_ascii_lowercase().contains("::keep");
                    out.push_str(trim_when_branch(then_span.slice(text), keep));
                }
                "when" | "if" => {
                    let mut keep =
                        kind == "if" && inner.to_ascii_lowercase().starts_with("#if_pure");
                    let mut legacy = kind == "if";
                    let cond_ok = if header_segments.len() <= 1 {
                        let after_head = inner
                            .split_once(char::is_whitespace)
                            .map(|(_, r)| r.trim())
                            .unwrap_or("");
                        if after_head.is_empty() {
                            false
                        } else {
                            let evaluated = eval_cbs_with_ctx(after_head, ctx);
                            eval_single_comparison(&evaluated)
                                .unwrap_or_else(|| is_truthy(&evaluated))
                        }
                    } else {
                        let mut cond_segs: Vec<&MacroSegment> =
                            Vec::with_capacity(header_segments.len() - 1);
                        for seg in &header_segments[1..] {
                            if segment_is_plain_ident(seg) {
                                let trimmed = seg.span.slice(text).trim();
                                if trimmed.eq_ignore_ascii_case("keep") {
                                    keep = true;
                                    continue;
                                }
                                if trimmed.eq_ignore_ascii_case("legacy") {
                                    legacy = true;
                                    continue;
                                }
                            }
                            cond_segs.push(seg);
                        }
                        eval_when_segments(text, &cond_segs, ctx)
                    };
                    if cond_ok {
                        eval_branch_nodes(text, then_body, keep || legacy, ctx, out);
                    } else if !legacy {
                        if let Some(eb_nodes) = else_body {
                            eval_branch_nodes(text, eb_nodes, keep, ctx, out);
                        }
                    }
                }
                "each" => {
                    let keep = inner.to_ascii_lowercase().contains("::keep");
                    let spec = inner
                        .split_once(char::is_whitespace)
                        .map(|(_, r)| r.trim())
                        .unwrap_or("");
                    let (list_expr, var_name) = spec
                        .rsplit_once(" as ")
                        .map(|(a, b)| (a.trim(), b.trim()))
                        .unwrap_or((spec, ""));
                    let evaluated_list = eval_cbs_with_ctx(list_expr, ctx);
                    let items: Vec<String> = parse_json_array(&evaluated_list)
                        .into_iter()
                        .map(|v| json_val_to_str(&v))
                        .collect();
                    let prev_default = ctx.default_slot.clone();
                    let prev_named = if !var_name.is_empty() {
                        ctx.slots.get(var_name).cloned()
                    } else {
                        None
                    };
                    for item in items.into_iter().take(8_192) {
                        if ctx.steps > MAX_CBS_EVAL_STEPS || out.len() >= MAX_CBS_OUTPUT_BYTES {
                            break;
                        }
                        ctx.default_slot = item.clone();
                        if !var_name.is_empty() {
                            ctx.slots.insert(var_name.to_string(), item);
                        }
                        eval_branch_nodes(text, then_body, keep, ctx, out);
                    }
                    ctx.default_slot = prev_default;
                    if !var_name.is_empty() {
                        if let Some(v) = prev_named {
                            ctx.slots.insert(var_name.to_string(), v);
                        } else {
                            ctx.slots.remove(var_name);
                        }
                    }
                }
                "code" => {
                    let mut sink = String::new();
                    for node in then_body {
                        eval_single_node(text, node, ctx, &mut sink);
                        if ctx.force_return.is_some() {
                            return;
                        }
                    }
                    let normalized = normalize_code_block(&sink);
                    if !normalized.is_empty() {
                        out.push_str(&normalized);
                    }
                }
                "func" => {
                    if let Some(func_name) = inner.split_whitespace().nth(1) {
                        if !func_name.is_empty() {
                            ctx.functions.insert(
                                func_name.to_string(),
                                then_span.slice(text).trim().to_string(),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        CbsNode::Macro {
            span,
            inner_span,
            segments,
            closed,
        } => {
            if !closed {
                out.push_str(span.slice(text));
                return;
            }
            if segments.len() <= 1 {
                let norm = normalize_fn(inner_span.slice(text));
                match norm.as_str() {
                    "char" | "bot" => out.push_str(ctx.env.char_name),
                    "user" => out.push_str(ctx.env.user_name),
                    "blank" | "noop" | "none" => {}
                    "br" | "newline" | "cbr" | "cnl" | "cnewline" => out.push('\n'),
                    "space" => out.push(' '),
                    "decbo" | "bo" => out.push('{'),
                    "decbc" | "bc" => out.push('}'),
                    "debo" | "(" => out.push('('),
                    "debc" | ")" => out.push(')'),
                    "deabo" | "<" => out.push_str("&lt;"),
                    "deabc" | ">" => out.push_str("&gt;"),
                    "dec" | ":" => out.push(':'),
                    ";" => out.push(';'),
                    "slot" => out.push_str(&ctx.default_slot),
                    "rollp" | "rollpick" => out.push('1'),
                    "lastmessage" => {
                        if !ctx.env.current_message.is_empty() {
                            out.push_str(ctx.env.current_message);
                        } else if let Some(last) = ctx.env.chat_history.last() {
                            out.push_str(&last.content);
                        }
                    }
                    "lastcharmessage" | "previouscharchat" => {
                        if let Some(last) = ctx
                            .env
                            .chat_history
                            .iter()
                            .rev()
                            .find(|m| is_assistant_role(&m.role))
                        {
                            out.push_str(&last.content);
                        } else if !ctx.env.first_message.is_empty() {
                            out.push_str(ctx.env.first_message);
                        }
                    }
                    "lastusermessage" | "previoususerchat" => {
                        if !ctx.env.current_message.is_empty() {
                            out.push_str(ctx.env.current_message);
                        } else if let Some(last) = ctx
                            .env
                            .chat_history
                            .iter()
                            .rev()
                            .find(|m| is_user_role(&m.role))
                        {
                            out.push_str(&last.content);
                        }
                    }
                    "chatindex" | "messageindex" | "lastmessageid" | "lastmessageindex" => {
                        let total = ctx.env.chat_history.len()
                            + usize::from(!ctx.env.current_message.is_empty());
                        out.push_str(&total.saturating_sub(1).to_string());
                    }
                    "previouschatlog" => {
                        out.push_str(&format_previous_chat_log(ctx, None));
                    }
                    "chardesc" | "description" => out.push_str(ctx.env.char_desc),
                    "persona" | "userpersona" => out.push_str(ctx.env.persona),
                    "exampledialogue" | "examplemessage" => out.push_str(ctx.env.example_message),
                    "mainprompt" | "systemprompt" => out.push_str(ctx.env.main_prompt),
                    "globalnote" | "systemnote" | "ujb" => out.push_str(ctx.env.global_note),
                    "jb" | "jailbreak" => out.push_str(ctx.env.jailbreak),
                    "authornote" => out.push_str(ctx.env.author_note),
                    "charpersona" | "personality" => {
                        // A card field can reference itself through another field or an alias.
                        let field = std::mem::take(&mut ctx.env.personality);
                        out.push_str(&eval_cbs_with_ctx(field, ctx));
                        ctx.env.personality = field;
                    }
                    "scenario" => {
                        let field = std::mem::take(&mut ctx.env.scenario);
                        out.push_str(&eval_cbs_with_ctx(field, ctx));
                        ctx.env.scenario = field;
                    }
                    "isfirstmsg" | "isfirstmessage" => {
                        let first =
                            ctx.env.chat_history.is_empty() && ctx.env.current_message.is_empty();
                        out.push_str(if first { "1" } else { "0" });
                    }
                    "firstmsgindex" | "firstmessageindex" => {
                        out.push_str(&ctx.env.fm_index.to_string());
                    }
                    "jbtoggled" => {
                        let on = ctx.env.jailbreak_toggle || !ctx.env.jailbreak.is_empty();
                        out.push_str(if on { "1" } else { "0" });
                    }
                    "prefillsupported" => {
                        let supported = ctx
                            .env
                            .ai_model
                            .to_ascii_lowercase()
                            .starts_with("claude");
                        out.push_str(if supported { "1" } else { "0" });
                    }
                    "assetlist" => {
                        out.push_str(
                            &serde_json::to_string(ctx.env.asset_names)
                                .unwrap_or_else(|_| "[]".into()),
                        );
                    }
                    "messageunixtimearray" => {
                        let times: Vec<String> = ctx
                            .env
                            .chat_history
                            .iter()
                            .filter_map(|m| m.time.map(|t| t.to_string()))
                            .collect();
                        out.push_str(
                            &serde_json::to_string(&times).unwrap_or_else(|_| "[]".into()),
                        );
                    }
                    "date" => {
                        let p = utc_parts_from_ms((ctx.env.unix_time as i64).saturating_mul(1000));
                        out.push_str(&format!("{}-{}-{}", p.year, p.month, p.day));
                    }
                    "time" => {
                        let p = utc_parts_from_ms((ctx.env.unix_time as i64).saturating_mul(1000));
                        out.push_str(&format!("{}:{}:{}", p.hour, p.min, p.sec));
                    }
                    "isodate" => {
                        let p = utc_parts_from_ms((ctx.env.unix_time as i64).saturating_mul(1000));
                        out.push_str(&format!("{:04}-{:02}-{:02}", p.year, p.month, p.day));
                    }
                    "isotime" => {
                        let p = utc_parts_from_ms((ctx.env.unix_time as i64).saturating_mul(1000));
                        out.push_str(&format!("{:02}:{:02}:{:02}", p.hour, p.min, p.sec));
                    }
                    "role" => {
                        out.push_str(if ctx.env.chat_role.is_empty() {
                            "char"
                        } else {
                            ctx.env.chat_role
                        });
                    }
                    "triggerid" => out.push_str("null"),
                    "unixtime" => out.push_str(&ctx.env.unix_time.to_string()),
                    "model" | "axmodel" => out.push_str(ctx.env.ai_model),
                    "maxcontext" => out.push_str(&ctx.env.max_context.to_string()),
                    "roll" | "dice" => {
                        let val = eval_dice_expr("1d20", ctx.env.seed, ctx.env.call_counter);
                        out.push_str(&val.to_string());
                    }
                    "makearray" | "array" => out.push_str("[]"),
                    "makedict" | "dict" => out.push_str("{}"),
                    _ => out.push_str(span.slice(text)),
                }
                return;
            }

            let norm = normalize_fn(segments[0].span.slice(text));
            match norm.as_str() {
                "getvar" | "var" => {
                    let key = eval_segment(text, &segments[1], ctx);
                    out.push_str(lookup_chat_var_or_null(ctx, key.trim()));
                }
                "gettempvar" | "tempvar" => {
                    let key = eval_segment(text, &segments[1], ctx);
                    if let Some(val) = ctx.temp_vars.get(key.trim()) {
                        out.push_str(val);
                    }
                }
                "getglobalvar" => {
                    // Upstream RisuAI returns "null" when a global variable / toggle is unset.
                    let key = eval_segment(text, &segments[1], ctx);
                    let k = key.trim();
                    let found = if let Some(stripped) = k.strip_prefix("toggle_") {
                        ctx.toggles
                            .get(stripped)
                            .or_else(|| ctx.toggles.get(k))
                            .or_else(|| ctx.vars.get(k))
                    } else {
                        ctx.toggles.get(k).or_else(|| ctx.vars.get(k))
                    };
                    match found {
                        Some(val) => out.push_str(val),
                        None => out.push_str("null"),
                    }
                }
                "setvar" => {
                    let k = eval_segment(text, &segments[1], ctx);
                    let key = k.trim();
                    if segments.len() == 2 {
                        // Omitted value (`{{setvar::x}}`) clears the chat override so defaultVariables apply.
                        ctx.vars.remove(key);
                    } else {
                        let v = eval_segments_joined(text, &segments[2..], ctx);
                        let val = v.trim();
                        if val.len() <= MAX_CBS_OUTPUT_BYTES {
                            ctx.vars.insert(key.to_string(), val.to_string());
                        }
                    }
                }
                "settempvar" => {
                    let k = eval_segment(text, &segments[1], ctx);
                    let key = k.trim();
                    if segments.len() == 2 {
                        ctx.temp_vars.remove(key);
                    } else {
                        let v = eval_segments_joined(text, &segments[2..], ctx);
                        let val = v.trim();
                        if val.len() <= MAX_CBS_OUTPUT_BYTES {
                            ctx.temp_vars.insert(key.to_string(), val.to_string());
                        }
                    }
                }
                "setdefaultvar" => {
                    let k = eval_segment(text, &segments[1], ctx);
                    let key = k.trim().to_string();
                    let is_unset = lookup_chat_var(ctx, &key)
                        .is_none_or(|cur| cur.is_empty() || cur == "null");
                    if is_unset {
                        if segments.len() == 2 {
                            ctx.vars.remove(&key);
                        } else {
                            let v = eval_segments_joined(text, &segments[2..], ctx);
                            ctx.vars.insert(key, v.trim().to_string());
                        }
                    }
                }
                "addvar" if segments.len() >= 3 => {
                    let k = eval_segment(text, &segments[1], ctx);
                    let v = eval_segment(text, &segments[2], ctx);
                    let key = k.trim().to_string();
                    let cur = lookup_chat_var(ctx, &key)
                        .and_then(to_f64)
                        .unwrap_or(0.0);
                    let delta = to_f64(&v).unwrap_or(0.0);
                    ctx.vars.insert(key, format_number(cur + delta));
                }
                "return" => {
                    let v = eval_segments_joined(text, &segments[1..], ctx);
                    ctx.force_return = Some(v);
                }
                "call" => {
                    let args: Vec<String> = segments[1..]
                        .iter()
                        .map(|s| eval_segment(text, s, ctx))
                        .collect();
                    let func_name = args.first().map(|s| s.trim()).unwrap_or("");
                    if let Some(body) = ctx.functions.get(func_name).cloned() {
                        if ctx.call_stack >= MAX_CBS_CALL_STACK {
                            out.push_str("ERROR: Call stack limit reached");
                        } else {
                            let mut expanded = body;
                            for (i, arg_val) in args.iter().enumerate() {
                                expanded = expanded.replace(&format!("{{{{arg::{i}}}}}"), arg_val);
                            }
                            ctx.call_stack += 1;
                            let res = eval_cbs_with_ctx(&expanded, ctx);
                            ctx.call_stack -= 1;
                            if let Some(ret) = ctx.force_return.take() {
                                out.push_str(&ret);
                            } else {
                                out.push_str(&res);
                            }
                        }
                    } else {
                        out.push_str(span.slice(text));
                    }
                }
                "date" | "datetimeformat" | "time" => {
                    let fmt = eval_segment(text, &segments[1], ctx);
                    let ts_ms = segments
                        .get(2)
                        .and_then(|s| eval_segment(text, s, ctx).trim().parse::<f64>().ok())
                        .filter(|n| n.is_finite() && *n != 0.0)
                        .map(|n| n.trunc() as i64)
                        .unwrap_or_else(|| (ctx.env.unix_time as i64).saturating_mul(1000));
                    out.push_str(&format_risu_datetime(&fmt, ts_ms));
                }
                "metadata" => {
                    let key = eval_segment(text, &segments[1], ctx)
                        .trim()
                        .to_ascii_lowercase();
                    match key.as_str() {
                        "version" => out.push_str("2026.12.240"),
                        "major" | "majorver" | "majorversion" => out.push_str("2026"),
                        "language" | "locale" | "lang" => out.push_str("ko"),
                        "maxcontext" => out.push_str(&ctx.env.max_context.to_string()),
                        "modelname" | "modelshortname" | "modelinternalid" => {
                            out.push_str(ctx.env.ai_model);
                        }
                        "mobile" | "node" => out.push('0'),
                        "local" => out.push('1'),
                        "risutype" => out.push_str("local"),
                        "imateapot" => out.push('🫖'),
                        _ => out.push_str(&format!("Error: {key} is not a valid metadata key.")),
                    }
                }
                "moduleenabled" => {
                    out.push('0');
                }
                "slot" => {
                    let key = eval_segment(text, &segments[1], ctx);
                    if let Some(v) = ctx.slots.get(key.trim()) {
                        out.push_str(v);
                    } else {
                        out.push_str(&ctx.default_slot);
                    }
                }
                "previouschatlog" => {
                    let raw = eval_segment(text, &segments[1], ctx);
                    let limit = raw.trim().parse::<usize>().ok();
                    out.push_str(&format_previous_chat_log(ctx, limit));
                }
                "space" => {
                    let raw = eval_segment(text, &segments[1], ctx);
                    let count = raw.trim().parse::<usize>().unwrap_or(1).min(256);
                    for _ in 0..count {
                        out.push(' ');
                    }
                }
                "cbr" | "cnl" | "cnewline" => {
                    let raw = eval_segment(text, &segments[1], ctx);
                    let count = if raw.trim().is_empty() {
                        1
                    } else {
                        raw.trim().parse::<usize>().unwrap_or(1).min(256)
                    };
                    for _ in 0..count {
                        out.push('\n');
                    }
                }
                "noop" | "comment" | "declare" => {}
                "button" => {
                    let label = eval_segment(text, &segments[1], ctx);
                    let trig = segments
                        .get(2)
                        .map(|s| eval_segment(text, s, ctx))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "<button class=\"button-default\" risu-trigger=\"{trig}\">{label}</button>"
                    ));
                }
                "equal" => {
                    let a = eval_segment(text, &segments[1], ctx);
                    let b = segments
                        .get(2)
                        .map(|s| eval_segment(text, s, ctx))
                        .unwrap_or_default();
                    out.push_str(if a.trim() == b.trim() { "1" } else { "0" });
                }
                "notequal" => {
                    let a = eval_segment(text, &segments[1], ctx);
                    let b = segments
                        .get(2)
                        .map(|s| eval_segment(text, s, ctx))
                        .unwrap_or_default();
                    out.push_str(if a.trim() != b.trim() { "1" } else { "0" });
                }
                "greater" => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let b = segments
                        .get(2)
                        .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                        .unwrap_or(0.0);
                    out.push_str(if a > b { "1" } else { "0" });
                }
                "less" => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let b = segments
                        .get(2)
                        .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                        .unwrap_or(0.0);
                    out.push_str(if a < b { "1" } else { "0" });
                }
                "greaterequal" => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let b = segments
                        .get(2)
                        .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                        .unwrap_or(0.0);
                    out.push_str(if a >= b { "1" } else { "0" });
                }
                "lessequal" => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let b = segments
                        .get(2)
                        .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                        .unwrap_or(0.0);
                    out.push_str(if a <= b { "1" } else { "0" });
                }
                "and" => {
                    let ok = segments[1..]
                        .iter()
                        .all(|s| is_truthy(&eval_segment(text, s, ctx)));
                    out.push_str(if ok { "1" } else { "0" });
                }
                "or" => {
                    let ok = segments[1..]
                        .iter()
                        .any(|s| is_truthy(&eval_segment(text, s, ctx)));
                    out.push_str(if ok { "1" } else { "0" });
                }
                "all" => {
                    let items = eval_variadic_or_array(text, &segments[1..], ctx);
                    let ok = !items.is_empty() && items.iter().all(|v| is_truthy(v));
                    out.push_str(if ok { "1" } else { "0" });
                }
                "any" => {
                    let items = eval_variadic_or_array(text, &segments[1..], ctx);
                    let ok = items.iter().any(|v| is_truthy(v));
                    out.push_str(if ok { "1" } else { "0" });
                }
                "not" => {
                    let v = eval_segment(text, &segments[1], ctx);
                    out.push_str(if is_truthy(&v) { "0" } else { "1" });
                }
                "?" => {
                    let cond = eval_segment(text, &segments[1], ctx);
                    let chosen = if is_truthy(&cond) {
                        segments.get(2)
                    } else {
                        segments.get(3)
                    };
                    if let Some(s) = chosen {
                        out.push_str(&eval_segment(text, s, ctx));
                    }
                }
                "calc" => {
                    let expr = eval_segments_joined(text, &segments[1..], ctx);
                    let val = eval_calc_expr(&expr, ctx.vars, ctx.env.default_vars);
                    out.push_str(&format_number(val));
                }
                "roll" | "dice" => {
                    let spec = eval_segment(text, &segments[1], ctx);
                    let val = eval_dice_expr(&spec, ctx.env.seed, ctx.env.call_counter);
                    out.push_str(&val.to_string());
                }
                "rollp" | "rollpick" => {
                    let spec = eval_segment(text, &segments[1], ctx);
                    let chat_len = ctx.env.chat_history.len()
                        + usize::from(!ctx.env.current_message.is_empty());
                    let val = eval_rollp_expr(&spec, ctx.env.seed, ctx.env.char_name, chat_len);
                    out.push_str(&val);
                }
                "randint" if segments.len() >= 3 => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx))
                        .map(|n| n.round() as i64)
                        .unwrap_or(0);
                    let b = to_f64(&eval_segment(text, &segments[2], ctx))
                        .map(|n| n.round() as i64)
                        .unwrap_or(0);
                    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                    let eff_seed = if ctx.env.seed == 0 {
                        0x9E37_79B9_7F4A_7C15
                    } else {
                        ctx.env.seed
                    };
                    let span = (hi as i128) - (lo as i128) + 1;
                    let pick = if span <= 1 {
                        lo
                    } else {
                        let offset = (next_seeded_u64(eff_seed, ctx.env.call_counter, 0x5249_4E54)
                            as u128)
                            % (span as u128);
                        (lo as i128 + offset as i128) as i64
                    };
                    out.push_str(&pick.to_string());
                }
                "round" => {
                    let n = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    out.push_str(&format_number(n.round()));
                }
                "floor" => {
                    let n = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    out.push_str(&format_number(n.floor()));
                }
                "ceil" => {
                    let n = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    out.push_str(&format_number(n.ceil()));
                }
                "abs" => {
                    let n = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    out.push_str(&format_number(n.abs()));
                }
                "tonumber" => {
                    let n = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    out.push_str(&format_number(n));
                }
                "min" => {
                    let vals: Vec<f64> = eval_variadic_or_array(text, &segments[1..], ctx)
                        .into_iter()
                        .map(|s| to_f64(&s).unwrap_or(0.0))
                        .collect();
                    let m = vals.into_iter().reduce(f64::min).unwrap_or(0.0);
                    out.push_str(&format_number(m));
                }
                "max" => {
                    let vals: Vec<f64> = eval_variadic_or_array(text, &segments[1..], ctx)
                        .into_iter()
                        .map(|s| to_f64(&s).unwrap_or(0.0))
                        .collect();
                    let m = vals.into_iter().reduce(f64::max).unwrap_or(0.0);
                    out.push_str(&format_number(m));
                }
                "sum" => {
                    let total: f64 = eval_variadic_or_array(text, &segments[1..], ctx)
                        .into_iter()
                        .map(|s| to_f64(&s).unwrap_or(0.0))
                        .sum();
                    out.push_str(&format_number(total));
                }
                "average" => {
                    let items = eval_variadic_or_array(text, &segments[1..], ctx);
                    if items.is_empty() {
                        out.push('0');
                    } else {
                        let total: f64 = items.iter().map(|s| to_f64(s).unwrap_or(0.0)).sum();
                        out.push_str(&format_number(total / items.len() as f64));
                    }
                }
                "remaind" if segments.len() >= 3 => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let b = to_f64(&eval_segment(text, &segments[2], ctx)).unwrap_or(0.0);
                    let r = if b.abs() < 1e-12 { 0.0 } else { a % b };
                    out.push_str(&format_number(r));
                }
                "fixnum" | "fixnumber" => {
                    let n = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let prec = segments
                        .get(2)
                        .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                        .map(|p| p.round().clamp(0.0, 20.0) as usize)
                        .unwrap_or(0);
                    out.push_str(&format!("{n:.prec$}"));
                }
                "pow" if segments.len() >= 3 => {
                    let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                    let b = to_f64(&eval_segment(text, &segments[2], ctx)).unwrap_or(0.0);
                    out.push_str(&format_number(a.powf(b)));
                }
                "random" | "pick" => {
                    let choices: Vec<String> = if segments.len() == 2 {
                        let evaluated = eval_segment(text, &segments[1], ctx);
                        if evaluated.contains(',') {
                            evaluated.split(',').map(String::from).collect()
                        } else {
                            vec![evaluated]
                        }
                    } else {
                        segments[1..]
                            .iter()
                            .map(|s| eval_segment(text, s, ctx))
                            .collect()
                    };
                    if !choices.is_empty() {
                        let idx = if ctx.env.seed == 0 {
                            0
                        } else {
                            (next_seeded_u64(ctx.env.seed, ctx.env.call_counter, 0x524E_4401)
                                as usize)
                                % choices.len()
                        };
                        out.push_str(&choices[idx]);
                    }
                }
                "trim" => {
                    out.push_str(eval_segments_joined(text, &segments[1..], ctx).trim());
                }
                "lower" => {
                    out.push_str(&eval_segments_joined(text, &segments[1..], ctx).to_lowercase());
                }
                "upper" => {
                    out.push_str(&eval_segments_joined(text, &segments[1..], ctx).to_uppercase());
                }
                "capitalize" => {
                    let s = eval_segments_joined(text, &segments[1..], ctx);
                    let mut chars = s.chars();
                    if let Some(first) = chars.next() {
                        for ch in first.to_uppercase() {
                            out.push(ch);
                        }
                        out.push_str(chars.as_str());
                    }
                }
                "reverse" => {
                    let s = eval_segments_joined(text, &segments[1..], ctx);
                    for ch in s.chars().rev() {
                        out.push(ch);
                    }
                }
                "replace" if segments.len() >= 4 => {
                    let src = eval_segment(text, &segments[1], ctx);
                    let from = eval_segment(text, &segments[2], ctx);
                    let to = eval_segment(text, &segments[3], ctx);
                    out.push_str(&src.replace(&from, &to));
                }
                "length" => {
                    let s = eval_segments_joined(text, &segments[1..], ctx);
                    out.push_str(&s.chars().count().to_string());
                }
                "contains" if segments.len() >= 3 => {
                    let hay = eval_segment(text, &segments[1], ctx);
                    let needle = eval_segment(text, &segments[2], ctx);
                    out.push_str(if hay.contains(&needle) { "1" } else { "0" });
                }
                "startswith" if segments.len() >= 3 => {
                    let hay = eval_segment(text, &segments[1], ctx);
                    let prefix = eval_segment(text, &segments[2], ctx);
                    out.push_str(if hay.starts_with(&prefix) { "1" } else { "0" });
                }
                "endswith" if segments.len() >= 3 => {
                    let hay = eval_segment(text, &segments[1], ctx);
                    let suffix = eval_segment(text, &segments[2], ctx);
                    out.push_str(if hay.ends_with(&suffix) { "1" } else { "0" });
                }
                "split" if segments.len() >= 3 => {
                    let src = eval_segment(text, &segments[1], ctx);
                    let sep = eval_segment(text, &segments[2], ctx);
                    let parts: Vec<String> = if sep.is_empty() {
                        src.chars().map(|c| c.to_string()).collect()
                    } else {
                        src.split(&sep).map(String::from).collect()
                    };
                    out.push_str(&serde_json::to_string(&parts).unwrap_or_else(|_| "[]".into()));
                }
                "join" if segments.len() >= 3 => {
                    let arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    let sep = eval_segment(text, &segments[2], ctx);
                    let joined = arr
                        .iter()
                        .map(json_val_to_str)
                        .collect::<Vec<_>>()
                        .join(&sep);
                    out.push_str(&joined);
                }
                "makearray" | "array" => {
                    let items: Vec<String> = segments[1..]
                        .iter()
                        .map(|s| eval_segment(text, s, ctx))
                        .collect();
                    out.push_str(&serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()));
                }
                "arraylength" => {
                    let arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    out.push_str(&arr.len().to_string());
                }
                "arrayelement" if segments.len() >= 3 => {
                    let arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    let idx_raw = to_f64(&eval_segment(text, &segments[2], ctx))
                        .map(|n| n.round() as isize)
                        .unwrap_or(0);
                    let resolved = if idx_raw < 0 {
                        (arr.len() as isize + idx_raw).try_into().ok()
                    } else {
                        Some(idx_raw as usize)
                    };
                    if let Some(el) = resolved.and_then(|i| arr.get(i)) {
                        out.push_str(&json_val_to_str(el));
                    }
                }
                "arraypush" if segments.len() >= 3 => {
                    let mut arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    let val = eval_segments_joined(text, &segments[2..], ctx);
                    arr.push(Value::String(val));
                    out.push_str(&serde_json::to_string(&arr).unwrap_or_else(|_| "[]".into()));
                }
                "arraypop" => {
                    let mut arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    arr.pop();
                    out.push_str(&serde_json::to_string(&arr).unwrap_or_else(|_| "[]".into()));
                }
                "arrayincludes" if segments.len() >= 3 => {
                    let arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    let needle = eval_segment(text, &segments[2], ctx);
                    let found = arr.iter().any(|v| json_val_to_str(v) == needle);
                    out.push_str(if found { "1" } else { "0" });
                }
                "range" => {
                    let (start, end, step) = if segments.len() == 2 {
                        let e = to_f64(&eval_segment(text, &segments[1], ctx))
                            .map(|n| n.round() as i64)
                            .unwrap_or(0);
                        (0i64, e, if e >= 0 { 1i64 } else { -1i64 })
                    } else if segments.len() == 3 {
                        let s = to_f64(&eval_segment(text, &segments[1], ctx))
                            .map(|n| n.round() as i64)
                            .unwrap_or(0);
                        let e = to_f64(&eval_segment(text, &segments[2], ctx))
                            .map(|n| n.round() as i64)
                            .unwrap_or(0);
                        (s, e, if e >= s { 1i64 } else { -1i64 })
                    } else {
                        let s = to_f64(&eval_segment(text, &segments[1], ctx))
                            .map(|n| n.round() as i64)
                            .unwrap_or(0);
                        let e = to_f64(&eval_segment(text, &segments[2], ctx))
                            .map(|n| n.round() as i64)
                            .unwrap_or(0);
                        let st = to_f64(&eval_segment(text, &segments[3], ctx))
                            .map(|n| n.round() as i64)
                            .unwrap_or(1);
                        (s, e, st)
                    };
                    let mut items: Vec<String> = Vec::new();
                    if step != 0 {
                        let mut cur = start;
                        while items.len() < 8_192 && ((step > 0 && cur < end) || (step < 0 && cur > end)) {
                            items.push(cur.to_string());
                            match cur.checked_add(step) {
                                Some(next) => cur = next,
                                None => break,
                            }
                        }
                    }
                    out.push_str(&serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()));
                }
                "filter" => {
                    let arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    let mode = segments
                        .get(2)
                        .map(|s| eval_segment(text, s, ctx).trim().to_ascii_lowercase())
                        .unwrap_or_default();
                    let mut seen = HashSet::new();
                    let filtered: Vec<String> = arr
                        .into_iter()
                        .map(|v| json_val_to_str(&v))
                        .filter(|s| match mode.as_str() {
                            "nonempty" => !s.is_empty(),
                            "unique" => seen.insert(s.clone()),
                            _ => !s.is_empty() && seen.insert(s.clone()),
                        })
                        .collect();
                    out.push_str(&serde_json::to_string(&filtered).unwrap_or_else(|_| "[]".into()));
                }
                "spread" => {
                    let arr = parse_json_array(&eval_segment(text, &segments[1], ctx));
                    let joined = arr
                        .iter()
                        .map(json_val_to_str)
                        .collect::<Vec<_>>()
                        .join("::");
                    out.push_str(&joined);
                }
                "makedict" | "dict" => {
                    let args: Vec<String> = segments[1..]
                        .iter()
                        .map(|s| eval_segment(text, s, ctx))
                        .collect();
                    let mut map = Map::new();
                    if !args.is_empty() && args.iter().all(|a| a.contains('=')) {
                        for item in args {
                            if let Some((k, v)) = item.split_once('=') {
                                map.insert(k.trim().to_string(), Value::String(v.to_string()));
                            }
                        }
                    } else {
                        let mut iter = args.into_iter();
                        while let Some(k) = iter.next() {
                            let v = iter.next().unwrap_or_default();
                            map.insert(k.trim().to_string(), Value::String(v));
                        }
                    }
                    out.push_str(&serde_json::to_string(&map).unwrap_or_else(|_| "{}".into()));
                }
                "dictelement" if segments.len() >= 3 => {
                    let map = parse_json_object(&eval_segment(text, &segments[1], ctx));
                    let key = eval_segment(text, &segments[2], ctx);
                    if let Some(val) = map.get(key.trim()) {
                        out.push_str(&json_val_to_str(val));
                    }
                }
                "dictset" if segments.len() >= 4 => {
                    let mut map = parse_json_object(&eval_segment(text, &segments[1], ctx));
                    let key = eval_segment(text, &segments[2], ctx);
                    let val = eval_segments_joined(text, &segments[3..], ctx);
                    map.insert(key.trim().to_string(), Value::String(val));
                    out.push_str(&serde_json::to_string(&map).unwrap_or_else(|_| "{}".into()));
                }
                "asset" => {
                    let name = eval_segment(text, &segments[1], ctx);
                    out.push_str(&format!("{{{{raw::{}}}}}", name.trim()));
                }
                "raw" | "img" | "image" | "video" | "audio" | "bgm" | "emotion" | "bg"
                | "path" | "source" => {
                    let name = eval_segment(text, &segments[1], ctx);
                    out.push_str(&format!("{{{{{}::{}}}}}", norm, name.trim()));
                }
                "videoimg" => {
                    let name = eval_segment(text, &segments[1], ctx);
                    out.push_str(&format!("{{{{video-img::{}}}}}", name.trim()));
                }
                _ => out.push_str(span.slice(text)),
            }
        }
    }
}

fn eval_cbs_nodes(text: &str, nodes: &[CbsNode], ctx: &mut CbsCtx<'_>) -> String {
    let mut out = String::new();
    for node in nodes {
        eval_single_node(text, node, ctx, &mut out);
        if ctx.force_return.is_some() {
            break;
        }
    }
    out
}

fn eval_cbs_with_ctx(text: &str, ctx: &mut CbsCtx<'_>) -> String {
    if ctx.depth >= MAX_CBS_EVAL_DEPTH || ctx.steps > MAX_CBS_EVAL_STEPS {
        return String::new();
    }
    ctx.depth += 1;
    let normalized = rewrite_legacy_angle_placeholders(text);
    let src = normalized.as_ref();
    let nodes = parse_cbs_cst(src);
    let out = eval_cbs_nodes(src, &nodes, ctx);
    ctx.depth -= 1;
    out
}

pub(crate) fn eval_cbs_text_with_env(
    text: &str,
    env: CbsEnv<'_>,
    vars: &mut BTreeMap<String, String>,
    temp_vars: &mut BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> String {
    let default_slot = env.default_slot.to_string();
    let mut ctx = CbsCtx {
        env,
        vars,
        temp_vars,
        toggles,
        slots: BTreeMap::new(),
        functions: BTreeMap::new(),
        default_slot,
        steps: 0,
        depth: 0,
        call_stack: 0,
        force_return: None,
    };
    let out = eval_cbs_with_ctx(text, &mut ctx);
    ctx.force_return.unwrap_or(out)
}

pub fn eval_cbs_text(
    text: &str,
    char_name: &str,
    user_name: &str,
    vars: &mut BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> String {
    eval_cbs_text_with_env(
        text,
        CbsEnv::new(char_name, user_name, &mut SimulationState::new(None)),
        vars,
        &mut BTreeMap::new(),
        toggles,
    )
}
