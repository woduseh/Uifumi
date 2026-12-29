use super::{
    parse_json_or_err, read_link, resolve_sync_revision, validate_path_segment, write_link,
    UimoriClient, UimoriPushResult, NATIVE_PERSONA_FORMAT,
};
use crate::{Result, UifumiError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PersonaSync {
    Risu,
    Native,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UnsupportedFinding {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "unknown"))]
    pub params: Option<Value>,
    pub message: String,
}

// Modern receipts have their own UUID. Only a matching item identifies the
// imported resource. Older single-ID responses have no items array.
pub(super) fn registered_target(
    applied: &Value,
    content_kind: Option<&str>,
) -> Result<(String, i64)> {
    let key = content_kind.unwrap_or("prompt");
    let receipt = &applied["receipt"];
    let item = if content_kind.is_none() && applied["preset"]["id"].is_string() {
        Some(&applied["preset"])
    } else if let Some(items) = receipt.get("items") {
        items.as_array().and_then(|rows| match rows.as_slice() {
            [single] if single.get("key").is_none() => Some(single),
            _ => rows.iter().find(|row| row["key"] == key),
        })
    } else {
        Some(receipt)
    };
    let id = item
        .and_then(|row| row["id"].as_str())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            UifumiError::Format(
                "등록 응답에 대상 ID가 없습니다. 재시도 전 서재를 확인하세요.".into(),
            )
        })?;
    let revision = item.and_then(|row| row["revision"].as_i64()).unwrap_or(1);
    Ok((id.to_owned(), revision))
}

fn unsupported_finding(item: &Value) -> Option<UnsupportedFinding> {
    if item["level"] != "unsupported" {
        return None;
    }
    let code = item["code"].as_str().unwrap_or("unknown");
    let params = &item["params"];
    let text = |key: &str| params[key].as_str().unwrap_or("?");
    let message = match code {
        "asset-unavailable" => "외부 이미지나 찾을 수 없는 첨부 파일은 가져오지 않았습니다.".into(),
        "asset-invalid" => "읽을 수 없거나 처리 한도를 넘는 이미지는 제외했습니다.".into(),
        "asset-format" => "PNG·JPEG·WebP·AVIF·GIF 이외의 첨부 형식은 지원하지 않습니다.".into(),
        "lore-inline-directive" => "로어 본문 중간의 @@ 지시문은 일반 텍스트로 남습니다.".into(),
        "lore-decorator-placement" => format!(
            "로어 배치에 @@{} 지시문을 적용하지 않습니다.",
            text("decorator")
        ),
        "lore-decorator-unknown" => {
            let more = params["more"]
                .as_u64()
                .filter(|n| *n > 0)
                .map(|n| format!(" 외 {n}개"))
                .unwrap_or_default();
            format!(
                "알 수 없는 지시문({}{more})은 로어 본문에서 제외되며 Risu 원문에만 남습니다.",
                text("names")
            )
        }
        "RISU_PRESET_UNSUPPORTED_BLOCK" => format!(
            "프리셋 {}번 블록({})은 저장되지만 실행되지 않습니다.",
            params["position"]
                .as_u64()
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".into()),
            text("type")
        ),
        "RISU_PRESET_HOST_SETTING" => format!(
            "Risu 내장 프롬프트 설정({})은 적용하지 않습니다.",
            text("setting")
        ),
        _ => format!("Uimori에서 지원하지 않는 항목입니다 ({code})."),
    };
    Some(UnsupportedFinding {
        code: code.into(),
        params: item.get("params").cloned(),
        message,
    })
}

// prepare.format describes the upload. Only the stored resource distinguishes a
// converted persona from a Risu package. Never infer it from local CBS syntax.
fn probe_persona(client: &mut UimoriClient, id: &str) -> Option<PersonaSync> {
    validate_path_segment(id, "Uimori 페르소나").ok()?;
    let resp = client
        .get_bytes(&format!("/api/resources/content/{id}"))
        .ok()?;
    let stored = parse_json_or_err(&resp, "등록한 페르소나 조회").ok()?;
    stored_persona(id, &stored)
}

pub(super) fn stored_persona(id: &str, stored: &Value) -> Option<PersonaSync> {
    if resolve_sync_revision(id, None, stored).ok()? < 1 || stored["kind"] != "persona" {
        return None;
    }
    if stored["format"] == NATIVE_PERSONA_FORMAT {
        return Some(PersonaSync::Native);
    }
    (stored.get("format").is_none() && stored["package"]["nativeRisu"].is_object())
        .then_some(PersonaSync::Risu)
}

pub(super) fn resolve_pending_link(
    dir: &Path,
    base: &str,
    id: &str,
    status: PersonaSync,
) -> Result<()> {
    // An explicit relink or another push may have completed during the probe.
    if let Some(mut file) = read_link(dir)? {
        if file.link.base_url == base
            && file.link.target_id == id
            && file.link.persona_sync == Some(PersonaSync::Unknown)
        {
            file.link.persona_sync = Some(status);
            write_link(dir, &file.link, file.had_local_onboarding)?;
        }
    }
    Ok(())
}

impl UimoriPushResult {
    pub(super) fn report_findings(&mut self, prepared: &Value) {
        self.unsupported_findings = prepared["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(unsupported_finding)
            .collect();
        let count = self.unsupported_findings.len();
        if count > 0 {
            self.warnings.push(format!(
                "Uimori 미지원 항목 {count}건이 있어 일부 내용이 적용되지 않거나 다르게 동작할 수 있습니다."
            ));
        }
    }

    pub(super) fn check_persona(&mut self, client: &mut UimoriClient, workspace_dir: &Path) {
        let status = probe_persona(client, &self.target_id).unwrap_or(PersonaSync::Unknown);
        self.persona_sync = Some(status);
        match status {
            PersonaSync::Risu => {}
            PersonaSync::Native => self.warnings.push(
                "Uimori가 캐릭터 카드를 네이티브 페르소나(native-persona-v1)로 변환했습니다. 일부 카드 메타데이터나 필드(Uimori 1.6.0에서는 성격·시나리오·첫 메시지 등)가 보존되지 않을 수 있으며 Uifumi로 동기화하거나 .charx로 다시 내보낼 수 없습니다. 원본 공방을 보관하고 Uimori 스튜디오 또는 MCP에서 편집하세요.".into(),
            ),
            PersonaSync::Unknown => {
                self.warnings.push(format!(
                    "등록한 페르소나({})의 동기화 가능 여부를 확인하지 못했습니다. 원본 공방을 보관하세요. 새로 등록하지 말고 일반 푸시로 같은 ID를 다시 확인하세요. Risu 형식이면 변경 사항이 반영됩니다.",
                    self.target_id
                ));
                return;
            }
        }
        if resolve_pending_link(workspace_dir, &client.base, &self.target_id, status).is_err() {
            self.warnings
                .push("등록 ID는 저장했지만 연결 파일에 동기화 상태를 갱신하지 못했습니다.".into());
        }
    }
}
