use crate::{
    workspace::{pack_to_bytes, ArtifactKind},
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UimoriPushRequest {
    pub base_url: String,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default = "default_create_chat")]
    pub create_chat: bool,
}

fn default_create_chat() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UimoriPushResult {
    pub artifact_kind: ArtifactKind,
    pub title: String,
    pub target_id: String,
    pub created: bool,
    pub chat_id: Option<String>,
    pub byte_size: u64,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn extract_origin(base_url: &str) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(UifumiError::Format(format!(
            "유효한 Uimori URL 형식이 아닙니다: {base_url}"
        )));
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || (scheme != "http" && scheme != "https") {
        return Err(UifumiError::Format(format!(
            "유효한 http/https Uimori URL이 아닙니다: {base_url}"
        )));
    }
    Ok(format!("{scheme}://{host}"))
}

struct HttpResponse {
    status: u16,
    body: String,
}

fn curl_request(
    method: &str,
    url: &str,
    origin: &str,
    cookie_jar: &Path,
    content_type: Option<&str>,
    body_file: Option<&Path>,
    tmp_dir: &Path,
) -> Result<HttpResponse> {
    let out_file = tmp_dir.join(format!("resp_{}.bin", Uuid::new_v4()));
    let mut cmd = Command::new("curl.exe");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.arg("--silent")
        .arg("--show-error")
        .arg("--request")
        .arg(method)
        .arg("--connect-timeout")
        .arg("10")
        .arg("--max-time")
        .arg("120")
        .arg("--cookie")
        .arg(cookie_jar)
        .arg("--cookie-jar")
        .arg(cookie_jar)
        .arg("-H")
        .arg(format!("Origin: {origin}"))
        .arg("--output")
        .arg(&out_file)
        .arg("--write-out")
        .arg("%{http_code}");

    if let Some(ct) = content_type {
        cmd.arg("-H").arg(format!("Content-Type: {ct}"));
    }
    if let Some(bf) = body_file {
        cmd.arg("--data-binary").arg(format!("@{}", bf.display()));
    }
    cmd.arg(url);

    let output = cmd.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(UifumiError::Format(format!(
            "Uimori 서버에 연결하지 못했습니다 ({url}): {stderr}"
        )));
    }
    let code_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let status: u16 = code_str.parse().unwrap_or(0);
    let body = fs::read_to_string(&out_file).unwrap_or_default();
    let _ = fs::remove_file(&out_file);
    Ok(HttpResponse { status, body })
}

