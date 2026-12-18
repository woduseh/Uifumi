use crate::{
    cbs::{analyze_cbs, Severity},
    codec_charx::normalize_regex_type,
    diagnose_rules::{
        check_background_html_rules, check_charx_legacy_module_fields, check_lore_hygiene,
        check_lore_order_dangling_folders, check_raw_sidecar_rules, check_regex_runtime_rules,
        check_toggles_and_variables, check_translation_guide_value,
    },
    lua_analysis::{analyze_lua_detailed, LuaVarWritePattern},
    simulate::{
        compile_cached_regex, parse_default_toggles, parse_default_vars, parse_lore_decorators,
        parse_lore_regex_spec,
    },
    workspace::{load_workspace, read_raw_sidecar, ArtifactKind, WorkspaceDocument},
    Result,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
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

fn risu_uri_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"\b(risu-(?:btn|trigger|form))\s*=\s*["']\s*([A-Za-z][A-Za-z0-9+.-]*:[^"']*)["']"#,
        )
        .unwrap()
    })
}

#[derive(Default)]
struct RxGroup {
    atomic_or_lookaround: bool,
    branches: Vec<Vec<RxAtom>>,
}

enum RxAtomKind {
    Group(RxGroup),
    Wildcard,
    Other,
}

struct RxAtom {
    kind: RxAtomKind,
    unbounded: bool,
}

fn parse_unbounded_quantifier(chars: &[char], mut pos: usize) -> (bool, usize) {
    if pos >= chars.len() {
        return (false, pos);
    }
    let unbounded = match chars[pos] {
        '*' | '+' => {
            pos += 1;
            true
        }
        '?' => {
            pos += 1;
            false
        }
        '{' => {
            let mut j = pos + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > pos + 1 && j < chars.len() && chars[j] == ',' {
                let after_comma = j + 1;
                let mut k = after_comma;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
                if k < chars.len() && chars[k] == '}' {
                    let is_unb = k == after_comma;
                    pos = k + 1;
                    is_unb
                } else {
                    false
                }
            } else if j > pos + 1 && j < chars.len() && chars[j] == '}' {
                pos = j + 1;
                false
            } else {
                false
            }
        }
        _ => false,
    };
    if pos < chars.len() && matches!(chars[pos], '?' | '+') {
        pos += 1;
    }
    (unbounded, pos)
}

const MAX_RX_GROUP_DEPTH: usize = 64;
const MAX_WORKSPACE_WALK_DEPTH: usize = 32;

fn parse_rx_group(
    chars: &[char],
    mut pos: usize,
    top_level: bool,
    depth: usize,
) -> (RxGroup, usize) {
    if depth >= MAX_RX_GROUP_DEPTH {
        return (
            RxGroup {
                atomic_or_lookaround: false,
                branches: Vec::new(),
            },
            chars.len(),
        );
    }
    let mut atomic_or_lookaround = false;
    if !top_level && pos + 1 < chars.len() && chars[pos] == '?' {
        match chars[pos + 1] {
            '>' | '=' | '!' => {
                atomic_or_lookaround = true;
                pos += 2;
            }
            '<' if pos + 2 < chars.len() && matches!(chars[pos + 2], '=' | '!') => {
                atomic_or_lookaround = true;
                pos += 3;
            }
            ':' => {
                pos += 2;
            }
            '<' => {
                pos += 2;
                while pos < chars.len() && chars[pos] != '>' {
                    pos += 1;
                }
                if pos < chars.len() {
                    pos += 1;
                }
            }
            _ => {
                pos += 1;
            }
        }
    }

    let mut branches: Vec<Vec<RxAtom>> = vec![Vec::new()];
    while pos < chars.len() {
        let ch = chars[pos];
        if !top_level && ch == ')' {
            pos += 1;
            break;
        }
        if ch == '|' {
            branches.push(Vec::new());
            pos += 1;
            continue;
        }
        if ch == '(' {
            let (sub, next_pos) = parse_rx_group(chars, pos + 1, false, depth + 1);
            let (unb, after_q) = parse_unbounded_quantifier(chars, next_pos);
            branches.last_mut().unwrap().push(RxAtom {
                kind: RxAtomKind::Group(sub),
                unbounded: unb,
            });
            pos = after_q;
            continue;
        }
        if ch == '[' {
            let start = pos;
            pos += 1;
            if pos < chars.len() && chars[pos] == '^' {
                pos += 1;
            }
            if pos < chars.len() && chars[pos] == ']' {
                pos += 1;
            }
            while pos < chars.len() && chars[pos] != ']' {
                if chars[pos] == '\\' && pos + 1 < chars.len() {
                    pos += 2;
                } else {
                    pos += 1;
                }
            }
            if pos < chars.len() {
                pos += 1;
            }
            let cls: String = chars[start..pos].iter().collect();
            let is_dotall_cls = matches!(
                cls.as_str(),
                r"[\s\S]" | r"[\S\s]" | r"[\d\D]" | r"[\D\d]" | r"[\w\W]" | r"[\W\w]"
            );
            let (unb, after_q) = parse_unbounded_quantifier(chars, pos);
            branches.last_mut().unwrap().push(RxAtom {
                kind: if is_dotall_cls {
                    RxAtomKind::Wildcard
                } else {
                    RxAtomKind::Other
                },
                unbounded: unb,
            });
            pos = after_q;
            continue;
        }
        if ch == '\\' {
            pos += if pos + 1 < chars.len() { 2 } else { 1 };
            let (unb, after_q) = parse_unbounded_quantifier(chars, pos);
            branches.last_mut().unwrap().push(RxAtom {
                kind: RxAtomKind::Other,
                unbounded: unb,
            });
            pos = after_q;
            continue;
        }
        if matches!(ch, '^' | '$') {
            pos += 1;
            continue;
        }
        let is_dot = ch == '.';
        pos += 1;
        let (unb, after_q) = parse_unbounded_quantifier(chars, pos);
        branches.last_mut().unwrap().push(RxAtom {
            kind: if is_dot {
                RxAtomKind::Wildcard
            } else {
                RxAtomKind::Other
            },
            unbounded: unb,
        });
        pos = after_q;
    }

    (
        RxGroup {
            atomic_or_lookaround,
            branches,
        },
        pos,
    )
}

fn group_has_all_unbounded_branch(g: &RxGroup) -> bool {
    g.branches.iter().any(|b| {
        !b.is_empty()
            && b.iter().all(|a| {
                a.unbounded
                    || matches!(&a.kind, RxAtomKind::Group(sub) if !sub.atomic_or_lookaround && group_has_all_unbounded_branch(sub))
            })
    })
}

fn check_rx_group_redos(g: &RxGroup) -> Option<&'static str> {
    for branch in &g.branches {
        for pair in branch.windows(2) {
            if pair[0].unbounded
                && pair[1].unbounded
                && matches!(pair[0].kind, RxAtomKind::Wildcard)
                && matches!(pair[1].kind, RxAtomKind::Wildcard)
            {
                return Some("구분자 없이 인접한 중복 와일드카드 양화사(.* / [\\s\\S]*)");
            }
        }
        for atom in branch {
            if let RxAtomKind::Group(ref sub) = atom.kind {
                if !sub.atomic_or_lookaround
                    && atom.unbounded
                    && group_has_all_unbounded_branch(sub)
                {
                    return Some("고정 구분자 없이 중첩된 무제한 양화사 그룹");
                }
                if let Some(inner) = check_rx_group_redos(sub) {
                    return Some(inner);
                }
            }
        }
    }
    None
}

fn detect_redos_pattern(pattern: &str) -> Option<&'static str> {
    let chars: Vec<char> = pattern.chars().collect();
    let (root, _) = parse_rx_group(&chars, 0, true, 0);
    check_rx_group_redos(&root)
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
    stripped
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string()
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

fn is_valid_uimori_ref_image_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    let first_ok = bytes[0].is_ascii_alphanumeric() || matches!(bytes[0], b'_' | b'-');
    first_ok
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-' | b'.'))
}

