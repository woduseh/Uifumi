use super::{
    client::{parse_json_or_err, UimoriClient},
    save_uimori_link, AssetStatEntry, UimoriLinkState, UimoriPushResult,
};
use crate::{
    codec_risup::strip_sensitive_keys,
    workspace::{build_risup_doc_value, ArtifactKind, RawSidecar, WorkspaceDocument},
    Result,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

pub(super) fn reconcile_risup_values(toggles_text: &str, existing_values: &Value) -> Value {
    let existing_obj = existing_values.as_object();
    let mut next = serde_json::Map::new();

    for raw_line in toggles_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('=') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('=').collect();
        if parts.len() < 2 {
            continue;
        }
        let key = parts[0].trim();
        if key.is_empty() {
            continue;
        }
        let kind = parts.get(2).map(|s| s.trim()).unwrap_or("check");
        if matches!(kind, "group" | "groupEnd" | "divider" | "caption") {
            continue;
        }

        let prev_str = existing_obj.and_then(|m| m.get(key)).map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => if *b { "1".into() } else { "0".into() },
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        });

        let resolved = match kind {
            "text" | "textarea" => prev_str.unwrap_or_default(),
            "select" => {
                let opt_str = parts.get(3..).map(|s| s.join("=")).unwrap_or_default();
                let opt_count = if opt_str.is_empty() {
                    0
                } else {
                    opt_str.split(',').count()
                };
                match prev_str.as_deref().and_then(|s| s.parse::<usize>().ok()) {
                    Some(idx) if opt_count > 0 && idx < opt_count => idx.to_string(),
                    _ => "0".to_string(),
                }
            }
            _ => match prev_str.as_deref() {
                Some("1" | "true") => "1".to_string(),
                _ => "0".to_string(),
            },
        };
        next.insert(key.to_string(), Value::String(resolved));
    }

    Value::Object(next)
}


pub(super) fn sync_preset_in_place(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    link: &UimoriLinkState,
    current_hashes: &BTreeMap<String, String>,
    current_stats: &BTreeMap<String, AssetStatEntry>,
) -> Result<Option<UimoriPushResult>> {
            if link.resource_kind != "prompt-preset" {
                return Ok(None);
            }
            let get_resp = client.get_bytes(&format!("/api/resources/prompt-preset/{}", link.target_id))?;
            if get_resp.status == 404 {
                return Ok(None);
            }
            let existing = parse_json_or_err(&get_resp, "프리셋 조회")?;
            let revision = existing.get("revision").and_then(|v| v.as_i64()).unwrap_or(1);
            let role = existing
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("main")
                .to_string();
            let mut program = existing.get("program").cloned().unwrap_or_else(|| json!({}));
            let raw_values = existing.get("values").cloned().unwrap_or_else(|| json!({}));
            let values = reconcile_risup_values(&doc.toggles, &raw_values);

            let mut updated_preset = build_risup_doc_value(doc, raw);
            strip_sensitive_keys(&mut updated_preset);
            if let Some(nrp) = program
                .get_mut("nativeRisuPreset")
                .and_then(|v| v.as_object_mut())
            {
                nrp.insert("preset".into(), updated_preset);
            } else {
                return Ok(None);
            }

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
            if save_resp.status == 404 {
                return Ok(None);
            }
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
                    target_id: link.target_id.clone(),
                    title: doc.manifest.name.clone(),
                    last_revision: next_rev,
                    asset_hashes: current_hashes.clone(),
                    asset_stats: current_stats.clone(),
                },
            )?;

            Ok(Some(UimoriPushResult {
                artifact_kind: ArtifactKind::Risup,
                title: doc.manifest.name.clone(),
                target_id: link.target_id.clone(),
                created: false,
                synced_in_place: true,
                revision: next_rev,
                chat_id: None,
                byte_size: payload_bytes.len() as u64,
            }))
}
