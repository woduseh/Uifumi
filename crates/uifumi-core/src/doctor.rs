use crate::{
    codec_charx::{
        ccv3_lore_to_risu, normalize_regex_entry, normalize_zip_path, parse_charx_bytes,
        parse_json_card, parse_png_card, CharxArchive,
    },
    codec_risum::parse_risum,
    codec_risup::parse_risup,
    frontmatter::normalize_lf,
    workspace::{
        load_workspace, pack_to_bytes, save_workspace, unpack_bytes_to_dir, ArtifactKind,
    },
    Result, UifumiError,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RoundtripDrift {
    pub pointer: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoundtripReport {
    pub ok: bool,
    pub kind: ArtifactKind,
    pub source_label: String,
    pub asset_count: usize,
    pub drifts: Vec<RoundtripDrift>,
    pub asset_mismatches: Vec<String>,
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn normalize_json_lf(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(normalize_lf(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(normalize_json_lf).collect()),
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), normalize_json_lf(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn summarize_val(v: &Value) -> String {
    let s = match v {
        Value::String(st) => format!("{st:?}"),
        other => other.to_string(),
    };
    if s.chars().count() > 96 {
        let head: String = s.chars().take(92).collect();
        format!("{head}...")
    } else {
        s
    }
}

fn diff_json_values(
    pointer: &str,
    expected: &Value,
    actual: &Value,
    drifts: &mut Vec<RoundtripDrift>,
    max_drifts: usize,
) {
    if drifts.len() >= max_drifts {
        return;
    }
    if expected == actual {
        return;
    }
    match (expected, actual) {
        (Value::Object(em), Value::Object(am)) => {
            let keys: BTreeSet<&String> = em.keys().chain(am.keys()).collect();
            for k in keys {
                if drifts.len() >= max_drifts {
                    break;
                }
                let child_ptr = format!("{pointer}/{}", k.replace('~', "~0").replace('/', "~1"));
                match (em.get(k), am.get(k)) {
                    (Some(ev), Some(av)) => diff_json_values(&child_ptr, ev, av, drifts, max_drifts),
                    (Some(ev), None) => {
                        if !is_benign_empty_default(k, ev) {
                            drifts.push(RoundtripDrift {
                                pointer: child_ptr,
                                expected: summarize_val(ev),
                                actual: "<없음>".into(),
                            });
                        }
                    }
                    (None, Some(av)) => {
                        if !is_benign_empty_default(k, av) {
                            drifts.push(RoundtripDrift {
                                pointer: child_ptr,
                                expected: "<없음>".into(),
                                actual: summarize_val(av),
                            });
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        (Value::Array(ea), Value::Array(aa)) => {
            let max_len = ea.len().max(aa.len());
            for i in 0..max_len {
                if drifts.len() >= max_drifts {
                    break;
                }
                let child_ptr = format!("{pointer}/{i}");
                match (ea.get(i), aa.get(i)) {
                    (Some(ev), Some(av)) => diff_json_values(&child_ptr, ev, av, drifts, max_drifts),
                    (Some(ev), None) => drifts.push(RoundtripDrift {
                        pointer: child_ptr,
                        expected: summarize_val(ev),
                        actual: "<없음>".into(),
                    }),
                    (None, Some(av)) => drifts.push(RoundtripDrift {
                        pointer: child_ptr,
                        expected: "<없음>".into(),
                        actual: summarize_val(av),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Number(en), Value::Number(an)) => {
            let same_num = match (en.as_f64(), an.as_f64()) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => false,
            };
            if !same_num {
                drifts.push(RoundtripDrift {
                    pointer: pointer.to_string(),
                    expected: summarize_val(expected),
                    actual: summarize_val(actual),
                });
            }
        }
        _ => {
            drifts.push(RoundtripDrift {
                pointer: pointer.to_string(),
                expected: summarize_val(expected),
                actual: summarize_val(actual),
            });
        }
    }
}

fn is_benign_empty_default(key: &str, val: &Value) -> bool {
    match (key, val) {
        (
            "flag" | "secondkey" | "comment" | "creator" | "character_version" | "mes_example"
            | "creator_notes" | "post_history_instructions" | "backgroundHTML"
            | "defaultVariables" | "customModuleToggle" | "backgroundEmbedding" | "folder"
            | "text" | "innerFormat",
            Value::String(s),
        ) => s.is_empty(),
        (
            "innerFormat" | "scanDepth" | "caseSensitive" | "matchWholeWords" | "useGroupScoring"
            | "role",
            Value::Null,
        ) => true,
        (
            "tags" | "alternate_greetings" | "customScripts" | "lorebook" | "regex" | "trigger"
            | "conditions" | "assets",
            Value::Array(a),
        ) => a.is_empty(),
        (
            "ableFlag" | "alwaysActive" | "selective" | "useRegex" | "lowLevelAccess",
            Value::Bool(false),
        ) => true,
        ("enabled" | "useProbability", Value::Bool(true)) => true,
        ("depth" | "selectiveLogic", Value::Number(n)) if n.as_i64() == Some(0) => true,
        ("probability" | "insertorder", Value::Number(n)) if n.as_i64() == Some(100) => true,
        ("position", Value::String(s)) if s == "before_char" => true,
        ("mode", Value::String(s)) if s == "normal" => true,
        ("id", Value::String(s)) if s.starts_with("lore_") => true,
        ("presetVersion", Value::Number(n)) if n.as_i64() == Some(2) => true,
        ("type", Value::String(s)) if s == "preset" => true,
        _ => false,
    }
}

fn canonicalize_lore_entry(entry: &Value) -> Value {
    let mut norm = normalize_json_lf(entry);
    if let Some(obj) = norm.as_object_mut() {
        for field in ["key", "secondkey"] {
            if let Some(Value::Array(arr)) = obj.get(field).cloned() {
                let joined = arr
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                obj.insert(field.into(), Value::String(joined));
            }
        }
        if let Some(Value::String(c)) = obj.get("content") {
            let trimmed = c.trim_end_matches('\n').to_string();
            obj.insert("content".into(), Value::String(trimmed));
        }
        if let Some(Value::Object(ext)) = obj.get_mut("extensions") {
            ext.remove("displayIndex");
        }
    }
    norm
}

fn canonicalize_regex_list(arr: &[Value]) -> Value {
    let items: Vec<Value> = arr
        .iter()
        .map(|v| {
            let mut copy = normalize_json_lf(v);
            normalize_regex_entry(&mut copy);
            copy
        })
        .collect();
    Value::Array(items)
}

fn canonicalize_trigger_list(arr: &[Value]) -> Value {
    let items: Vec<Value> = arr
        .iter()
        .map(|v| {
            let mut copy = normalize_json_lf(v);
            if let Some(obj) = copy.as_object_mut() {
                if let Some(Value::Array(effs)) = obj.get_mut("effect") {
                    for eff in effs {
                        if let Some(eo) = eff.as_object_mut() {
                            if eo.get("type").and_then(|x| x.as_str()) == Some("triggerlua") {
                                if let Some(Value::String(code)) = eo.get("code") {
                                    eo.insert(
                                        "code".into(),
                                        Value::String(code.trim().to_string()),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            copy
        })
        .collect();
    Value::Array(items)
}

fn canonicalize_charx(archive: &CharxArchive) -> (Value, BTreeMap<String, String>) {
    let mut card = normalize_json_lf(&archive.card);
    let mod_obj = archive
        .module_json
        .as_ref()
        .map(normalize_json_lf)
        .and_then(|m| m.get("module").cloned().or(Some(m)))
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    let data = card
        .get("data")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let risu_ext = data
        .get("extensions")
        .and_then(|v| v.get("risuai"))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let lore_raw: Vec<Value> = if let Some(arr) = mod_obj.get("lorebook").and_then(|v| v.as_array())
    {
        arr.iter().map(canonicalize_lore_entry).collect()
    } else if let Some(arr) = data
        .get("character_book")
        .and_then(|v| v.get("entries"))
        .and_then(|v| v.as_array())
    {
        arr.iter()
            .map(|e| canonicalize_lore_entry(&ccv3_lore_to_risu(e)))
            .collect()
    } else {
        Vec::new()
    };

    let regex_raw: Vec<Value> = mod_obj
        .get("regex")
        .and_then(|v| v.as_array())
        .or_else(|| risu_ext.get("customScripts").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();

    let triggers_raw: Vec<Value> = mod_obj
        .get("trigger")
        .and_then(|v| v.as_array())
        .or_else(|| risu_ext.get("triggerscript").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();

    if let Some(d) = card.get_mut("data").and_then(|v| v.as_object_mut()) {
        d.remove("character_book");
        d.remove("assets");
        if let Some(ext) = d
            .get_mut("extensions")
            .and_then(|v| v.get_mut("risuai"))
            .and_then(|v| v.as_object_mut())
        {
            ext.remove("triggerscript");
            ext.remove("virtualscript");
            ext.remove("customScripts");
        }
    }

    let mut clean_mod = mod_obj.clone();
    clean_mod.remove("lorebook");
    clean_mod.remove("regex");
    clean_mod.remove("trigger");
    clean_mod.remove("id");
    clean_mod.remove("name");
    clean_mod.remove("description");
    clean_mod.remove("assets");

    let canonical = json!({
        "card": card,
        "lorebook": lore_raw,
        "regex": canonicalize_regex_list(&regex_raw),
        "trigger": canonicalize_trigger_list(&triggers_raw),
        "module_extras": Value::Object(clean_mod),
        "x_meta": archive.x_meta,
    });

    let mut asset_hashes = BTreeMap::new();
    for a in &archive.assets {
        asset_hashes.insert(normalize_zip_path(&a.path), sha256_hex(&a.data));
    }
    for e in &archive.extra_entries {
        asset_hashes.insert(
            format!("extra:{}", normalize_zip_path(&e.path)),
            sha256_hex(&e.data),
        );
    }

    (canonical, asset_hashes)
}

fn canonicalize_risum(module_json: &Value, assets: &[Vec<u8>]) -> (Value, BTreeMap<String, String>) {
    let norm = normalize_json_lf(module_json);
    let mut mod_obj = norm
        .get("module")
        .unwrap_or(&norm)
        .as_object()
        .cloned()
        .unwrap_or_default();

    if let Some(arr) = mod_obj.get("lorebook").and_then(|v| v.as_array()).cloned() {
        let items: Vec<Value> = arr.iter().map(canonicalize_lore_entry).collect();
        mod_obj.insert("lorebook".into(), Value::Array(items));
    }
    if let Some(arr) = mod_obj.get("regex").and_then(|v| v.as_array()).cloned() {
        mod_obj.insert("regex".into(), canonicalize_regex_list(&arr));
    }
    if let Some(arr) = mod_obj.get("trigger").and_then(|v| v.as_array()).cloned() {
        mod_obj.insert("trigger".into(), canonicalize_trigger_list(&arr));
    }

    let mut hashes = BTreeMap::new();
    for (idx, b) in assets.iter().enumerate() {
        hashes.insert(format!("asset[{idx}]"), sha256_hex(b));
    }
    (Value::Object(mod_obj), hashes)
}

fn canonicalize_risup(archive: &crate::codec_risup::RisupArchive) -> Value {
    let mut preset = normalize_json_lf(&archive.preset);
    if let Some(obj) = preset.as_object_mut() {
        if let Some(arr) = obj.get("regex").and_then(|v| v.as_array()).cloned() {
            obj.insert("regex".into(), canonicalize_regex_list(&arr));
        }
        if let Some(Value::String(s)) = obj.get("promptTemplate").cloned() {
            if let Ok(parsed_arr) = serde_json::from_str::<Vec<Value>>(&s) {
                obj.insert("promptTemplate".into(), Value::Array(parsed_arr));
            }
        }
        if let Some(arr) = obj
            .get_mut("promptTemplate")
            .and_then(|v| v.as_array_mut())
        {
            for p in arr {
                if let Some(po) = p.as_object_mut() {
                    if let Some(Value::String(t)) = po.get("text") {
                        po.insert(
                            "text".into(),
                            Value::String(t.trim_end_matches('\n').to_string()),
                        );
                    }
                    if let Some(Value::String(inner)) = po.get("innerFormat") {
                        po.insert(
                            "innerFormat".into(),
                            Value::String(inner.trim_end_matches('\n').to_string()),
                        );
                    }
                }
            }
        }
    }
    json!({
        "compression": format!("{:?}", archive.compression_mode),
        "envelope": Value::Object(archive.envelope_extras.clone()),
        "preset": preset,
    })
}

fn compare_asset_maps(
    expected: &BTreeMap<String, String>,
    actual: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut mismatches = Vec::new();
    let keys: BTreeSet<&String> = expected.keys().chain(actual.keys()).collect();
    for k in keys {
        match (expected.get(k), actual.get(k)) {
            (Some(eh), Some(ah)) if eh != ah => {
                mismatches.push(format!("{k}: 해시 불일치 ({eh} != {ah})"));
            }
            (Some(_), None) => mismatches.push(format!("{k}: 왕복 후 에셋 누락")),
            (None, Some(_)) => mismatches.push(format!("{k}: 왕복 후 예기치 않은 에셋 추가")),
            _ => {}
        }
    }
    mismatches
}

pub fn verify_archive_bytes_roundtrip(
    ext: &str,
    label: &str,
    bytes: &[u8],
) -> Result<RoundtripReport> {
    let lower_ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let stage = std::env::temp_dir().join(format!("uifumi_doctor_{}", Uuid::new_v4()));
    let _guard = TempDirGuard(stage.clone());

    let (kind, expected_json, expected_assets) = match lower_ext.as_str() {
        "charx" | "png" | "json" => {
            let parsed = match lower_ext.as_str() {
                "png" => parse_png_card(bytes)?,
                "json" => parse_json_card(bytes)?,
                _ => parse_charx_bytes(bytes)?,
            };
            let (canon, assets) = canonicalize_charx(&parsed);
            (ArtifactKind::Charx, canon, assets)
        }
        "risum" => {
            let parsed = parse_risum(bytes)?;
            let (canon, assets) = canonicalize_risum(&parsed.module_json, &parsed.assets);
            (ArtifactKind::Risum, canon, assets)
        }
        "risup" => {
            let parsed = parse_risup(bytes)?;
            (ArtifactKind::Risup, canonicalize_risup(&parsed), BTreeMap::new())
        }
        _ => {
            return Err(UifumiError::Format(format!(
                "왕복 검증을 지원하지 않는 파일 형식입니다: .{lower_ext}"
            )))
        }
    };

    unpack_bytes_to_dir(&lower_ext, "doctor_probe", bytes, &stage)?;
    let loaded = load_workspace(&stage)?;
    save_workspace(&stage, &loaded)?;
    let (_, _, repacked_bytes) = pack_to_bytes(&stage)?;

    let (actual_json, actual_assets) = match kind {
        ArtifactKind::Charx => {
            let reparsed = parse_charx_bytes(&repacked_bytes)?;
            canonicalize_charx(&reparsed)
        }
        ArtifactKind::Risum => {
            let reparsed = parse_risum(&repacked_bytes)?;
            canonicalize_risum(&reparsed.module_json, &reparsed.assets)
        }
        ArtifactKind::Risup => {
            let reparsed = parse_risup(&repacked_bytes)?;
            (canonicalize_risup(&reparsed), BTreeMap::new())
        }
    };

    let mut drifts = Vec::new();
    diff_json_values("", &expected_json, &actual_json, &mut drifts, 64);
    let asset_mismatches = compare_asset_maps(&expected_assets, &actual_assets);

    Ok(RoundtripReport {
        ok: drifts.is_empty() && asset_mismatches.is_empty(),
        kind,
        source_label: label.to_string(),
        asset_count: expected_assets.len(),
        drifts,
        asset_mismatches,
    })
}

pub fn verify_archive_roundtrip(source_path: &Path) -> Result<RoundtripReport> {
    let bytes = fs::read(source_path)?;
    let ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    verify_archive_bytes_roundtrip(ext, &source_path.display().to_string(), &bytes)
}

pub fn verify_workspace_roundtrip(workspace_dir: &Path) -> Result<RoundtripReport> {
    let (fname, kind, bytes) = pack_to_bytes(workspace_dir)?;
    let ext = match kind {
        ArtifactKind::Charx => "charx",
        ArtifactKind::Risum => "risum",
        ArtifactKind::Risup => "risup",
    };
    verify_archive_bytes_roundtrip(
        ext,
        &format!("{} ({fname})", workspace_dir.display()),
        &bytes,
    )
}

pub fn format_roundtrip_report_text(report: &RoundtripReport) -> String {
    let status = if report.ok { "PASS" } else { "FAIL" };
    let mut out = format!(
        "[{status}] {} ({:?}, 에셋 {}개, 드리프트 {}건, 에셋 불일치 {}건)\n",
        report.source_label,
        report.kind,
        report.asset_count,
        report.drifts.len(),
        report.asset_mismatches.len()
    );
    for d in &report.drifts {
        out.push_str(&format!(
            "  - {} : expected {} != actual {}\n",
            d.pointer, d.expected, d.actual
        ));
    }
    for m in &report.asset_mismatches {
        out.push_str(&format!("  - [asset] {m}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        codec_charx::{build_charx_bytes, CharxAsset},
        codec_risum::build_risum,
        codec_risup::{build_risup, RisupArchive, RisupCompressionMode},
    };

    #[test]
    fn charx_multi_trigger_lua_mixed_triggers_and_extra_lore_roundtrip_zero_drift() {
        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "다중트리거봇",
                    "description": "테스트 설명",
                    "first_mes": "첫 인사말",
                    "post_history_instructions": "글로벌 노트",
                    "creator_notes": "노트",
                    "mes_example": "",
                    "creator": "우이",
                    "character_version": "2.0",
                    "tags": ["fantasy", "rpg"],
                    "alternate_greetings": ["대체 1", "대체 2"],
                    "character_book": { "entries": [] },
                    "extensions": {
                        "risuai": {
                            "backgroundHTML": "<style>.hud{color:red}</style>",
                            "defaultVariables": "hp=100\nmp=50\n"
                        },
                        "custom_ext": { "keep_me": 42 }
                    }
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "다중트리거봇 Module",
                    "description": "Module",
                    "id": "mod-multi-1",
                    "lowLevelAccess": true,
                    "customModuleToggle": "hud=상태창=select=끄기,켜기",
                    "lorebook": [
                        {
                            "key": "folder:f1",
                            "secondkey": "",
                            "comment": "세계관",
                            "content": "",
                            "mode": "folder",
                            "insertorder": 100,
                            "alwaysActive": false,
                            "selective": false,
                            "useRegex": false
                        },
                        {
                            "id": "lore_world",
                            "key": "도서관",
                            "secondkey": "사서",
                            "comment": "고서관 설정",
                            "content": "고서관 본문",
                            "mode": "normal",
                            "folder": "folder:f1",
                            "insertorder": 120,
                            "alwaysActive": false,
                            "selective": true,
                            "useRegex": false,
                            "position": "after_char",
                            "depth": 4,
                            "probability": 80,
                            "selectiveLogic": 1,
                            "useProbability": true,
                            "customLoreFlag": "preserve-me"
                        }
                    ],
                    "regex": [
                        {
                            "comment": "상태창",
                            "in": "\\[HP:(\\d+)\\]",
                            "out": "<b>$1</b>",
                            "type": "editdisplay",
                            "flag": "g",
                            "ableFlag": true,
                            "customRegexMeta": 7
                        }
                    ],
                    "trigger": [
                        {
                            "comment": "초기화 스크립트",
                            "type": "start",
                            "conditions": [{ "type": "var", "var": "init", "value": "0", "operator": "=" }],
                            "effect": [{ "type": "triggerlua", "code": "setChatVar('id', 'hp', '100')" }],
                            "lowLevelAccess": true
                        },
                        {
                            "comment": "비루아 조건 트리거",
                            "type": "input",
                            "conditions": [],
                            "effect": [{ "type": "v2SetVar", "var": "turn", "value": "1" }],
                            "lowLevelAccess": false
                        },
                        {
                            "comment": "출력 파서",
                            "type": "output",
                            "conditions": [],
                            "effect": [{ "type": "triggerlua", "code": "-- ===== Parse =====\nlocal x = 1\n\n-- ===== Apply =====\nsetChatVar('id', 'parsed', '1')" }],
                            "lowLevelAccess": false
                        },
                        {
                            "comment": "화면 훅",
                            "type": "display",
                            "conditions": [],
                            "effect": [{ "type": "triggerlua", "code": "listenEdit('editDisplay', function(id, t) return t end)" }],
                            "lowLevelAccess": false
                        }
                    ],
                    "assets": []
                }
            })),
            risum_assets: vec![],
            assets: vec![
                CharxAsset {
                    path: "assets/icon/main.png".into(),
                    data: vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
                },
                CharxAsset {
                    path: "assets/other/smile.webp".into(),
                    data: b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec(),
                },
            ],
            x_meta: BTreeMap::from([("info".into(), json!({ "author": "uifumi" }))]),
            extra_entries: vec![],
        };

        let bytes = build_charx_bytes(&archive).unwrap();
        let report = verify_archive_bytes_roundtrip("charx", "multi.charx", &bytes).unwrap();
        assert!(
            report.ok,
            "unexpected roundtrip drifts: {:?}, assets: {:?}",
            report.drifts, report.asset_mismatches
        );
    }

    #[test]
    fn json_ccv3_card_preserves_depth_position_probability_and_selective_logic() {
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "CCv3카드",
                "description": "설명",
                "first_mes": "안녕",
                "character_book": {
                    "entries": [
                        {
                            "id": "e1",
                            "keys": ["검", "방패"],
                            "secondary_keys": ["전투"],
                            "comment": "전투 규칙",
                            "content": "전투 시 HP가 감소한다",
                            "enabled": false,
                            "insertion_order": 50,
                            "constant": false,
                            "selective": true,
                            "position": "after_char",
                            "use_regex": false,
                            "extensions": {
                                "depth": 3,
                                "probability": 75,
                                "useProbability": true,
                                "selectiveLogic": 2
                            }
                        }
                    ]
                },
                "extensions": { "risuai": {} }
            }
        });
        let bytes = serde_json::to_vec(&card).unwrap();
        let report = verify_archive_bytes_roundtrip("json", "ccv3.json", &bytes).unwrap();
        assert!(report.ok, "drifts: {:?}", report.drifts);
    }

    #[test]
    fn risum_and_risup_roundtrip_zero_drift() {
        let mod_doc = json!({
            "type": "risuModule",
            "module": {
                "name": "모듈",
                "description": "설명",
                "id": "mod-rt-1",
                "lorebook": [],
                "regex": [],
                "trigger": [
                    {
                        "comment": "출력 훅",
                        "type": "output",
                        "conditions": [],
                        "effect": [{ "type": "triggerlua", "code": "setChatVar('id', 'k', 'v')" }],
                        "lowLevelAccess": true
                    }
                ],
                "assets": [["hero", "", "png"], ["bg", "", "webp"]]
            }
        });
        let risum_bytes = build_risum(&mod_doc, &[vec![1, 2, 3], vec![4, 5, 6, 7]]).unwrap();
        let risum_report =
            verify_archive_bytes_roundtrip("risum", "test.risum", &risum_bytes).unwrap();
        assert!(
            risum_report.ok,
            "risum drifts: {:?}, assets: {:?}",
            risum_report.drifts, risum_report.asset_mismatches
        );

        for mode in [
            RisupCompressionMode::Gzip,
            RisupCompressionMode::Zlib,
            RisupCompressionMode::Raw,
        ] {
            let risup_bytes = build_risup(&RisupArchive {
                preset: json!({
                    "name": "프리셋",
                    "temperature": 90,
                    "promptTemplate": [
                        { "type": "plain", "type2": "main", "role": "system", "name": "메인", "text": "서술" },
                        { "type": "chat", "rangeStart": 0, "rangeEnd": "end", "customBlockField": true }
                    ],
                    "customPromptTemplateToggle": "m=모드=select=A,B",
                    "templateDefaultVariables": "x=1"
                }),
                envelope_extras: Map::new(),
                compression_mode: mode,
            })
            .unwrap();
            let r = verify_archive_bytes_roundtrip("risup", "test.risup", &risup_bytes).unwrap();
            assert!(r.ok, "risup ({mode:?}) drifts: {:?}", r.drifts);
        }
    }
}