fn is_internal_uimori_ref_image_id(ref_id: &str) -> bool {
    ref_id
        .strip_prefix("image-")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        || ref_id
            .strip_prefix("img-")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_valid_uimori_crop_rect(val: &serde_json::Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    if obj.len() != 4 || obj.keys().any(|k| !matches!(k.as_str(), "x" | "y" | "w" | "h")) {
        return false;
    }
    let (Some(x), Some(y), Some(w), Some(h)) = (
        obj.get("x").and_then(|v| v.as_f64()),
        obj.get("y").and_then(|v| v.as_f64()),
        obj.get("w").and_then(|v| v.as_f64()),
        obj.get("h").and_then(|v| v.as_f64()),
    ) else {
        return false;
    };
    x.is_finite()
        && y.is_finite()
        && w.is_finite()
        && h.is_finite()
        && x >= 0.0
        && y >= 0.0
        && w > 0.01
        && h > 0.01
        && x + w <= 1.0001
        && y + h <= 1.0001
}

fn check_illustration_profiles(
    profiles: &[serde_json::Value],
    asset_keys: &HashSet<String>,
    findings: &mut Vec<DiagnosticFinding>,
) {
    const FILE_LABEL: &str = "illustration-profiles.json";
    const ALLOWED_PROFILE_KEYS: &[&str] = &[
        "id",
        "name",
        "gender",
        "appearance",
        "referenceImageId",
        "referenceCrop",
        "outfits",
        "activeOutfitId",
    ];
    const ALLOWED_OUTFIT_KEYS: &[&str] = &[
        "id",
        "label",
        "prompt",
        "parts",
        "referenceRef",
        "referenceImageId",
        "referenceCrop",
    ];
    const ALLOWED_PARTS_KEYS: &[&str] = &["head", "top", "bottom", "legs", "feet"];

    const MAX_ILLUSTRATION_PROFILES: usize = 256;

    if profiles.len() > MAX_ILLUSTRATION_PROFILES {
        findings.push(DiagnosticFinding {
            section: "illustration_profiles".into(),
            code: "illustration-profiles.invalid-schema".into(),
            severity: Severity::Error,
            file: FILE_LABEL.into(),
            line: 1,
            column: 1,
            message: format!(
                "우이모리 인물 외형 프로필은 최대 {MAX_ILLUSTRATION_PROFILES}개까지만 허용됩니다(현재 {}개).",
                profiles.len()
            ),
        });
    }

    let mut seen_ids = HashSet::new();
    for (idx, entry) in profiles.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            findings.push(DiagnosticFinding {
                section: "illustration_profiles".into(),
                code: "illustration-profiles.invalid-schema".into(),
                severity: Severity::Error,
                file: FILE_LABEL.into(),
                line: 1,
                column: 1,
                message: format!("[{idx}] 항목은 JSON 객체여야 합니다."),
            });
            continue;
        };

        for k in obj.keys() {
            if !ALLOWED_PROFILE_KEYS.contains(&k.as_str()) {
                findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!("[{idx}] 허용되지 않는 프로필 필드 '{k}'입니다."),
                });
            }
        }

        let pid = match obj.get("id").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() && s.chars().count() <= 100 => {
                if !seen_ids.insert(s.to_string()) {
                    findings.push(DiagnosticFinding {
                        section: "illustration_profiles".into(),
                        code: "illustration-profiles.invalid-schema".into(),
                        severity: Severity::Error,
                        file: FILE_LABEL.into(),
                        line: 1,
                        column: 1,
                        message: format!("중복된 인물 프로필 id '{s}'입니다."),
                    });
                }
                s
            }
            _ => {
                findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!("[{idx}] 고유한 문자열 'id'(1..=100자)가 필요합니다."),
                });
                ""
            }
        };

        match obj.get("name").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() && s.chars().count() <= 200 => {}
            _ => findings.push(DiagnosticFinding {
                section: "illustration_profiles".into(),
                code: "illustration-profiles.invalid-schema".into(),
                severity: Severity::Error,
                file: FILE_LABEL.into(),
                line: 1,
                column: 1,
                message: format!(
                    "인물 '{}'([{idx}])의 'name'(1..=200자)이 비어 있거나 잘못되었습니다.",
                    pid
                ),
            }),
        }

        match obj.get("appearance").and_then(|v| v.as_str()) {
            Some(s) if !s.trim().is_empty() && s.chars().count() <= 4000 => {}
            _ => findings.push(DiagnosticFinding {
                section: "illustration_profiles".into(),
                code: "illustration-profiles.invalid-schema".into(),
                severity: Severity::Error,
                file: FILE_LABEL.into(),
                line: 1,
                column: 1,
                message: format!(
                    "인물 '{}'([{idx}])의 'appearance'(1..=4000자)가 비어 있거나 잘못되었습니다.",
                    pid
                ),
            }),
        }

        if let Some(g_val) = obj.get("gender") {
            let valid = g_val
                .as_str()
                .is_some_and(|g| matches!(g, "girl" | "boy" | "other"));
            if !valid {
                findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!(
                        "인물 '{}'([{idx}])의 'gender'는 'girl', 'boy', 'other' 중 하나여야 합니다.",
                        pid
                    ),
                });
            }
        }

        if let Some(ref_val) = obj.get("referenceImageId") {
            match ref_val.as_str() {
                Some(ref_id) if is_valid_uimori_ref_image_id(ref_id) => {
                    if !is_internal_uimori_ref_image_id(ref_id) && !asset_keys.contains(ref_id) {
                        findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.missing-reference-image".into(),
                            severity: Severity::Warning,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 referenceImageId '{ref_id}'에 해당하는 파일이 assets/ 폴더에 없습니다.",
                                pid
                            ),
                        });
                    }
                }
                _ => findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!(
                        "인물 '{}'([{idx}])의 'referenceImageId' 형식이 잘못되었습니다(영숫자·_·-·. 1..=64자).",
                        pid
                    ),
                }),
            }
        }

        if let Some(crop_val) = obj.get("referenceCrop") {
            if !is_valid_uimori_crop_rect(crop_val) {
                findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!(
                        "인물 '{}'([{idx}])의 'referenceCrop'은 0..=1 범위의 정규화 영역 {{x, y, w, h}}여야 합니다.",
                        pid
                    ),
                });
            }
        }

        let mut declared_outfit_ids = HashSet::new();
        if let Some(outfits_val) = obj.get("outfits") {
            let Some(outfits_arr) = outfits_val.as_array() else {
                findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!("인물 '{}'([{idx}])의 'outfits'는 배열이어야 합니다.", pid),
                });
                continue;
            };
            if outfits_arr.len() > 16 {
                findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!(
                        "인물 '{}'의 복장 슬롯은 최대 16개까지만 허용됩니다(현재 {}개).",
                        pid,
                        outfits_arr.len()
                    ),
                });
            }
            for (oidx, o_entry) in outfits_arr.iter().enumerate() {
                let Some(slot) = o_entry.as_object() else {
                    findings.push(DiagnosticFinding {
                        section: "illustration_profiles".into(),
                        code: "illustration-profiles.invalid-schema".into(),
                        severity: Severity::Error,
                        file: FILE_LABEL.into(),
                        line: 1,
                        column: 1,
                        message: format!("인물 '{}'의 outfits[{oidx}]는 객체여야 합니다.", pid),
                    });
                    continue;
                };
                for k in slot.keys() {
                    if !ALLOWED_OUTFIT_KEYS.contains(&k.as_str()) {
                        findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.invalid-schema".into(),
                            severity: Severity::Error,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 outfits[{oidx}]에 허용되지 않는 필드 '{k}'가 있습니다.",
                                pid
                            ),
                        });
                    }
                }
                let oid_ok = slot
                    .get("id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty() && s.chars().count() <= 100)
                    .is_some_and(|s| declared_outfit_ids.insert(s.to_string()));
                let label_ok = slot
                    .get("label")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 100);
                let prompt_ok = slot
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s.chars().count() <= 2000);
                if !oid_ok || !label_ok || !prompt_ok {
                    findings.push(DiagnosticFinding {
                        section: "illustration_profiles".into(),
                        code: "illustration-profiles.invalid-schema".into(),
                        severity: Severity::Error,
                        file: FILE_LABEL.into(),
                        line: 1,
                        column: 1,
                        message: format!(
                            "인물 '{}'의 outfits[{oidx}]에는 고유한 id(<=100자), label(<=100자), prompt(<=2000자)가 필요합니다.",
                            pid
                        ),
                    });
                }
                if let Some(ref_ref) = slot.get("referenceRef") {
                    if !ref_ref
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 300)
                    {
                        findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.invalid-schema".into(),
                            severity: Severity::Error,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 outfits[{oidx}].referenceRef는 비공백 300자 이하 문자열이어야 합니다.",
                                pid
                            ),
                        });
                    }
                }
                if let Some(slot_ref_img) = slot.get("referenceImageId") {
                    match slot_ref_img.as_str() {
                        Some(ref_id) if is_valid_uimori_ref_image_id(ref_id) => {
                            if !is_internal_uimori_ref_image_id(ref_id)
                                && !asset_keys.contains(ref_id)
                            {
                                findings.push(DiagnosticFinding {
                                    section: "illustration_profiles".into(),
                                    code: "illustration-profiles.missing-reference-image".into(),
                                    severity: Severity::Warning,
                                    file: FILE_LABEL.into(),
                                    line: 1,
                                    column: 1,
                                    message: format!(
                                        "인물 '{}'의 outfits[{oidx}].referenceImageId '{ref_id}'에 해당하는 파일이 assets/ 폴더에 없습니다.",
                                        pid
                                    ),
                                });
                            }
                        }
                        _ => findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.invalid-schema".into(),
                            severity: Severity::Error,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 outfits[{oidx}].referenceImageId 형식이 잘못되었습니다(영숫자·_·-·. 1..=64자).",
                                pid
                            ),
                        }),
                    }
                }
                if let Some(slot_crop) = slot.get("referenceCrop") {
                    if !is_valid_uimori_crop_rect(slot_crop) {
                        findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.invalid-schema".into(),
                            severity: Severity::Error,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 outfits[{oidx}].referenceCrop은 0..=1 범위의 정규화 영역 {{x, y, w, h}}여야 합니다.",
                                pid
                            ),
                        });
                    }
                }
                if let Some(parts_val) = slot.get("parts") {
                    if let Some(parts_obj) = parts_val.as_object() {
                        for (pk, pv) in parts_obj {
                            if !ALLOWED_PARTS_KEYS.contains(&pk.as_str()) {
                                let hint = if pk == "outer" {
                                    " — 외투(outer)는 상의(top)에 병합해 주세요"
                                } else {
                                    ""
                                };
                                findings.push(DiagnosticFinding {
                                    section: "illustration_profiles".into(),
                                    code: "illustration-profiles.invalid-schema".into(),
                                    severity: Severity::Error,
                                    file: FILE_LABEL.into(),
                                    line: 1,
                                    column: 1,
                                    message: format!(
                                        "인물 '{}'의 outfits[{oidx}].parts 키 '{pk}'는 허용되지 않습니다(허용: head, top, bottom, legs, feet{hint}).",
                                        pid
                                    ),
                                });
                            } else if !pv.as_str().is_some_and(|s| s.chars().count() <= 500) {
                                findings.push(DiagnosticFinding {
                                    section: "illustration_profiles".into(),
                                    code: "illustration-profiles.invalid-schema".into(),
                                    severity: Severity::Error,
                                    file: FILE_LABEL.into(),
                                    line: 1,
                                    column: 1,
                                    message: format!(
                                        "인물 '{}'의 outfits[{oidx}].parts.{pk}는 500자 이하 문자열이어야 합니다.",
                                        pid
                                    ),
                                });
                            }
                        }
                    } else {
                        findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.invalid-schema".into(),
                            severity: Severity::Error,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 outfits[{oidx}].parts는 객체여야 합니다.",
                                pid
                            ),
                        });
                    }
                }
            }
        }

        if let Some(active_val) = obj.get("activeOutfitId") {
            match active_val.as_str() {
                Some(aid) if aid.chars().count() <= 100 => {
                    if !aid.trim().is_empty()
                        && !declared_outfit_ids.is_empty()
                        && !declared_outfit_ids.contains(aid)
                    {
                        findings.push(DiagnosticFinding {
                            section: "illustration_profiles".into(),
                            code: "illustration-profiles.unknown-active-outfit".into(),
                            severity: Severity::Warning,
                            file: FILE_LABEL.into(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "인물 '{}'의 activeOutfitId '{aid}'가 outfits 목록에 없습니다.",
                                pid
                            ),
                        });
                    }
                }
                _ => findings.push(DiagnosticFinding {
                    section: "illustration_profiles".into(),
                    code: "illustration-profiles.invalid-schema".into(),
                    severity: Severity::Error,
                    file: FILE_LABEL.into(),
                    line: 1,
                    column: 1,
                    message: format!(
                        "인물 '{}'([{idx}])의 'activeOutfitId'는 100자 이하 문자열이어야 합니다.",
                        pid
                    ),
                }),
            }
        }
    }
}

