use super::{
    client::{parse_json_or_err, UimoriClient},
    save_uimori_link,
    sync_assets::AssetSnapshot,
    LinkedWorkspace, UimoriLinkState, UimoriPushResult,
};
use crate::{
    codec_risup::strip_sensitive_keys,
    diagnose_rules::{parse_risu_toggles_detailed, RisuToggleControlKind},
    workspace::{build_risup_doc_value, ArtifactKind},
    Result, UifumiError,
};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn reconcile_risup_values(toggles_text: &str, existing_values: &Value) -> Value {
    let existing_obj = existing_values.as_object();
    let mut next = serde_json::Map::new();

    for ctrl in parse_risu_toggles_detailed(toggles_text, None) {
        let prev_str = existing_obj.and_then(|m| m.get(&ctrl.key)).map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => if *b { "1".into() } else { "0".into() },
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        });

        let resolved = match &ctrl.kind {
            RisuToggleControlKind::Text | RisuToggleControlKind::Textarea => {
                prev_str.unwrap_or_default()
            }
            RisuToggleControlKind::Select(opts) => {
                let opt_count = opts.len();
                match prev_str.as_deref().and_then(|s| s.parse::<usize>().ok()) {
                    Some(idx) if opt_count > 0 && idx < opt_count => idx.to_string(),
                    _ => "0".to_string(),
                }
            }
            RisuToggleControlKind::Switch => match prev_str.as_deref() {
                Some("1" | "true") => "1".to_string(),
                _ => "0".to_string(),
            },
        };
        next.insert(ctrl.key, Value::String(resolved));
    }

    Value::Object(next)
}

pub(super) fn check_preset_target(
    link: &UimoriLinkState,
    existing: &Value,
    expected_revision: Option<i64>,
) -> Result<i64> {
    if let Some(kind) = super::native_preset_program_kind(existing) {
        return Err(super::native_preset_unsupported_error(
            &link.target_id,
            kind,
        ));
    }
    let revision = super::resolve_sync_revision(&link.target_id, expected_revision, existing)?;
    if !existing
        .pointer("/program/nativeRisuPreset")
        .is_some_and(Value::is_object)
    {
        return Err(UifumiError::Format(format!(
            "서재 프리셋({})에 Risu 프리셋(program.nativeRisuPreset)이 없어 인플레이스 동기화할 수 없습니다. 네이티브 프리셋은 Uimori MCP(resource_read / resource_patch / resource_save)를 사용해 주세요.",
            link.target_id
        )));
    }

    Ok(revision)
}

pub(super) fn sync_preset_in_place(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    linked: &LinkedWorkspace,
    snapshot: AssetSnapshot,
    expected_revision: Option<i64>,
) -> Result<Option<UimoriPushResult>> {
    let LinkedWorkspace { doc, raw, link, .. } = linked;
    if link.resource_kind != "prompt-preset" {
        return Ok(None);
    }
    let get_resp = client.get_bytes(&format!("/api/resources/prompt-preset/{}", link.target_id))?;
    let mut existing = parse_json_or_err(&get_resp, "프리셋 조회")?;
    let revision = check_preset_target(link, &existing, expected_revision)?;
    let role = existing
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("main")
        .to_string();
    let mut program = existing["program"].take();
    let values = reconcile_risup_values(&doc.toggles, &existing["values"]);

    let mut updated_preset = build_risup_doc_value(doc, raw);
    strip_sensitive_keys(&mut updated_preset);
    program["nativeRisuPreset"]["preset"] = updated_preset;

    let save_payload = json!({
        "kind": "prompt-preset",
        "id": link.target_id,
        "expectedRevision": revision,
        "model": {
            "title": doc.manifest.name,
            "role": role,
            "program": program,
            "values": values
        }
    });
    let payload_bytes = serde_json::to_vec(&save_payload)?;
    let save_resp = client.post_bytes("/api/resources/save", "application/json", &payload_bytes)?;
    let saved = parse_json_or_err(&save_resp, "프리셋 인플레이스 반영")?;
    let next_rev = saved
        .pointer("/saved/revision")
        .and_then(|v| v.as_i64())
        .or(Some(revision + 1));

    save_uimori_link(
        workspace_dir,
        &UimoriLinkState {
            base_url: client.base.clone(),
            resource_kind: "prompt-preset".into(),
            content_kind: None,
            persona_sync: None,
            target_id: link.target_id.clone(),
            title: doc.manifest.name.clone(),
            last_revision: next_rev,
            asset_hashes: snapshot.hashes,
            asset_stats: snapshot.stats,
        },
    )?;

    Ok(Some(UimoriPushResult {
        artifact_kind: ArtifactKind::Risup,
        title: doc.manifest.name.clone(),
        target_id: link.target_id.clone(),
        created: false,
        synced_in_place: true,
        persona_sync: None,
        warnings: Vec::new(),
        unsupported_findings: Vec::new(),
        revision: next_rev,
        chat_id: None,
        byte_size: payload_bytes.len() as u64,
    }))
}