fn parse_json_or_err(resp: &HttpResponse, step: &str) -> Result<Value> {
    if resp.status == 401 {
        return Err(UifumiError::Format(
            "Uimori 인증이 필요합니다 (401). 연결 설정에서 접속 토큰을 확인해 주세요.".into(),
        ));
    }
    if resp.status < 200 || resp.status >= 300 {
        let detail = serde_json::from_str::<Value>(&resp.body)
            .ok()
            .and_then(|v| {
                v.get("message")
                    .or_else(|| v.get("error"))
                    .or_else(|| v.get("code"))
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| resp.body.chars().take(240).collect());
        return Err(UifumiError::Format(format!(
            "Uimori {step} 실패 (HTTP {}): {detail}",
            resp.status
        )));
    }
    serde_json::from_str::<Value>(&resp.body).map_err(Into::into)
}

pub fn push_to_uimori(workspace_dir: &Path, req: &UimoriPushRequest) -> Result<UimoriPushResult> {
    let base = req.base_url.trim().trim_end_matches('/');
    let origin = extract_origin(base)?;

    let tmp_root = std::env::temp_dir().join(format!("uifumi_uimori_{}", Uuid::new_v4()));
    fs::create_dir_all(&tmp_root)?;
    let _guard = TempDirGuard(tmp_root.clone());
    let cookie_jar = tmp_root.join("cookies.txt");

    // 1. Check session & authenticate if required
    let session_resp = curl_request(
        "GET",
        &format!("{base}/api/session"),
        &origin,
        &cookie_jar,
        None,
        None,
        &tmp_root,
    )?;
    let session_json = parse_json_or_err(&session_resp, "세션 확인")?;
    let required = session_json
        .get("required")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let authenticated = session_json
        .get("authenticated")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if required && !authenticated {
        let token = req
            .access_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                UifumiError::Format(
                    "Uimori 접속 토큰이 필요합니다. 연결 설정에서 접속 토큰을 입력해 주세요."
                        .into(),
                )
            })?;
        let login_file = tmp_root.join("login.json");
        fs::write(&login_file, serde_json::to_vec(&json!({ "token": token }))?)?;
        let login_resp = curl_request(
            "POST",
            &format!("{base}/api/session"),
            &origin,
            &cookie_jar,
            Some("application/json"),
            Some(&login_file),
            &tmp_root,
        )?;
        let _ = fs::remove_file(&login_file);
        parse_json_or_err(&login_resp, "로그인")?;
    }

    // 2. Pack current workspace in memory
    let (file_name, kind, bytes) = pack_to_bytes(workspace_dir)?;
    let byte_size = bytes.len() as u64;

    match kind {
        ArtifactKind::Charx | ArtifactKind::Risum => {
            let bin_file = tmp_root.join("payload.bin");
            fs::write(&bin_file, &bytes)?;
            let upload_resp = curl_request(
                "POST",
                &format!("{base}/api/uploads"),
                &origin,
                &cookie_jar,
                Some("application/octet-stream"),
                Some(&bin_file),
                &tmp_root,
            )?;
            let _ = fs::remove_file(&bin_file);
            let upload_json = parse_json_or_err(&upload_resp, "파일 업로드")?;
            let upload_id = upload_json
                .get("uploadId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori 업로드 응답에 uploadId가 없습니다.".into())
                })?;

            let uimori_kind = if kind == ArtifactKind::Charx {
                "bot"
            } else {
                "module"
            };
            let source_obj = json!({ "name": file_name, "uploadId": upload_id });

            let prep_file = tmp_root.join("prepare.json");
            fs::write(
                &prep_file,
                serde_json::to_vec(&json!({
                    "source": source_obj,
                    "kind": uimori_kind,
                }))?,
            )?;
            let prep_resp = curl_request(
                "POST",
                &format!("{base}/api/risu-imports/prepare"),
                &origin,
                &cookie_jar,
                Some("application/json"),
                Some(&prep_file),
                &tmp_root,
            )?;
            let prep_json = parse_json_or_err(&prep_resp, "임포트 준비")?;
            let digest = prep_json
                .get("digest")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori prepare 응답에 digest가 없습니다.".into())
                })?;
            let title = prep_json
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(&file_name)
                .to_string();

            let mut apply_payload = json!({
                "idempotencyKey": Uuid::new_v4().to_string(),
                "digest": digest,
                "kind": uimori_kind,
                "source": { "name": file_name, "uploadId": upload_id },
                "createChat": req.create_chat && kind == ArtifactKind::Charx,
                "allowPartial": true,
            });
            if let Some(pid) = prep_json.get("preparedId").and_then(|v| v.as_str()) {
                apply_payload
                    .as_object_mut()
                    .unwrap()
                    .insert("preparedId".into(), Value::String(pid.to_string()));
            }

            let apply_file = tmp_root.join("apply.json");
            fs::write(&apply_file, serde_json::to_vec(&apply_payload)?)?;
            let apply_resp = curl_request(
                "POST",
                &format!("{base}/api/risu-imports/apply"),
                &origin,
                &cookie_jar,
                Some("application/json"),
                Some(&apply_file),
                &tmp_root,
            )?;
            let apply_json = parse_json_or_err(&apply_resp, "임포트 반영")?;
            let target_id = apply_json
                .pointer("/receipt/id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let created = apply_json
                .pointer("/receipt/created")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let chat_id = apply_json
                .pointer("/chat/id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            Ok(UimoriPushResult {
                artifact_kind: kind,
                title,
                target_id,
                created,
                chat_id,
                byte_size,
            })
        }
        ArtifactKind::Risup => {
            let source_obj = json!({
                "name": file_name,
                "base64": B64.encode(&bytes),
            });
            let prep_file = tmp_root.join("preset_prepare.json");
            fs::write(
                &prep_file,
                serde_json::to_vec(&json!({ "source": source_obj }))?,
            )?;
            let prep_resp = curl_request(
                "POST",
                &format!("{base}/api/risu-preset-imports/prepare"),
                &origin,
                &cookie_jar,
                Some("application/json"),
                Some(&prep_file),
                &tmp_root,
            )?;
            let prep_json = parse_json_or_err(&prep_resp, "프리셋 준비")?;
            let digest = prep_json
                .get("digest")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori 프리셋 prepare 응답에 digest가 없습니다.".into())
                })?;
            let title = prep_json
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(&file_name)
                .to_string();

            let apply_file = tmp_root.join("preset_apply.json");
            fs::write(
                &apply_file,
                serde_json::to_vec(&json!({
                    "idempotencyKey": Uuid::new_v4().to_string(),
                    "digest": digest,
                    "allowPartial": true,
                    "source": source_obj,
                }))?,
            )?;
            let apply_resp = curl_request(
                "POST",
                &format!("{base}/api/risu-preset-imports/apply"),
                &origin,
                &cookie_jar,
                Some("application/json"),
                Some(&apply_file),
                &tmp_root,
            )?;
            let apply_json = parse_json_or_err(&apply_resp, "프리셋 반영")?;
            let target_id = apply_json
                .pointer("/preset/id")
                .or_else(|| apply_json.pointer("/receipt/id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let created = apply_json
                .pointer("/receipt/created")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            Ok(UimoriPushResult {
                artifact_kind: kind,
                title,
                target_id,
                created,
                chat_id: None,
                byte_size,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::init_workspace;
    use std::thread;

    #[test]
    fn pushes_charx_to_mock_uimori_server_with_session_cookie_and_origin() {
        let dir = std::env::temp_dir().join(format!("uifumi_push_test_{}", Uuid::new_v4()));
        init_workspace(&dir, ArtifactKind::Charx, "MockBot").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");
        let expected_origin = base_url.clone();

        let handle = thread::spawn(move || {
            for _ in 0..5 {
                let mut req = server.recv().unwrap();
                let url = req.url().to_string();
                let origin_ok = req
                    .headers()
                    .iter()
                    .any(|h| h.field.equiv("Origin") && h.value.as_str() == expected_origin);
                assert!(origin_ok, "Origin header missing on {url}");

                let mut body_bytes = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body_bytes);

                let resp = match url.as_str() {
                    "/api/session" if req.method().as_str() == "GET" => {
                        tiny_http::Response::from_string(
                            r#"{"required":true,"authenticated":false}"#,
                        )
                    }
                    "/api/session" if req.method().as_str() == "POST" => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["token"], "secret-test-token");
                        tiny_http::Response::from_string(
                            r#"{"required":true,"authenticated":true}"#,
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Set-Cookie"[..],
                                &b"uimori_session=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef; Path=/; HttpOnly"[..],
                            )
                            .unwrap(),
                        )
                    }
                    "/api/uploads" => {
                        let has_cookie = req
                            .headers()
                            .iter()
                            .any(|h| h.field.equiv("Cookie") && h.value.as_str().contains("uimori_session="));
                        assert!(has_cookie, "Session cookie missing on upload");
                        assert!(!body_bytes.is_empty());
                        tiny_http::Response::from_string(
                            r#"{"uploadId":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":100,"sha256":"abc"}"#,
                        )
                    }
                    "/api/risu-imports/prepare" => tiny_http::Response::from_string(
                        r#"{"preparedId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","digest":"deadbeef","title":"MockBot"}"#,
                    ),
                    "/api/risu-imports/apply" => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["digest"], "deadbeef");
                        assert_eq!(parsed["preparedId"], "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
                        assert_eq!(parsed["kind"], "bot");
                        tiny_http::Response::from_string(
                            r#"{"receipt":{"id":"bot_123","created":true},"chat":{"id":"chat_456"}}"#,
                        )
                    }
                    other => panic!("Unexpected request: {other}"),
                };
                let _ = req.respond(resp);
            }
        });

        let result = push_to_uimori(
            &dir,
            &UimoriPushRequest {
                base_url,
                access_token: Some("secret-test-token".into()),
                create_chat: true,
            },
        )
        .unwrap();

        handle.join().unwrap();
        assert_eq!(result.title, "MockBot");
        assert_eq!(result.target_id, "bot_123");
        assert_eq!(result.chat_id.as_deref(), Some("chat_456"));
        assert!(result.created);
        assert!(result.byte_size > 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