fn root_doc_labels(kind: ArtifactKind) -> (&'static str, &'static str) {
    match kind {
        ArtifactKind::Risup => ("main-prompt.md", "jailbreak.md"),
        ArtifactKind::Charx | ArtifactKind::Risum => ("description.md", "first-message.md"),
    }
}

pub fn append_workspace_sidecar_diagnostics(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    report: &mut DiagnosisReport,
) {
    if !workspace_dir.is_dir() {
        return;
    }
    let raw = read_raw_sidecar(workspace_dir);
    let mut sidecar_findings = Vec::new();
    check_raw_sidecar_rules(doc.kind, &raw, &mut sidecar_findings);
    check_charx_legacy_module_fields(doc, &raw, &mut sidecar_findings);
    check_lore_order_dangling_folders(workspace_dir, &mut sidecar_findings);
    if !sidecar_findings.is_empty() {
        report.findings.extend(sidecar_findings);
        report.error_count = report
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        report.warning_count = report
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
            .count();
        report.ok = report.error_count == 0;
    }
}

pub fn diagnose_workspace(workspace_dir: &Path) -> Result<DiagnosisReport> {
    let doc = load_workspace(workspace_dir)?;
    let mut report = diagnose_document(&doc);
    append_workspace_sidecar_diagnostics(workspace_dir, &doc, &mut report);
    Ok(report)
}

pub(crate) fn parallel_map<T, R, F>(items: &[T], f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 {
        return vec![f(&items[0])];
    }

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 16)
        .min(items.len());

    let next_idx = AtomicUsize::new(0);
    let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    let slots_mutex = std::sync::Mutex::new(&mut slots);

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= items.len() {
                    break;
                }
                let val = f(&items[idx]);
                if let Ok(mut guard) = slots_mutex.lock() {
                    guard[idx] = Some(val);
                }
            });
        }
    });

    slots
        .into_iter()
        .map(|opt| opt.expect("worker slot filled"))
        .collect()
}

pub fn discover_workspaces(root_dir: &Path) -> Result<Vec<PathBuf>> {
    if root_dir.join("uifumi.yaml").is_file() {
        return Ok(vec![root_dir.to_path_buf()]);
    }
    let mut out = Vec::new();
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<()> {
        if depth > MAX_WORKSPACE_WALK_DEPTH {
            return Ok(());
        }
        if dir.join("uifumi.yaml").is_file() {
            out.push(dir.to_path_buf());
            return Ok(());
        }
        let mut children: Vec<PathBuf> = fs::read_dir(dir)?
            .filter_map(|e| e.ok())
            .filter(|ent| ent.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .map(|ent| ent.path())
            .filter(|p| {
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    return false;
                };
                !name.starts_with('.') && !matches!(name, "node_modules" | "target" | "dist")
            })
            .collect();
        children.sort();
        for child in children {
            walk(&child, depth + 1, out)?;
        }
        Ok(())
    }
    if root_dir.is_dir() {
        walk(root_dir, 0, &mut out)?;
    }
    Ok(out)
}

