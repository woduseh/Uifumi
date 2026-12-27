mod canonical;

use crate::{
    archive_io::{ArchiveFile, Extraction},
    codec_charx::{
        inspect_charx_stream, normalize_zip_path, parse_json_card, parse_png_card,
        reconcile_card_asset_paths, CharxArchive, StreamedCharxMeta,
    },
    codec_risum::{hash_risum_asset, inspect_risum_reader},
    codec_risup::{parse_risup, RisupArchive},
    diagnose::parallel_map,
    sha256_file_hex, sha256_hex,
    workspace::{
        build_charx_doc_values, build_risum_plan, load_workspace_with_raw, output_filename,
        pack_risup, pack_to_spool, pack_to_writer, unpack_charx_archive, unpack_charx_streaming,
        unpack_risum_streaming, unpack_risup_archive, ArtifactKind, RawSidecar, WorkspaceDocument,
        WorkspaceSummary,
    },
    Result, UifumiError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufReader, Cursor, Read, Seek},
    path::Path,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RoundtripDrift {
    pub pointer: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RoundtripReport {
    pub ok: bool,
    pub kind: ArtifactKind,
    pub source_label: String,
    pub asset_count: usize,
    pub drifts: Vec<RoundtripDrift>,
    pub asset_mismatches: Vec<String>,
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
                        if !is_benign_empty_default_at(&child_ptr, k, ev) {
                            drifts.push(RoundtripDrift {
                                pointer: child_ptr,
                                expected: summarize_val(ev),
                                actual: "<없음>".into(),
                            });
                        }
                    }
                    (None, Some(av)) => {
                        if !is_benign_empty_default_at(&child_ptr, k, av) {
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

fn is_benign_empty_default_at(pointer: &str, key: &str, val: &Value) -> bool {
    if pointer.contains("/extensions/risuai/onboarding") {
        let onboarding_benign = match (key, val) {
            (
                "title" | "description" | "html" | "floatingButtonHTML" | "placeholder",
                Value::String(s),
            ) => s.is_empty(),
            ("fullCustomHTML" | "floatingButton" | "required", Value::Bool(false)) => true,
            ("questions" | "options", Value::Array(a)) => a.is_empty(),
            _ => false,
        };
        if onboarding_benign {
            return true;
        }
    }
    is_benign_empty_default(key, val)
}

fn is_benign_empty_default(key: &str, val: &Value) -> bool {
    match (key, val) {
        (
            "flag" | "secondkey" | "comment" | "creator" | "character_version" | "mes_example"
            | "creator_notes" | "post_history_instructions" | "backgroundHTML"
            | "defaultVariables" | "customModuleToggle" | "toggles" | "backgroundEmbedding" | "folder"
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
            "ableFlag" | "alwaysActive" | "selective" | "useRegex" | "lowLevelAccess"
            | "hideChatIcon",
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

fn add_hidden_hashes(
    hashes: &mut BTreeMap<String, String>,
    embedded: &[Vec<u8>],
    extras: &[crate::codec_charx::CharxAsset],
) {
    for (i, bytes) in embedded.iter().enumerate() {
        hashes.insert(format!("module.risum[{i}]"), sha256_hex(bytes));
    }
    for e in extras {
        hashes.insert(
            format!("extra:{}", normalize_zip_path(&e.path)),
            sha256_hex(&e.data),
        );
    }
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

struct ArchiveSnapshot {
    kind: ArtifactKind,
    metadata: Value,
    assets: BTreeMap<String, String>,
    // None means the source was a card without a module. A module generated
    // during export does not have an original identity or envelope to verify.
    module_envelope: Option<Value>,
}

impl ArchiveSnapshot {
    fn charx(
        card: &Value,
        module: Option<&Value>,
        x_meta: &BTreeMap<String, Value>,
        assets: BTreeMap<String, String>,
        compare_identity: bool,
    ) -> Self {
        Self {
            kind: ArtifactKind::Charx,
            metadata: canonical::charx(card, module, x_meta, compare_identity),
            assets,
            module_envelope: module.map(canonical::module_envelope),
        }
    }

    fn streamed_charx(meta: StreamedCharxMeta, compare_identity: bool) -> Self {
        let mut assets = meta.asset_hashes;
        add_hidden_hashes(&mut assets, &meta.risum_assets, &meta.extra_entries);
        Self::charx(
            &meta.card,
            meta.module_json.as_ref(),
            &meta.x_meta,
            assets,
            compare_identity && meta.module_json.is_some(),
        )
    }

    fn card(archive: &CharxArchive) -> Self {
        let assets = parallel_map(&archive.assets, |a| {
            (normalize_zip_path(&a.path), sha256_hex(&a.data))
        });
        Self::charx(
            &archive.card,
            None,
            &archive.x_meta,
            assets.into_iter().collect(),
            false,
        )
    }

    fn risum(module: &Value, assets: BTreeMap<String, String>) -> Self {
        Self {
            kind: ArtifactKind::Risum,
            metadata: canonical::module(module),
            assets,
            module_envelope: Some(canonical::module_envelope(module)),
        }
    }

    fn risup(archive: &RisupArchive) -> Self {
        Self {
            kind: ArtifactKind::Risup,
            metadata: canonical::risup(archive),
            assets: BTreeMap::new(),
            module_envelope: None,
        }
    }

    fn compare(&self, label: &str, actual: Self) -> RoundtripReport {
        let mut drifts = Vec::new();
        diff_json_values("", &self.metadata, &actual.metadata, &mut drifts, 64);
        if let Some(original) = &self.module_envelope {
            diff_json_values(
                "/module_envelope",
                original,
                actual.module_envelope.as_ref().unwrap_or(&Value::Null),
                &mut drifts,
                64,
            );
        }
        let asset_mismatches = compare_asset_maps(&self.assets, &actual.assets);
        RoundtripReport {
            ok: drifts.is_empty() && asset_mismatches.is_empty(),
            kind: self.kind,
            source_label: label.to_owned(),
            asset_count: self.assets.len(),
            drifts,
            asset_mismatches,
        }
    }
}

fn inspect_workspace(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    compare_module_identity: bool,
    extracted_hashes: Option<&BTreeMap<String, String>>,
) -> Result<ArchiveSnapshot> {
    match doc.kind {
        ArtifactKind::Charx => {
            let (mut card, module_json) = build_charx_doc_values(doc, raw);
            reconcile_card_asset_paths(&mut card, doc.assets.iter().map(|a| a.path.as_str()));
            let disk_hashes: Vec<Result<(String, String)>> = parallel_map(&doc.assets, |a| {
                let norm = normalize_zip_path(&a.path);
                if let Some(hash) = extracted_hashes.and_then(|map| map.get(&norm)) {
                    return Ok((norm, hash.clone()));
                }
                let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                let hash = sha256_file_hex(&full)?;
                Ok((norm, hash))
            });
            let mut asset_hashes = BTreeMap::new();
            for item in disk_hashes {
                let (path, hash) = item?;
                asset_hashes.insert(path, hash);
            }
            for extra in raw.charx_extras() {
                let e = extra?;
                asset_hashes.insert(format!("extra:{}", normalize_zip_path(&e.path)), sha256_hex(&e.data));
            }
            for (i, embedded) in raw.embedded_assets().enumerate() {
                asset_hashes.insert(format!("module.risum[{i}]"), sha256_hex(&embedded?));
            }
            Ok(ArchiveSnapshot::charx(
                &card,
                Some(&module_json),
                &raw.x_meta,
                asset_hashes,
                compare_module_identity,
            ))
        }
        ArtifactKind::Risum => {
            let (module_json, paths) = build_risum_plan(workspace_dir, doc, raw)?;
            let indexed: Vec<_> = paths.iter().enumerate().collect();
            let hashes = parallel_map(&indexed, |(idx, path)| {
                let key = format!("asset[{idx}]");
                let hash = match extracted_hashes.and_then(|map| map.get(&key)) {
                    Some(hash) => hash.clone(),
                    None => sha256_file_hex(path)?,
                };
                Ok((key, hash))
            });
            let asset_hashes = hashes.into_iter().collect::<Result<_>>()?;
            Ok(ArchiveSnapshot::risum(&module_json, asset_hashes))
        }
        ArtifactKind::Risup => {
            let repacked = pack_risup(doc, raw)?;
            let reparsed = parse_risup(&repacked)?;
            Ok(ArchiveSnapshot::risup(&reparsed))
        }
    }
}

#[derive(Clone, Copy)]
enum ArchiveSource<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
}

impl<'a> ArchiveSource<'a> {
    fn bytes(self) -> Result<Cow<'a, [u8]>> {
        match self {
            Self::File(path) => Ok(Cow::Owned(fs::read(path)?)),
            Self::Bytes(bytes) => Ok(Cow::Borrowed(bytes)),
        }
    }

    // Compute the reference from the source entries as they are unpacked.
    // Never reconstruct the reference from the resulting workspace.
    fn unpack(
        self,
        ext: &str,
        target: Extraction<'_>,
        fallback: &str,
    ) -> Result<(WorkspaceSummary, ArchiveSnapshot)> {
        match ext {
            "charx" => {
                let (summary, meta) = match self {
                    Self::File(path) => {
                        unpack_charx_streaming(ArchiveFile::open(path)?.cursor(), target, fallback)?
                    }
                    Self::Bytes(bytes) => {
                        unpack_charx_streaming(Cursor::new(bytes), target, fallback)?
                    }
                };
                Ok((summary, ArchiveSnapshot::streamed_charx(meta, true)))
            }
            "risum" => {
                let (summary, module, hashes) = match self {
                    Self::File(path) => {
                        unpack_risum_streaming(ArchiveFile::open(path)?.cursor(), target, fallback)?
                    }
                    Self::Bytes(bytes) => {
                        unpack_risum_streaming(Cursor::new(bytes), target, fallback)?
                    }
                };
                Ok((summary, ArchiveSnapshot::risum(&module, hashes)))
            }
            "png" | "json" => {
                let archive = parse_card(ext, &self.bytes()?)?;
                let reference = ArchiveSnapshot::card(&archive);
                let summary = unpack_charx_archive(archive, target.path(), fallback)?;
                Ok((summary, reference))
            }
            "risup" => {
                let archive = parse_risup(&self.bytes()?)?;
                let reference = ArchiveSnapshot::risup(&archive);
                let summary = unpack_risup_archive(archive, target.path(), fallback)?;
                Ok((summary, reference))
            }
            _ => Err(unsupported_format(ext)),
        }
    }
}

fn parse_card(ext: &str, bytes: &[u8]) -> Result<CharxArchive> {
    if ext == "png" {
        parse_png_card(bytes)
    } else {
        parse_json_card(bytes)
    }
}

fn unsupported_format(ext: &str) -> UifumiError {
    UifumiError::Format(format!("왕복 검증을 지원하지 않는 파일 형식입니다: .{ext}"))
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn inspect_archive(
    kind: ArtifactKind,
    mut reader: impl Read + Seek,
    compare_module_identity: bool,
) -> Result<ArchiveSnapshot> {
    match kind {
        ArtifactKind::Charx => {
            let meta = inspect_charx_stream(reader)?;
            Ok(ArchiveSnapshot::streamed_charx(
                meta,
                compare_module_identity,
            ))
        }
        ArtifactKind::Risum => {
            let layout = inspect_risum_reader(&mut reader)?;
            let mut hashes = BTreeMap::new();
            for (idx, (offset, len)) in layout.asset_spans.into_iter().enumerate() {
                let hash = hash_risum_asset(&mut reader, offset, len, std::io::sink())?;
                hashes.insert(format!("asset[{idx}]"), hash);
            }
            Ok(ArchiveSnapshot::risum(&layout.module_json, hashes))
        }
        ArtifactKind::Risup => {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(ArchiveSnapshot::risup(&parse_risup(&bytes)?))
        }
    }
}

pub fn unpack_and_verify_fast(
    source_path: &Path,
    target_dir: &Path,
) -> Result<(WorkspaceSummary, WorkspaceDocument, RoundtripReport)> {
    crate::workspace::require_empty_target(target_dir)?;
    let ext = extension(source_path);
    let fallback = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    fs::create_dir_all(target_dir)?;
    if !matches!(ext.as_str(), "charx" | "risum" | "png" | "json" | "risup") {
        return Err(UifumiError::Format(format!(
            "지원하지 않는 파일 형식입니다: .{ext}"
        )));
    }
    let (summary, expected) = ArchiveSource::File(source_path).unpack(
        &ext,
        Extraction::Workspace(target_dir),
        fallback,
    )?;
    let (doc, raw) = load_workspace_with_raw(target_dir)?;
    let actual = inspect_workspace(
        target_dir,
        &doc,
        &raw,
        expected.module_envelope.is_some(),
        matches!(ext.as_str(), "charx" | "risum").then_some(&expected.assets),
    )?;
    let report = expected.compare(&source_path.display().to_string(), actual);
    Ok((summary, doc, report))
}

pub fn verify_unpacked_roundtrip(
    source_path: &Path,
    unpacked_dir: &Path,
) -> Result<RoundtripReport> {
    let ext = extension(source_path);
    let inspect = |kind| inspect_archive(kind, BufReader::new(File::open(source_path)?), true);
    let expected = match ext.as_str() {
        "charx" => inspect(ArtifactKind::Charx)?,
        "risum" => inspect(ArtifactKind::Risum)?,
        "risup" => inspect(ArtifactKind::Risup)?,
        "png" | "json" => ArchiveSnapshot::card(&parse_card(&ext, &fs::read(source_path)?)?),
        _ => return Err(unsupported_format(&ext)),
    };
    let (doc, raw) = load_workspace_with_raw(unpacked_dir)?;
    let actual = inspect_workspace(
        unpacked_dir,
        &doc,
        &raw,
        expected.module_envelope.is_some(),
        None,
    )?;
    Ok(expected.compare(&source_path.display().to_string(), actual))
}

fn verify_source(source: ArchiveSource<'_>, ext: &str, label: &str) -> Result<RoundtripReport> {
    let stage = tempfile::Builder::new()
        .prefix("uifumi_doctor_")
        .tempdir()?;
    let (_, reference) = source.unpack(ext, Extraction::Temporary(&stage), "doctor_probe")?;
    verify_repacked_workspace(stage.path(), &reference, label)
}

fn verify_repacked_workspace(
    stage: &Path,
    reference: &ArchiveSnapshot,
    label: &str,
) -> Result<RoundtripReport> {
    // Unpack already saved the plaintext files. Load them from disk, then read
    // the actual output of the production packer, including every asset.
    let (output, _) = {
        let (doc, raw) = load_workspace_with_raw(stage)?;
        pack_to_spool(stage, &doc, &raw)?
    };
    let actual = inspect_archive(
        reference.kind,
        BufReader::new(output),
        reference.module_envelope.is_some(),
    )?;
    Ok(reference.compare(label, actual))
}

pub fn verify_archive_bytes_roundtrip(
    ext: &str,
    label: &str,
    bytes: &[u8],
) -> Result<RoundtripReport> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    verify_source(ArchiveSource::Bytes(bytes), &ext, label)
}

pub fn verify_archive_roundtrip(source_path: &Path) -> Result<RoundtripReport> {
    verify_source(
        ArchiveSource::File(source_path),
        &extension(source_path),
        &source_path.display().to_string(),
    )
}

pub fn verify_workspace_roundtrip(workspace_dir: &Path) -> Result<RoundtripReport> {
    let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
    verify_loaded_workspace(workspace_dir, &doc, &raw)
}

pub(crate) fn verify_loaded_workspace(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
) -> Result<RoundtripReport> {
    let fname = output_filename(doc);
    let label = format!("{} ({fname})", workspace_dir.display());
    let stage = tempfile::Builder::new()
        .prefix("uifumi_doctor_")
        .tempdir()?;
    let reference = {
        let source = tempfile::NamedTempFile::new()?;
        pack_to_writer(workspace_dir, doc, raw, source.as_file())?;
        ArchiveSource::File(source.path())
            .unpack(
                doc.kind.extension(),
                Extraction::Temporary(&stage),
                "doctor_probe",
            )?
            .1
    };
    verify_repacked_workspace(stage.path(), &reference, &label)
}

pub fn verify_targets_roundtrip_parallel(
    targets: &[ std::path::PathBuf ],
) -> Vec<(std::path::PathBuf, Result<RoundtripReport>)> {
    crate::diagnose::parallel_map(targets, |target| {
        let res = if target.is_dir() {
            verify_workspace_roundtrip(target)
        } else {
            verify_archive_roundtrip(target)
        };
        (target.clone(), res)
    })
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
        codec_charx::{build_charx_bytes, parse_charx_bytes, CharxAsset},
        codec_risum::build_risum,
        codec_risup::{build_risup, RisupArchive, RisupCompressionMode},
        workspace::{
            load_workspace, pack_to_bytes, read_raw_sidecar, save_workspace, unpack_bytes_to_dir,
            write_raw_sidecar,
        },
    };
    use serde_json::{json, Map};

    #[test]
    fn repacked_output_is_checked_against_the_original_assets_and_module_envelope() {
        let module = json!({
            "type": "risuModule", "x-vendor": {"keep": 17},
            "module": {
                "name": "Archive", "id": "m", "description": "",
                "assets": [["sound", "", "ogg"]]
            }
        });
        let asset = vec![7; 65537];
        let risum = build_risum(&module, std::slice::from_ref(&asset)).unwrap();
        let charx = build_charx_bytes(&CharxArchive {
            card: json!({"spec":"chara_card_v3","spec_version":"3.0",
                "data":{"name":"Archive","description":"","first_mes":""}}),
            module_json: Some(module),
            risum_assets: vec![asset.clone()],
            assets: vec![CharxAsset {
                path: "assets/other/sound.ogg".into(),
                data: asset,
            }],
            x_meta: BTreeMap::from([("vendor".into(), json!({"version":2}))]),
            extra_entries: vec![CharxAsset {
                path: "readme.bin".into(),
                data: vec![42],
            }],
        })
        .unwrap();

        for (ext, bytes) in [("risum", risum), ("charx", charx)] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join(format!("input.{ext}"));
            let stage = temp.path().join("stage");
            fs::write(&source, &bytes).unwrap();
            let (_, reference) = ArchiveSource::File(&source)
                .unpack(ext, Extraction::Workspace(&stage), "test")
                .unwrap();
            let clean = verify_repacked_workspace(&stage, &reference, ext).unwrap();
            assert!(clean.ok, "{clean:?}");

            // Corrupt only the staged files, leaving a structurally valid archive
            // with the original asset lengths and updated ZIP checksums.
            let asset_path = &load_workspace(&stage).unwrap().assets[0].path;
            fs::write(stage.join(asset_path), vec![8; 65537]).unwrap();
            let mut raw = read_raw_sidecar(&stage);
            raw.module_json
                .as_mut()
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("x-vendor");
            raw.charx_risum_assets_b64.clear();
            raw.extra_entries_b64.clear();
            raw.x_meta.clear();
            write_raw_sidecar(&stage, &raw).unwrap();
            for report in [
                verify_repacked_workspace(&stage, &reference, ext).unwrap(),
                verify_unpacked_roundtrip(&source, &stage).unwrap(),
            ] {
                assert!(!report.ok);
                assert!(report
                    .drifts
                    .iter()
                    .any(|d| d.pointer == "/module_envelope/x-vendor"));
                assert!(report
                    .asset_mismatches
                    .iter()
                    .any(|m| m.contains("해시 불일치")));
                if ext == "charx" {
                    assert!(report.drifts.iter().any(|d| d.pointer == "/x_meta/vendor"));
                    assert!(report
                        .asset_mismatches
                        .iter()
                        .any(|m| m.contains("module.risum[0]")));
                    assert!(report
                        .asset_mismatches
                        .iter()
                        .any(|m| m.contains("extra:readme.bin")));
                }
            }
            assert_eq!(fs::read(&source).unwrap(), bytes);
        }
    }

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
                            "customLoreFlag": "preserve-me\n\n"
                        }
                    ],
                    "regex": [
                        {
                            "comment": "상태창",
                            "in": "\\[HP:(\\d+)\\]",
                            "out": "<b>$1</b>\n\n",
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
                        {
                            "type": "plain",
                            "type2": "main",
                            "role": "system",
                            "name": "메인",
                            "innerFormat": "<d>\n{{slot}}\n</d>\n\n",
                            "text": "서술"
                        },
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

    #[test]
    fn unpack_and_verify_fast_detects_asset_tampering_without_repacking() {
        let stage = tempfile::tempdir().unwrap();
        let src_charx = stage.path().join("sample.charx");
        let dst_dir = stage.path().join("unpacked");
        let bytes = build_charx_bytes(&CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "FastVerifyBot",
                    "description": "desc",
                    "first_mes": "hi"
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![CharxAsset {
                path: "assets/other/hero.png".into(),
                data: vec![0x89, 0x50, 0x4E, 0x47, 1, 2, 3, 4],
            }],
            x_meta: BTreeMap::new(),
            extra_entries: vec![],
        })
        .unwrap();
        fs::write(&src_charx, &bytes).unwrap();

        let (summary, doc, report) = unpack_and_verify_fast(&src_charx, &dst_dir).unwrap();
        assert_eq!(summary.asset_count, 1);
        assert_eq!(doc.manifest.name, "FastVerifyBot");
        assert!(report.ok, "drifts={:?} assets={:?}", report.drifts, report.asset_mismatches);

        fs::write(dst_dir.join("assets").join("other").join("hero.png"), b"tampered").unwrap();
        let tampered = verify_unpacked_roundtrip(&src_charx, &dst_dir).unwrap();
        assert!(!tampered.ok);
        assert_eq!(tampered.asset_mismatches.len(), 1);
    }

    #[test]
    fn charx_manifest_module_id_and_namespace_write_back_and_doctor_detects_drift() {
        let stage = tempfile::tempdir().unwrap();
        let src = stage.path().join("orig.charx");
        let ws = stage.path().join("ws");

        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": { "name": "ModMetaBot", "description": "d", "first_mes": "hi" }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "ModMetaBot Module",
                    "description": "Original Module",
                    "id": "orig-mod-id",
                    "namespace": "orig-ns",
                    "lorebook": [],
                    "regex": [],
                    "trigger": [],
                    "assets": []
                }
            })),
            risum_assets: vec![],
            assets: vec![],
            x_meta: BTreeMap::new(),
            extra_entries: vec![],
        };
        let bytes = build_charx_bytes(&archive).unwrap();
        fs::write(&src, &bytes).unwrap();

        let (_, mut doc, rt) = unpack_and_verify_fast(&src, &ws).unwrap();
        assert!(rt.ok, "drifts: {:?}", rt.drifts);
        assert_eq!(doc.manifest.module_id.as_deref(), Some("orig-mod-id"));
        assert_eq!(doc.manifest.module_namespace.as_deref(), Some("orig-ns"));

        doc.manifest.module_id = Some("updated-mod-id".into());
        doc.manifest.module_namespace = Some("updated-ns".into());
        save_workspace(&ws, &doc).unwrap();

        let (_, _, packed) = pack_to_bytes(&ws).unwrap();
        let reparsed = parse_charx_bytes(&packed).unwrap();
        let mod_obj = reparsed.module_json.as_ref().unwrap().get("module").unwrap();
        assert_eq!(mod_obj["id"], json!("updated-mod-id"));
        assert_eq!(mod_obj["namespace"], json!("updated-ns"));

        let drifted = verify_unpacked_roundtrip(&src, &ws).unwrap();
        assert!(!drifted.ok);
        assert!(drifted.drifts.iter().any(|d| d.pointer == "/module_extras/id"));
        assert!(drifted.drifts.iter().any(|d| d.pointer == "/module_extras/namespace"));
    }

    #[test]
    fn pack_to_bytes_is_deterministic_for_charx_and_risum() {
        let stage = tempfile::tempdir().unwrap();
        let json_ws = stage.path().join("json_ws");
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": { "name": "DetBot", "description": "desc", "first_mes": "hi" }
        });
        unpack_bytes_to_dir("json", "det", &serde_json::to_vec(&card).unwrap(), &json_ws).unwrap();
        let (_, _, b1) = pack_to_bytes(&json_ws).unwrap();
        let (_, _, b2) = pack_to_bytes(&json_ws).unwrap();
        assert_eq!(b1, b2);

        let risum_ws = stage.path().join("risum_ws");
        let mod_doc = json!({
            "type": "risuModule",
            "module": {
                "name": "DetMod",
                "description": "d",
                "lorebook": [],
                "regex": [],
                "trigger": [],
                "assets": []
            }
        });
        let raw_risum = build_risum(&mod_doc, &[]).unwrap();
        unpack_bytes_to_dir("risum", "detmod", &raw_risum, &risum_ws).unwrap();
        let (_, _, r1) = pack_to_bytes(&risum_ws).unwrap();
        let (_, _, r2) = pack_to_bytes(&risum_ws).unwrap();
        assert_eq!(r1, r2);
    }

    #[test]
    fn ccv3_lore_preserves_ids_and_custom_extensions_without_default_frontmatter_bloat() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("ccv3_ws");
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "LoreIdBot",
                "description": "desc",
                "first_mes": "hi",
                "character_book": {
                    "entries": [
                        {
                            "id": "550e8400-e29b-41d4-a716-446655440000",
                            "keys": ["castle"],
                            "secondary_keys": [],
                            "comment": "UUID Entry",
                            "content": "Stone walls.",
                            "enabled": true,
                            "insertion_order": 100,
                            "constant": false,
                            "selective": false,
                            "position": "before_char",
                            "use_regex": false,
                            "extensions": {
                                "depth": 0,
                                "selectiveLogic": 0,
                                "addMemo": true,
                                "excludeRecursion": true,
                                "displayIndex": 99,
                                "probability": 100,
                                "useProbability": true,
                                "group": "",
                                "groupOverride": false,
                                "groupWeight": 100,
                                "scanDepth": 3,
                                "caseSensitive": null,
                                "matchWholeWords": null,
                                "useGroupScoring": null,
                                "automationId": "",
                                "role": null,
                                "vectorized": false
                            }
                        },
                        {
                            "id": 42,
                            "keys": ["sword"],
                            "secondary_keys": [],
                            "comment": "Int Entry",
                            "content": "Sharp blade.",
                            "enabled": true,
                            "insertion_order": 100,
                            "constant": false,
                            "selective": false,
                            "position": "before_char",
                            "use_regex": false,
                            "extensions": {
                                "depth": 0,
                                "selectiveLogic": 0,
                                "addMemo": true,
                                "excludeRecursion": false,
                                "probability": 100,
                                "useProbability": true,
                                "group": "",
                                "groupOverride": false,
                                "groupWeight": 100,
                                "scanDepth": null,
                                "caseSensitive": null,
                                "matchWholeWords": null,
                                "useGroupScoring": null,
                                "automationId": "",
                                "role": null,
                                "vectorized": false
                            }
                        },
                        {
                            "id": "0",
                            "keys": ["shield"],
                            "secondary_keys": [],
                            "comment": "NumStr Entry",
                            "content": "Iron shield.",
                            "enabled": true,
                            "insertion_order": 100,
                            "constant": false,
                            "selective": false,
                            "position": "before_char",
                            "use_regex": false
                        }
                    ]
                }
            }
        });
        let raw_json = serde_json::to_vec(&card).unwrap();
        unpack_bytes_to_dir("json", "loreid", &raw_json, &ws).unwrap();

        let doc = load_workspace(&ws).unwrap();
        assert_eq!(doc.lorebook.len(), 3);
        let uuid_ext = doc.lorebook[0]
            .extra
            .get("extensions")
            .and_then(|v| v.as_object())
            .expect("non-default extensions preserved");
        assert_eq!(uuid_ext.len(), 2);
        assert_eq!(uuid_ext.get("excludeRecursion"), Some(&json!(true)));
        assert_eq!(uuid_ext.get("scanDepth"), Some(&json!(3)));
        assert!(
            doc.lorebook[1].extra.is_empty(),
            "default-only CCv3 extensions must not pollute frontmatter extra: {:?}",
            doc.lorebook[1].extra
        );

        let (_, _, packed) = pack_to_bytes(&ws).unwrap();
        let reparsed = parse_charx_bytes(&packed).unwrap();
        let entries = reparsed.card["data"]["character_book"]["entries"]
            .as_array()
            .unwrap();
        assert_eq!(entries[0]["id"], json!("550e8400-e29b-41d4-a716-446655440000"));
        assert_eq!(entries[0]["extensions"]["excludeRecursion"], json!(true));
        assert_eq!(entries[0]["extensions"]["scanDepth"], json!(3));
        assert_eq!(entries[1]["id"], json!(42));
        assert_eq!(entries[2]["id"], json!("0"));

        let mod_entries = reparsed.module_json.unwrap()["module"]["lorebook"]
            .as_array()
            .unwrap()
            .clone();
        assert!(mod_entries[2].get("__uifumi_ccv3_id_str__").is_none());

        let report = verify_archive_bytes_roundtrip("json", "loreid.json", &raw_json).unwrap();
        assert!(report.ok, "drifts: {:?}", report.drifts);
    }

    #[test]
    fn numeric_character_version_and_risup_role2_roundtrip_zero_drift() {
        let stage = tempfile::tempdir().unwrap();
        let card_ws = stage.path().join("num_ver");
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "Kaleido",
                "description": "Desc",
                "first_mes": "Hi",
                "post_history_instructions": "",
                "creator_notes": "",
                "mes_example": "",
                "creator": "Author",
                "character_version": 5,
                "tags": [],
                "alternate_greetings": [],
                "character_book": { "entries": [] },
                "extensions": { "risuai": {} }
            }
        });
        let raw_json = serde_json::to_vec(&card).unwrap();
        unpack_bytes_to_dir("json", "num_ver", &raw_json, &card_ws).unwrap();

        let doc = load_workspace(&card_ws).unwrap();
        assert_eq!(doc.manifest.version, "5");
        let (_, _, packed) = pack_to_bytes(&card_ws).unwrap();
        let reparsed = parse_charx_bytes(&packed).unwrap();
        assert_eq!(reparsed.card["data"]["character_version"], json!(5));
        let card_rep = verify_archive_bytes_roundtrip("json", "num_ver.json", &raw_json).unwrap();
        assert!(card_rep.ok, "card drifts: {:?}", card_rep.drifts);

        let risup_ws = stage.path().join("role2_preset");
        let preset_json = json!({
            "name": "PhemeSample",
            "mainPrompt": "",
            "jailbreak": "",
            "globalNote": "",
            "promptTemplate": [
                {
                    "type": "authornote",
                    "role2": "user",
                    "defaultText": "Stay vivid",
                    "innerFormat": "<an>{{slot}}</an>"
                },
                {
                    "type": "plain",
                    "type2": "globalNote",
                    "role": "user",
                    "text": ""
                }
            ]
        });
        let risup_bytes = build_risup(&RisupArchive {
            preset: preset_json,
            envelope_extras: Map::new(),
            compression_mode: RisupCompressionMode::Gzip,
        })
        .unwrap();
        unpack_bytes_to_dir("risup", "role2_preset", &risup_bytes, &risup_ws).unwrap();
        let pdoc = load_workspace(&risup_ws).unwrap();
        assert_eq!(pdoc.prompts[0].role2.as_deref(), Some("user"));
        assert_eq!(pdoc.prompts[0].default_text.as_deref(), Some("Stay vivid"));
        assert!(
            pdoc.prompts[0].extra.is_empty(),
            "role2 should be promoted out of extra: {:?}",
            pdoc.prompts[0].extra
        );
        let risup_rep =
            verify_archive_bytes_roundtrip("risup", "role2_preset.risup", &risup_bytes).unwrap();
        assert!(risup_rep.ok, "risup drifts: {:?}", risup_rep.drifts);
    }
}