pub fn diagnose_workspaces_parallel(dirs: &[PathBuf]) -> Vec<(PathBuf, Result<DiagnosisReport>)> {
    parallel_map(dirs, |dir| (dir.clone(), diagnose_workspace(dir)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextCheckMode {
    Markdown,
    Html,
    RegexOut,
}

fn mask_markdown_code_preserving_lines(text: &str) -> String {
    if !text.contains('`') && !text.contains("~~~") {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut active_fence: Option<(char, usize)> = None;

    for (line_idx, line) in text.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        if let Some((fence_ch, fence_len)) = active_fence {
            let run = trimmed.chars().take_while(|&c| c == fence_ch).count();
            if run >= fence_len && trimmed[run * fence_ch.len_utf8()..].trim().is_empty() {
                active_fence = None;
            }
            continue;
        }

        if let Some(first_ch) = trimmed.chars().next() {
            if first_ch == '`' || first_ch == '~' {
                let run = trimmed.chars().take_while(|&c| c == first_ch).count();
                if run >= 3 {
                    let rest = &trimmed[run..];
                    if first_ch != '`' || !rest.contains('`') {
                        active_fence = Some((first_ch, run));
                        continue;
                    }
                }
            }
        }

        if !line.contains('`') {
            out.push_str(line);
            continue;
        }

        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let mut tick_len = 1usize;
                while i + tick_len < bytes.len() && bytes[i + tick_len] == b'`' {
                    tick_len += 1;
                }
                let content_start = i + tick_len;
                let mut j = content_start;
                let mut closed_at = None;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let mut close_len = 1usize;
                        while j + close_len < bytes.len() && bytes[j + close_len] == b'`' {
                            close_len += 1;
                        }
                        if close_len == tick_len {
                            closed_at = Some(j + close_len);
                            break;
                        }
                        j += close_len;
                    } else {
                        j += 1;
                    }
                }
                if let Some(end_pos) = closed_at {
                    for _ in i..end_pos {
                        out.push(' ');
                    }
                    i = end_pos;
                    continue;
                }
                for _ in 0..tick_len {
                    out.push('`');
                }
                i = content_start;
            } else {
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    out
}

fn is_placeholder_or_dynamic_asset_ref(raw: &str, mode: TextCheckMode) -> bool {
    if mode == TextCheckMode::RegexOut && raw.contains('$') {
        return true;
    }
    if let Some(rest) = raw.strip_prefix('$') {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    (raw.contains('{') && raw.contains('}'))
        || (raw.contains('<') && raw.contains('>'))
        || raw.contains("...")
        || raw.contains('…')
        || raw.contains('*')
}

struct DiagnoseAccum {
    defined_chat_vars: HashSet<String>,
    dynamic_chat_writes: Vec<LuaVarWritePattern>,
    defined_temp_vars: HashSet<String>,
    var_refs: BTreeMap<String, Vec<VarLocation>>,
    findings: Vec<DiagnosticFinding>,
    seen_text_keys: HashSet<String>,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn text_unit_hash(text: &str, mode: TextCheckMode) -> u64 {
    let mode_tag = match mode {
        TextCheckMode::Markdown => 1u64,
        TextCheckMode::Html => 2u64,
        TextCheckMode::RegexOut => 3u64,
    };
    fnv1a_64(text.as_bytes()) ^ (mode_tag.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

#[derive(Clone)]
struct CachedTextUnit {
    hash: u64,
    cbs_findings: Vec<DiagnosticFinding>,
    nondeterministic_macros: Vec<(usize, String)>,
    defined_chat_vars: Vec<String>,
    defined_temp_vars: Vec<String>,
    var_refs: Vec<(String, VarLocation)>,
    asset_refs: Vec<(usize, String, String)>,
    dompurify_uri_attrs: Vec<(usize, String, String)>,
}

#[derive(Clone)]
struct CachedLuaUnit {
    hash: u64,
    findings: Vec<DiagnosticFinding>,
    defined_chat_vars: Vec<String>,
    dynamic_writes: Vec<LuaVarWritePattern>,
    var_refs: Vec<(String, VarLocation)>,
}

#[derive(Default, Clone)]
pub struct IncrementalDiagnosisCache {
    text_units: HashMap<String, CachedTextUnit>,
    lua_units: HashMap<String, CachedLuaUnit>,
}

fn analyze_text_unit(file: &str, text: &str, mode: TextCheckMode) -> CachedTextUnit {
    let hash = text_unit_hash(text, mode);
    if text.is_empty() {
        return CachedTextUnit {
            hash,
            cbs_findings: Vec::new(),
            nondeterministic_macros: Vec::new(),
            defined_chat_vars: Vec::new(),
            defined_temp_vars: Vec::new(),
            var_refs: Vec::new(),
            asset_refs: Vec::new(),
            dompurify_uri_attrs: Vec::new(),
        };
    }

    let analysis = analyze_cbs(text);
    let nondeterministic_macros = analysis.nondeterministic_macros;
    let mut cbs_findings = Vec::with_capacity(analysis.issues.len());
    for issue in analysis.issues {
        cbs_findings.push(DiagnosticFinding {
            section: "cbs".into(),
            code: issue.code,
            severity: issue.severity,
            file: file.to_string(),
            line: issue.line,
            column: issue.column,
            message: issue.message,
        });
    }

    let mut defined_chat_vars = Vec::new();
    let mut defined_temp_vars = Vec::new();
    let mut var_refs = Vec::with_capacity(analysis.usages.len());
    for usage in analysis.usages {
        if usage.access == "write" || usage.access == "update" {
            if usage.scope == "temp" {
                defined_temp_vars.push(usage.name.clone());
            } else {
                defined_chat_vars.push(usage.name.clone());
            }
        }
        var_refs.push((
            usage.name,
            VarLocation {
                file: file.to_string(),
                line: usage.line,
                scope: usage.scope,
                access: usage.access,
            },
        ));
    }

    let masked_owned;
    let asset_scan_text = if mode == TextCheckMode::Markdown {
        masked_owned = mask_markdown_code_preserving_lines(text);
        masked_owned.as_str()
    } else {
        text
    };

    let mut asset_refs = Vec::new();
    let mut dompurify_uri_attrs = Vec::new();
    for (idx, line) in asset_scan_text.lines().enumerate() {
        for cap in risu_uri_attr_re().captures_iter(line) {
            let attr = cap.get(1).map(|m| m.as_str()).unwrap_or("risu-btn");
            let val = cap.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            if !val.is_empty() {
                dompurify_uri_attrs.push((idx + 1, attr.to_string(), val.to_string()));
            }
        }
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
                || is_placeholder_or_dynamic_asset_ref(raw, mode)
            {
                continue;
            }
            let norm = normalize_asset_ref(raw);
            asset_refs.push((idx + 1, raw.to_string(), norm));
        }
    }

    CachedTextUnit {
        hash,
        cbs_findings,
        nondeterministic_macros,
        defined_chat_vars,
        defined_temp_vars,
        var_refs,
        asset_refs,
        dompurify_uri_attrs,
    }
}

fn analyze_lua_unit(file: &str, code: &str) -> CachedLuaUnit {
    let hash = fnv1a_64(code.as_bytes());
    if code.trim().is_empty() {
        return CachedLuaUnit {
            hash,
            findings: Vec::new(),
            defined_chat_vars: Vec::new(),
            dynamic_writes: Vec::new(),
            var_refs: Vec::new(),
        };
    }

    let mut findings = Vec::new();
    let mut defined_chat_vars = Vec::new();
    let mut dynamic_writes = Vec::new();
    let mut var_refs = Vec::new();

    match analyze_lua_detailed(code) {
        Ok(report) => {
            for lint in report.lints {
                findings.push(DiagnosticFinding {
                    section: "lua".into(),
                    code: lint.code.into(),
                    severity: lint.severity,
                    file: file.to_string(),
                    line: lint.line,
                    column: lint.column,
                    message: lint.message,
                });
            }
            for pat in report.dynamic_writes {
                if !dynamic_writes.contains(&pat) {
                    dynamic_writes.push(pat);
                }
            }
            for hit in report.hits {
                if hit.access == "write" {
                    defined_chat_vars.push(hit.effective_var.clone());
                }
                var_refs.push((
                    hit.effective_var,
                    VarLocation {
                        file: file.to_string(),
                        line: hit.line,
                        scope: hit.scope.into(),
                        access: hit.access.into(),
                    },
                ));
            }
        }
        Err(errors) => {
            for err in errors {
                findings.push(DiagnosticFinding {
                    section: "lua".into(),
                    code: "lua.syntax-error".into(),
                    severity: Severity::Error,
                    file: file.to_string(),
                    line: err.line,
                    column: err.column,
                    message: format!("Lua 문법 오류: {}", err.message),
                });
            }
        }
    }

    CachedLuaUnit {
        hash,
        findings,
        defined_chat_vars,
        dynamic_writes,
        var_refs,
    }
}

fn merge_text_unit(
    file: &str,
    unit: &CachedTextUnit,
    asset_keys: &HashSet<String>,
    acc: &mut DiagnoseAccum,
) {
    acc.findings.extend(unit.cbs_findings.iter().cloned());
    for v in &unit.defined_chat_vars {
        acc.defined_chat_vars.insert(v.clone());
    }
    for v in &unit.defined_temp_vars {
        acc.defined_temp_vars.insert(v.clone());
    }
    for (name, loc) in &unit.var_refs {
        acc.var_refs
            .entry(name.clone())
            .or_default()
            .push(loc.clone());
    }
    for (line, attr, val) in &unit.dompurify_uri_attrs {
        let scheme = val.split(':').next().unwrap_or("");
        acc.findings.push(DiagnosticFinding {
            section: "html".into(),
            code: "html.dompurify-uri-scheme".into(),
            severity: Severity::Warning,
            file: file.to_string(),
            line: *line,
            column: 1,
            message: format!(
                "'{attr}=\"{val}\"'에 콜론(':')이 포함되어 있습니다. Uimori는 ADD_URI_SAFE_ATTR로 이를 지원하지만, 바닐라 RisuAI DOMPurify에서는 미허용 URI 스킴('{scheme}:')으로 간주해 제거할 수 있으므로 양쪽 호환이 필요하면 '_' 또는 '|' 구분자를 권장합니다."
            ),
        });
    }
    for (line, raw, norm) in &unit.asset_refs {
        if !asset_keys.contains(norm) {
            acc.findings.push(DiagnosticFinding {
                section: "assets".into(),
                code: "assets.missing-reference".into(),
                severity: Severity::Warning,
                file: file.to_string(),
                line: *line,
                column: 1,
                message: format!("에셋 참조 '{raw}'에 해당하는 파일이 assets/ 폴더에 없습니다."),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_text_block_cached_inner(
    cache_key: String,
    file: String,
    text: &str,
    mode: TextCheckMode,
    asset_keys: &HashSet<String>,
    cache: Option<&mut IncrementalDiagnosisCache>,
    acc: &mut DiagnoseAccum,
    nondet_out: Option<&mut Vec<(usize, String)>>,
) {
    if text.is_empty() {
        return;
    }
    if let Some(cache) = cache {
        acc.seen_text_keys.insert(cache_key.clone());
        let h = text_unit_hash(text, mode);
        let needs_rebuild = cache
            .text_units
            .get(&cache_key)
            .is_none_or(|entry| entry.hash != h);
        if needs_rebuild {
            let built = analyze_text_unit(&file, text, mode);
            cache.text_units.insert(cache_key.clone(), built);
        }
        if let Some(unit) = cache.text_units.get(&cache_key) {
            merge_text_unit(&file, unit, asset_keys, acc);
            if let Some(out) = nondet_out {
                out.extend(unit.nondeterministic_macros.iter().cloned());
            }
        }
    } else {
        let unit = analyze_text_unit(&file, text, mode);
        merge_text_unit(&file, &unit, asset_keys, acc);
        if let Some(out) = nondet_out {
            out.extend(unit.nondeterministic_macros);
        }
    }
}

fn check_text_block_cached(
    cache_key: String,
    file: String,
    text: &str,
    mode: TextCheckMode,
    asset_keys: &HashSet<String>,
    cache: Option<&mut IncrementalDiagnosisCache>,
    acc: &mut DiagnoseAccum,
) {
    check_text_block_cached_inner(cache_key, file, text, mode, asset_keys, cache, acc, None);
}

pub fn diagnose_document(doc: &WorkspaceDocument) -> DiagnosisReport {
    diagnose_document_inner(doc, None)
}

pub fn diagnose_document_incremental(
    doc: &WorkspaceDocument,
    cache: &mut IncrementalDiagnosisCache,
) -> DiagnosisReport {
    diagnose_document_inner(doc, Some(cache))
}

fn diagnose_document_inner(
    doc: &WorkspaceDocument,
    mut cache: Option<&mut IncrementalDiagnosisCache>,
) -> DiagnosisReport {
    let mut defined_chat_vars: HashSet<String> =
        parse_default_vars(&doc.variables).into_keys().collect();
    for key in parse_default_toggles(&doc.toggles).into_keys() {
        defined_chat_vars.insert(format!("toggle_{key}"));
        defined_chat_vars.insert(key);
    }

    let mut acc = DiagnoseAccum {
        defined_chat_vars,
        dynamic_chat_writes: Vec::new(),
        defined_temp_vars: HashSet::new(),
        var_refs: BTreeMap::new(),
        findings: Vec::new(),
        seen_text_keys: HashSet::new(),
    };
    let mut seen_lua_keys: HashSet<String> = HashSet::new();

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
        for alias in &a.aliases {
            asset_keys.insert(alias.clone());
            if !a.ext.is_empty() {
                asset_keys.insert(format!("{alias}.{}", a.ext));
            }
        }
        asset_keys.insert(norm_path);
    }

    let (desc_label, first_label) = root_doc_labels(doc.kind);
    let root_blocks = [
        (desc_label, &doc.description, TextCheckMode::Markdown),
        (first_label, &doc.first_message, TextCheckMode::Markdown),
        ("global-note.md", &doc.global_note, TextCheckMode::Markdown),
        (
            "creator-notes.md",
            &doc.creator_notes,
            TextCheckMode::Markdown,
        ),
        (
            "example-message.md",
            &doc.example_message,
            TextCheckMode::Markdown,
        ),
        (
            "styles/background.html",
            &doc.background_html,
            TextCheckMode::Html,
        ),
    ];
    for (label, text, mode) in root_blocks {
        check_text_block_cached(
            format!("root:{label}"),
            label.into(),
            text,
            mode,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }
    check_background_html_rules(doc.kind, &doc.background_html, &mut acc.findings);
    check_toggles_and_variables(&doc.toggles, &doc.variables, &mut acc.findings);

    for (idx, g) in doc.greetings.iter().enumerate() {
        check_text_block_cached(
            format!("greet:{idx}:{}", g.file_path),
            g.file_path.clone(),
            &g.content,
            TextCheckMode::Markdown,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }
    let mut nondet_by_lore: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
    for (idx, lore) in doc.lorebook.iter().enumerate() {
        if lore.mode != "folder" {
            let file = if lore.file_path.is_empty() {
                format!("lorebook/{}", lore.comment)
            } else {
                lore.file_path.clone()
            };
            let mut nondet = Vec::new();
            check_text_block_cached_inner(
                format!("lore:{idx}:{file}"),
                file.clone(),
                &lore.content,
                TextCheckMode::Markdown,
                &asset_keys,
                cache.as_deref_mut(),
                &mut acc,
                Some(&mut nondet),
            );
            if !nondet.is_empty() {
                nondet_by_lore.insert(idx, nondet);
            }
            let parsed_decs = parse_lore_decorators(&lore.content);
            for (dec_line, dec_name) in parsed_decs.unknown {
                acc.findings.push(DiagnosticFinding {
                    section: "lore".into(),
                    code: "lore.unknown-decorator".into(),
                    severity: Severity::Warning,
                    file: file.clone(),
                    line: dec_line,
                    column: 1,
                    message: format!(
                        "알 수 없는 RisuAI 로어북 데코레이터 '@@{dec_name}'입니다(데코레이터 이름은 대소문자를 구분합니다)."
                    ),
                });
            }
            if lore.use_regex {
                if !lore.keys.trim().is_empty() {
                    let (pat, flags, is_literal) = parse_lore_regex_spec(&lore.keys);
                    if is_literal {
                        if let Some(msg) = validate_js_regex_flags(&flags) {
                            acc.findings.push(DiagnosticFinding {
                                section: "lore".into(),
                                code: "lore.invalid-regex".into(),
                                severity: Severity::Error,
                                file: file.clone(),
                                line: 1,
                                column: 1,
                                message: format!("로어북 정규식 키워드 플래그 오류: {msg}"),
                            });
                        }
                    }
                    if let Err(err) = compile_cached_regex(pat, &flags) {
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
                    let (pat, flags, is_literal) = parse_lore_regex_spec(&lore.secondary_keys);
                    if is_literal {
                        if let Some(msg) = validate_js_regex_flags(&flags) {
                            acc.findings.push(DiagnosticFinding {
                                section: "lore".into(),
                                code: "lore.invalid-regex".into(),
                                severity: Severity::Error,
                                file: file.clone(),
                                line: 1,
                                column: 1,
                                message: format!("로어북 보조 정규식 키워드 플래그 오류: {msg}"),
                            });
                        }
                    }
                    if let Err(err) = compile_cached_regex(pat, &flags) {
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
            } else if !lore.always_active && !lore.keys.trim().is_empty() {
                let short_keys: Vec<String> = lore
                    .keys
                    .split(',')
                    .map(|k| k.trim().trim_matches(|c| c == '"' || c == '\''))
                    .filter(|k| !k.is_empty() && !matches!(*k, ">-" | "|"))
                    .filter(|k| {
                        k.chars().count() == 1
                            || (k.is_ascii()
                                && k.len() <= 2
                                && k.bytes().all(|b| b.is_ascii_alphanumeric()))
                    })
                    .map(ToString::to_string)
                    .collect();
                if !short_keys.is_empty() {
                    acc.findings.push(DiagnosticFinding {
                        section: "lore".into(),
                        code: "lore.broad-short-key".into(),
                        severity: Severity::Info,
                        file,
                        line: 1,
                        column: 1,
                        message: format!(
                            "RisuAI 부분 문자열 매칭 시 오발동 위험이 높은 단문 키워드가 포함되어 있습니다: {}",
                            short_keys.join(", ")
                        ),
                    });
                }
            }
        }
    }
    check_lore_hygiene(doc, &nondet_by_lore, &mut acc.findings);
    for (idx, p) in doc.prompts.iter().enumerate() {
        let file = if p.file_path.is_empty() {
            format!("prompts/{}", p.id)
        } else {
            p.file_path.clone()
        };
        check_text_block_cached(
            format!("prompt:{idx}:{file}"),
            file.clone(),
            &p.text,
            TextCheckMode::Markdown,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
        if let Some(ref inner) = p.inner_format {
            check_text_block_cached(
                format!("prompt_inner:{idx}:{file}"),
                file,
                inner,
                TextCheckMode::Markdown,
                &asset_keys,
                cache.as_deref_mut(),
                &mut acc,
            );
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
            let cache_key = format!("lua:{idx}:{file}");
            let unit_owned;
            let unit_ref: &CachedLuaUnit = if let Some(c) = cache.as_deref_mut() {
                seen_lua_keys.insert(cache_key.clone());
                let h = fnv1a_64(sec.content.as_bytes());
                let needs_rebuild = c
                    .lua_units
                    .get(&cache_key)
                    .is_none_or(|entry| entry.hash != h);
                if needs_rebuild {
                    let built = analyze_lua_unit(&file, &sec.content);
                    c.lua_units.insert(cache_key.clone(), built);
                }
                c.lua_units.get(&cache_key).expect("cached lua unit")
            } else {
                unit_owned = analyze_lua_unit(&file, &sec.content);
                &unit_owned
            };
            acc.findings.extend(unit_ref.findings.iter().cloned());
            for v in &unit_ref.defined_chat_vars {
                acc.defined_chat_vars.insert(v.clone());
            }
            for pat in &unit_ref.dynamic_writes {
                if !acc.dynamic_chat_writes.contains(pat) {
                    acc.dynamic_chat_writes.push(pat.clone());
                }
            }
            for (name, loc) in &unit_ref.var_refs {
                acc.var_refs
                    .entry(name.clone())
                    .or_default()
                    .push(loc.clone());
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
    for (idx, rule) in doc.regex_scripts.iter().enumerate() {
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
            match compile_cached_regex(&rule.in_pattern, eff_flag) {
                Err(err) => {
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
                Ok(_) if norm_type != "disabled" => {
                    if let Some(reason) = detect_redos_pattern(&rule.in_pattern) {
                        acc.findings.push(DiagnosticFinding {
                            section: "regex".into(),
                            code: "regex.redos-risk".into(),
                            severity: Severity::Warning,
                            file: file.clone(),
                            line: 1,
                            column: 1,
                            message: format!(
                                "정규식 백트래킹 폭주(ReDoS) 위험 패턴이 감지되었습니다({reason}). 원자적 구분자나 부정 문자 클래스를 사용하세요."
                            ),
                        });
                    }
                }
                Ok(_) => {}
            }
        }
        check_regex_runtime_rules(&file, &norm_type, &rule.out_pattern, &mut acc.findings);
        check_text_block_cached(
            format!("regex_out:{idx}:{file}"),
            file,
            &rule.out_pattern,
            TextCheckMode::RegexOut,
            &asset_keys,
            cache.as_deref_mut(),
            &mut acc,
        );
    }

    if let Some(c) = cache {
        c.text_units.retain(|k, _| acc.seen_text_keys.contains(k));
        c.lua_units.retain(|k, _| seen_lua_keys.contains(k));
    }

    if let Some(ref profiles) = doc.illustration_profiles {
        check_illustration_profiles(profiles, &asset_keys, &mut acc.findings);
    }
    if let Some(ref guide) = doc.translation_guide {
        check_translation_guide_value(guide, "translation-guide.json", true, &mut acc.findings);
    }
    if let Some(ref ukind) = doc.manifest.uimori_kind {
        let valid = match doc.kind {
            ArtifactKind::Charx => matches!(ukind.as_str(), "bot" | "persona"),
            ArtifactKind::Risum => ukind == "module",
            ArtifactKind::Risup => false,
        };
        if !valid {
            acc.findings.push(DiagnosticFinding {
                section: "manifest".into(),
                code: "manifest.invalid-uimori-kind".into(),
                severity: Severity::Error,
                file: "uifumi.yaml".into(),
                line: 1,
                column: 1,
                message: format!(
                    "uifumi.yaml의 uimori_kind '{ukind}'는 현재 아티팩트 종류({:?})와 호환되지 않습니다.",
                    doc.kind
                ),
            });
        }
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
            let defined = acc.defined_chat_vars.contains(var_name)
                || acc
                    .dynamic_chat_writes
                    .iter()
                    .any(|pat| pat.matches(var_name));
            if !defined {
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
            first_message:
                "{{img::hero.v2}} {{raw::missing_sprite}} <img src=\"assets/other/hero.v2.png\">"
                    .into(),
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
            aliases: Vec::new(),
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
        assert!(rep.findings.iter().any(|f| f.code == "regex.invalid-flag"));
        assert!(!rep.findings.iter().any(|f| f.code == "regex.invalid-type"));
    }

    #[test]
    fn ignores_markdown_code_examples_regex_backrefs_placeholders_and_dynamic_lua_writes() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            global_note: "- Use `<img src=\"{이름}_{복장}_{감정}\">` or `{{img::TAG}}`.\n```html\n<img src=\"example_only.png\">\n```\n<img src=\"real_missing.png\"> {{getvar::cv_riha_desire}} {{getvar::cv_riha_typo}}".into(),
            lua_triggers: vec![LuaTriggerItem {
                file_path: "scripts/lua/affection.lua".into(),
                content: "setChatVar(id, \"cv_\" .. c.key .. \"_desire\", 10)\n".into(),
                ..Default::default()
            }],
            regex_scripts: vec![RegexItem {
                file_path: "scripts/regex/img.yaml".into(),
                regex_type: "editdisplay".into(),
                in_pattern: r"\[IMG:([^\]]+)\]".into(),
                out_pattern: "<img src=\"$1\"> {{img::$1}}".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let rep = diagnose_document(&doc);
        let asset_warnings: Vec<&DiagnosticFinding> = rep
            .findings
            .iter()
            .filter(|f| f.code == "assets.missing-reference")
            .collect();
        assert_eq!(asset_warnings.len(), 1);
        assert!(asset_warnings[0].message.contains("real_missing.png"));
        assert_eq!(asset_warnings[0].line, 5);

        let var_warnings: Vec<&DiagnosticFinding> = rep
            .findings
            .iter()
            .filter(|f| f.code == "vars.undefined-read")
            .collect();
        assert_eq!(var_warnings.len(), 1);
        assert!(var_warnings[0].message.contains("cv_riha_typo"));
    }

    #[test]
    fn validates_illustration_profiles_schema_and_asset_links() {
        let valid_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            assets: vec![AssetEntry {
                path: "assets/other/image/Temaia_Default.webp".into(),
                name: "Temaia_Default".into(),
                ext: "webp".into(),
                aliases: Vec::new(),
                size_bytes: 512,
                is_icon: false,
            }],
            illustration_profiles: Some(vec![serde_json::json!({
                "id": "temaia",
                "name": "테마이아",
                "gender": "girl",
                "appearance": "platinum-blonde hair, amber eyes",
                "referenceImageId": "Temaia_Default",
                "activeOutfitId": "SaintessGown",
                "outfits": [{
                    "id": "SaintessGown",
                    "label": "성검 예복",
                    "prompt": "lace veil, ivory halter gown",
                    "parts": {
                        "head": "lace veil",
                        "top": "gold shawl, ivory halter gown"
                    }
                }]
            })]),
            ..Default::default()
        };
        let ok_rep = diagnose_document(&valid_doc);
        assert!(ok_rep.ok, "findings={:?}", ok_rep.findings);
        assert_eq!(ok_rep.warning_count, 0);

        let invalid_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            illustration_profiles: Some(vec![serde_json::json!({
                "id": "temaia",
                "name": "테마이아",
                "gender": "girl",
                "appearance": "platinum-blonde hair",
                "referenceImageId": "Missing_Stem",
                "activeOutfitId": "WrongOutfit",
                "outfits": [{
                    "id": "SaintessGown",
                    "label": "성검 예복",
                    "prompt": "ivory gown",
                    "parts": {
                        "outer": "gold shawl"
                    }
                }]
            })]),
            ..Default::default()
        };
        let bad_rep = diagnose_document(&invalid_doc);
        assert!(!bad_rep.ok);
        assert!(bad_rep.findings.iter().any(|f| {
            f.code == "illustration-profiles.invalid-schema" && f.message.contains("outer")
        }));
        assert!(bad_rep
            .findings
            .iter()
            .any(|f| f.code == "illustration-profiles.missing-reference-image"));
        assert!(bad_rep
            .findings
            .iter()
            .any(|f| f.code == "illustration-profiles.unknown-active-outfit"));

        let make_profiles = |count: usize| -> Vec<serde_json::Value> {
            (0..count)
                .map(|i| {
                    serde_json::json!({
                        "id": format!("char_{i}"),
                        "name": format!("인물 {i}"),
                        "appearance": "black hair, red eyes"
                    })
                })
                .collect()
        };
        let at_limit_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            illustration_profiles: Some(make_profiles(256)),
            ..Default::default()
        };
        let at_limit_rep = diagnose_document(&at_limit_doc);
        assert!(at_limit_rep.ok, "findings={:?}", at_limit_rep.findings);

        let over_limit_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            illustration_profiles: Some(make_profiles(257)),
            ..Default::default()
        };
        let over_limit_rep = diagnose_document(&over_limit_doc);
        assert!(!over_limit_rep.ok);
        assert!(over_limit_rep.findings.iter().any(|f| {
            f.code == "illustration-profiles.invalid-schema" && f.message.contains("256")
        }));

        let expanded_caps_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            illustration_profiles: Some(vec![serde_json::json!({
                "id": "yujin",
                "name": "유진",
                "gender": "girl",
                "appearance": "a".repeat(3800),
                "referenceImageId": "img-a1b2c3d4e5f60718",
                "referenceCrop": { "x": 0.1, "y": 0.05, "w": 0.8, "h": 0.9 },
                "outfits": [{
                    "id": "coat",
                    "label": "겨울 코트",
                    "prompt": "b".repeat(1800),
                    "referenceRef": "coat_ref",
                    "referenceImageId": "img-1122334455667788",
                    "referenceCrop": { "x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0 }
                }]
            })]),
            ..Default::default()
        };
        let expanded_rep = diagnose_document(&expanded_caps_doc);
        assert!(expanded_rep.ok, "findings={:?}", expanded_rep.findings);
        assert_eq!(expanded_rep.warning_count, 0);

        let bad_crop_doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            illustration_profiles: Some(vec![serde_json::json!({
                "id": "yujin",
                "name": "유진",
                "appearance": "short hair",
                "referenceCrop": { "x": 0.5, "y": 0.5, "w": 0.8, "h": 0.5 }
            })]),
            ..Default::default()
        };
        assert!(!diagnose_document(&bad_crop_doc).ok);
    }

    #[test]
    fn detects_dompurify_uri_scheme_redos_and_short_lore_keys() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            background_html:
                r#"<button risu-btn="mk:lang:kr">KR</button><button risu-btn="mk_lang_en">EN</button><button risu-btn="set|a|1">OK</button>"#
                    .into(),
            lorebook: vec![LorebookItem {
                comment: "car".into(),
                keys: "이보희, F1, 레이싱".into(),
                content: "profile".into(),
                ..Default::default()
            }],
            regex_scripts: vec![
                RegexItem {
                    comment: "bad_redos".into(),
                    regex_type: "editdisplay".into(),
                    in_pattern: r"([a-z]+)+".into(),
                    out_pattern: "$1".into(),
                    ..Default::default()
                },
                RegexItem {
                    comment: "safe_delimited".into(),
                    regex_type: "editdisplay".into(),
                    in_pattern: r"~ok:([A-Za-z0-9_]+)~((?:~ok:[A-Za-z0-9_]+~)*?)".into(),
                    out_pattern: "$1".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let rep = diagnose_document(&doc);
        assert!(
            rep.ok,
            "Uimori supports colon-separated risu-* attributes via ADD_URI_SAFE_ATTR, so html.dompurify-uri-scheme must warn rather than fail diagnosis: {:?}",
            rep.findings
        );
        let uri_hits: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "html.dompurify-uri-scheme")
            .collect();
        assert_eq!(uri_hits.len(), 1);
        assert_eq!(uri_hits[0].severity, Severity::Warning);
        assert!(uri_hits[0].message.contains("mk:lang:kr"));
        assert!(uri_hits[0].message.contains("Uimori"));

        let redos_hits: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "regex.redos-risk")
            .collect();
        assert_eq!(redos_hits.len(), 1);
        assert!(redos_hits[0].file.contains("bad_redos"));

        assert!(rep
            .findings
            .iter()
            .any(|f| f.code == "lore.broad-short-key" && f.severity == Severity::Info));
    }

    #[test]
    fn diagnoses_unknown_lore_decorators_regex_literals_and_cbs_declare() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "{{declare::declared_flag}}{{getvar::declared_flag}}".into(),
            lorebook: vec![
                LorebookItem {
                    file_path: "lorebook/dec.md".into(),
                    comment: "dec".into(),
                    keys: r"/\bhero\b/i".into(),
                    use_regex: true,
                    mode: "normal".into(),
                    content: "@@depth 0\n@@Depth 3\nBody".into(),
                    ..Default::default()
                },
                LorebookItem {
                    file_path: "lorebook/badflag.md".into(),
                    comment: "badflag".into(),
                    keys: r"/\bhero\b/xz".into(),
                    use_regex: true,
                    mode: "normal".into(),
                    content: "Body".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let rep = diagnose_document(&doc);
        assert!(
            !rep.findings.iter().any(|f| f.code == "vars.undefined-read"),
            "declared_flag should not be flagged undefined: {:?}",
            rep.findings
        );
        let dec_warns: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "lore.unknown-decorator")
            .collect();
        assert_eq!(dec_warns.len(), 1);
        assert_eq!(dec_warns[0].line, 2);
        assert!(dec_warns[0].message.contains("@@Depth"));

        let rx_errs: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.code == "lore.invalid-regex")
            .collect();
        assert_eq!(rx_errs.len(), 1);
        assert_eq!(rx_errs[0].file, "lorebook/badflag.md");
    }

    #[test]
    fn diagnoses_promoted_runtime_ui_css_toggles_lore_and_sidecar_rules() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risum,
            description: "{{#when::foo::is::null}}bad{{/when}}".into(),
            background_html: r#"<style>
/* :root { --ignored: 1; } */
:root { --accent: red; }
@media (min-width: 600px) {
  .card { width: 520px; }
}
.ok-box { width: 520px; max-width: 100%; }
</style>
<script>alert(1)</script>"#
                .into(),
            toggles: "dup=One\ndup=Two\nbad_sel=Mode=select=OnlyOne\n==divider\n=Group=group\n==groupEnd\n"
                .into(),
            variables: "{{setdefaultvar::hp::100}}\nmp=50\n".into(),
            lorebook: vec![
                LorebookItem {
                    id: "f_always".into(),
                    mode: "folder".into(),
                    always_active: true,
                    comment: "Always Folder".into(),
                    ..Default::default()
                },
                LorebookItem {
                    file_path: "lorebook/01.md".into(),
                    comment: "Entry 1".into(),
                    folder_id: Some("f_always".into()),
                    always_active: false,
                    content: "@@indicator phi\n@@position before\nBody".into(),
                    ..Default::default()
                },
                LorebookItem {
                    file_path: "lorebook/02.md".into(),
                    comment: "Always Lore".into(),
                    folder_id: Some("missing_folder".into()),
                    always_active: true,
                    content: "Roll {{roll::1d6}}".into(),
                    ..Default::default()
                },
            ],
            regex_scripts: vec![
                RegexItem {
                    file_path: "scripts/regex/01_disp.yaml".into(),
                    regex_type: "editdisplay".into(),
                    in_pattern: "foo".into(),
                    out_pattern: "<div class=\"x\">\n<style>.a{}</style></div>".into(),
                    ..Default::default()
                },
                RegexItem {
                    file_path: "scripts/regex/02_proc.yaml".into(),
                    regex_type: "editprocess".into(),
                    in_pattern: "bar".into(),
                    out_pattern: "@@unknown_dir {{chat_index}}".into(),
                    ..Default::default()
                },
                RegexItem {
                    file_path: "scripts/regex/03_disabled.yaml".into(),
                    regex_type: "disabled".into(),
                    in_pattern: "baz".into(),
                    out_pattern: "<script>ignored()</script>".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let rep = diagnose_document(&doc);
        assert!(!rep.ok);
        let has = |code: &str, sev: Severity| {
            rep.findings
                .iter()
                .any(|f| f.code == code && f.severity == sev)
        };
        assert!(has("cbs.literal-var-is-null", Severity::Error));
        assert!(has("ui.forbidden-element", Severity::Error));
        assert!(has("ui.shadow-dom-root-selector", Severity::Warning));
        assert!(has("ui.fixed-wide-pixel-width", Severity::Warning));
        assert!(has("ui.generic-module-class", Severity::Warning));
        assert!(has("toggles.duplicate-key", Severity::Error));
        assert!(has("toggles.invalid-syntax", Severity::Error));
        assert!(has("variables.cbs-syntax", Severity::Warning));
        assert!(has("lore.generic-or-empty-comment", Severity::Warning));
        assert!(has("lore.deprecated-indicator-phi", Severity::Warning));
        assert!(has("lore.uimori-unsupported-decorator", Severity::Warning));
        assert!(has("lore.folder-order-mismatch", Severity::Warning));
        assert!(has("lore.constant-nondeterministic-cbs", Severity::Warning));
        assert!(has(
            "lore.folder-always-active-with-conditional-child",
            Severity::Warning
        ));
        assert!(has("regex.editdisplay-multiline-html", Severity::Warning));
        assert!(has("regex.editdisplay-inline-style", Severity::Warning));
        assert!(has("regex.editprocess-cache-bust", Severity::Warning));
        assert!(has("regex.unsupported-at-directive", Severity::Warning));

        // Commented-out :root must NOT produce a second finding
        assert_eq!(
            rep.findings
                .iter()
                .filter(|f| f.code == "ui.shadow-dom-root-selector")
                .count(),
            1
        );
        // .ok-box has max-width: 100%, so only .card inside @media should trigger fixed-width
        assert_eq!(
            rep.findings
                .iter()
                .filter(|f| f.code == "ui.fixed-wide-pixel-width")
                .count(),
            1
        );
        // Disabled regex script must NOT trigger ui.forbidden-element
        assert!(!rep
            .findings
            .iter()
            .any(|f| f.file == "scripts/regex/03_disabled.yaml"));

        // Raw sidecar checks: module.forbidden-cjs (nested module.cjs) & translation-guide.invalid-schema
        let mut sidecar_findings = Vec::new();
        let raw = crate::workspace::RawSidecar {
            module_json: Some(serde_json::json!({ "module": { "cjs": "module.exports = {};" } })),
            card: Some(serde_json::json!({
                "data": {
                    "extensions": {
                        "uimori": {
                            "translationGuide": {
                                "schemaVersion": 2,
                                "terms": [{ "source": "x", "target": "" }]
                            }
                        }
                    }
                }
            })),
            ..Default::default()
        };
        check_raw_sidecar_rules(ArtifactKind::Risum, &raw, &mut sidecar_findings);
        check_raw_sidecar_rules(ArtifactKind::Charx, &raw, &mut sidecar_findings);
        assert!(sidecar_findings
            .iter()
            .any(|f| f.code == "module.forbidden-cjs" && f.severity == Severity::Error));
        assert!(
            sidecar_findings
                .iter()
                .any(|f| f.code == "translation-guide.invalid-schema"
                    && f.severity == Severity::Error)
        );

        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("lorebook")).unwrap();
        fs::write(
            tmp.path().join("uifumi.yaml"),
            "format_version: 2\nkind: charx\nname: tmp\n",
        )
        .unwrap();
        fs::write(
            tmp.path().join("lorebook/_order.yaml"),
            "folders:\n  - id: f1\n    name: Main\norder:\n  - folder:f1\n  - folder:ghost\n",
        )
        .unwrap();
        let ws_rep = diagnose_workspace(tmp.path()).unwrap();
        assert!(ws_rep
            .findings
            .iter()
            .any(|f| f.code == "lore.folder-order-mismatch" && f.file == "lorebook/_order.yaml"));
    }

    #[test]
    fn diagnoses_promoted_translation_guide_and_module_profiles() {
        let tmp = tempfile::tempdir().unwrap();
        let mod_dir = tmp.path().join("mod_diag");
        crate::workspace::init_workspace(&mod_dir, ArtifactKind::Risum, "DiagMod").unwrap();

        fs::write(
            mod_dir.join("translation-guide.json"),
            r#"{"instructions": "단정한 해요체", "terms": [{"source": "Vela", "target": "벨라"}]}"#,
        )
        .unwrap();
        fs::write(
            mod_dir.join("illustration-profiles.json"),
            r#"[{"id": "p1", "name": "Hero", "appearance": "tall", "referenceCrop": {"x": 0.1, "y": 0.1, "w": 0.5, "h": 0.5}, "outfits": [{"id": "o1", "label": "Casual", "prompt": "sweater", "referenceImageId": "img-1", "referenceCrop": {"x": 0.2, "y": 0.2, "w": 0.4, "h": 0.4}}]}]"#,
        )
        .unwrap();
        let ok_rep = diagnose_workspace(&mod_dir).unwrap();
        assert!(
            ok_rep.ok,
            "expected valid module extensions to pass, got: {:?}",
            ok_rep.findings
        );

        fs::write(
            mod_dir.join("translation-guide.json"),
            r#"{"extra": true, "instructions": 123, "terms": [{"source": "x", "target": ""}]}"#,
        )
        .unwrap();
        let bad_rep = diagnose_workspace(&mod_dir).unwrap();
        assert!(!bad_rep.ok);
        assert!(bad_rep.findings.iter().any(|f| {
            f.code == "translation-guide.invalid-schema" && f.file == "translation-guide.json"
        }));

        // Incompatible uimori_kind on risum
        fs::write(
            mod_dir.join("uifumi.yaml"),
            "format_version: 2\nkind: risum\nuimori_kind: persona\nname: DiagMod\n",
        )
        .unwrap();
        let kind_rep = diagnose_workspace(&mod_dir).unwrap();
        assert!(kind_rep
            .findings
            .iter()
            .any(|f| f.code == "manifest.invalid-uimori-kind" && f.file == "uifumi.yaml"));
    }

    #[test]
    fn diagnoses_unclosed_toggle_groups_and_legacy_module_only_charx_fields() {
        let mut doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            toggles: "=First=group\na=A\n=Second=group\nb=B\n".into(),
            ..Default::default()
        };
        let rep = diagnose_document(&doc);
        let unclosed: Vec<usize> = rep
            .findings
            .iter()
            .filter(|f| f.code == "toggles.unclosed-group" && f.severity == Severity::Warning)
            .map(|f| f.line)
            .collect();
        assert_eq!(unclosed, vec![1, 3]);

        doc.toggles = "=Closed=group\na=A\n==groupEnd\n".into();
        let closed_rep = diagnose_document(&doc);
        assert!(!closed_rep
            .findings
            .iter()
            .any(|f| f.code == "toggles.unclosed-group"));

        doc.manifest.low_level_access = Some(true);
        let mut legacy_raw = crate::workspace::RawSidecar {
            kind: Some(ArtifactKind::Charx),
            ..Default::default()
        };
        legacy_raw
            .present_keys
            .insert("charx.module.customModuleToggle".into());
        legacy_raw
            .present_keys
            .insert("charx.module.lowLevelAccess".into());

        let mut legacy_findings = Vec::new();
        check_charx_legacy_module_fields(&doc, &legacy_raw, &mut legacy_findings);
        assert!(legacy_findings.iter().any(
            |f| f.code == "charx.legacy-module-only-toggles" && f.severity == Severity::Warning
        ));
        assert_eq!(legacy_findings.len(), 1);

        legacy_raw.card = Some(serde_json::json!({
            "data": { "extensions": { "risuai": { "toggles": "" } } }
        }));
        let mut promoted_findings = Vec::new();
        check_charx_legacy_module_fields(&doc, &legacy_raw, &mut promoted_findings);
        assert!(promoted_findings.is_empty());
    }
}
