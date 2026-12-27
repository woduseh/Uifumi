use crate::{Result, UifumiError};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};
use ureq::{
    tls::{RootCerts, TlsConfig, TlsProvider},
    Agent,
};

pub(super) fn extract_origin(base_url: &str) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(UifumiError::Format(format!(
            "유효한 Uimori URL 형식이 아닙니다: {base_url}"
        )));
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty()
        || (scheme != "http" && scheme != "https")
        || host.contains('@')
        || host.contains('?')
        || host.contains('#')
        || host.bytes().any(|b| b <= 0x20)
    {
        return Err(UifumiError::Format(format!(
            "유효한 http/https Uimori URL이 아닙니다: {base_url}"
        )));
    }
    Ok(format!("{scheme}://{host}"))
}

pub(super) fn validate_path_segment(id: &str, label: &str) -> Result<()> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed != id
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(UifumiError::Format(format!(
            "유효하지 않은 {label} 식별자입니다: {id}"
        )));
    }
    Ok(())
}


pub(super) struct HttpResponse<B> {
    pub(super) status: u16,
    pub(super) body: B,
    pub(super) headers: BTreeMap<String, String>,
}

pub(super) type HttpBytesResponse = HttpResponse<Vec<u8>>;

pub(super) struct UimoriClient {
    agent: Agent,
    pub(super) base: String,
    origin: String,
    cookies: BTreeMap<String, String>,
    owns_session: bool,
}

fn build_uimori_agent() -> Agent {
    let tls_config = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .tls_config(tls_config)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into()
}

impl UimoriClient {
    pub(super) fn new(base_url: &str) -> Result<Self> {
        let base = base_url.trim().trim_end_matches('/').to_string();
        let origin = extract_origin(&base)?;
        Ok(Self {
            agent: build_uimori_agent(),
            base,
            origin,
            cookies: BTreeMap::new(),
            owns_session: false,
        })
    }

    /// Workers share the connection pool. Only the original client owns logout.
    pub(super) fn upload_worker(&self) -> Self {
        Self {
            agent: self.agent.clone(),
            base: self.base.clone(),
            origin: self.origin.clone(),
            cookies: self.cookies.clone(),
            owns_session: false,
        }
    }

    fn capture_cookie(&mut self, resp: &ureq::http::Response<ureq::Body>) {
        for val in resp.headers().get_all("set-cookie") {
            if let Ok(s) = val.to_str() {
                if let Some(pair) = s.split(';').next() {
                    if let Some((k, v)) = pair.trim().split_once('=') {
                        let key = k.trim();
                        if !key.is_empty() {
                            self.cookies.insert(key.to_string(), v.trim().to_string());
                        }
                    }
                }
            }
        }
    }

    fn cookie_header(&self) -> Option<String> {
        if self.cookies.is_empty() {
            return None;
        }
        Some(
            self.cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    fn collect_headers(resp: &ureq::http::Response<ureq::Body>) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for (name, val) in resp.headers() {
            if let Ok(s) = val.to_str() {
                map.insert(name.as_str().to_ascii_lowercase(), s.to_string());
            }
        }
        map
    }

    pub(super) fn get_bytes(&mut self, path: &str) -> Result<HttpBytesResponse> {
        self.get_into(path, Vec::new())
    }

    pub(super) fn get_into<W: std::io::Write>(
        &mut self,
        path: &str,
        mut body: W,
    ) -> Result<HttpResponse<W>> {
        let url = format!("{}{path}", self.base);
        let mut req = self.agent.get(&url).header("Origin", &self.origin);
        if let Some(cookie) = self.cookie_header() {
            req = req.header("Cookie", &cookie);
        }
        let resp = req.call().map_err(|e| {
            UifumiError::Format(format!("Uimori 서버에 연결하지 못했습니다 ({url}): {e}"))
        })?;
        self.capture_cookie(&resp);
        let status = resp.status().as_u16();
        let headers = Self::collect_headers(&resp);
        let mut response = resp.into_body();
        let mut reader = response.with_config().limit(1024 * 1024 * 1024).reader();
        std::io::copy(&mut reader, &mut body)
            .map_err(|e| UifumiError::Format(format!("Uimori 응답 읽기 실패 ({url}): {e}")))?;
        Ok(HttpResponse {
            status,
            body,
            headers,
        })
    }

    pub(super) fn post_bytes(
        &mut self,
        path: &str,
        content_type: &str,
        payload: impl ureq::AsSendBody,
    ) -> Result<HttpBytesResponse> {
        let url = format!("{}{path}", self.base);
        let mut req = self
            .agent
            .post(&url)
            .header("Origin", &self.origin)
            .header("Content-Type", content_type);
        if let Some(cookie) = self.cookie_header() {
            req = req.header("Cookie", &cookie);
        }
        let resp = req.send(payload).map_err(|e| {
            UifumiError::Format(format!("Uimori 서버에 연결하지 못했습니다 ({url}): {e}"))
        })?;
        self.capture_cookie(&resp);
        let status = resp.status().as_u16();
        let headers = Self::collect_headers(&resp);
        let body = resp
            .into_body()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| UifumiError::Format(format!("Uimori 응답 읽기 실패 ({url}): {e}")))?;
        Ok(HttpBytesResponse {
            status,
            body,
            headers,
        })
    }

    pub(super) fn post_json(&mut self, path: &str, payload: &Value) -> Result<HttpBytesResponse> {
        let bytes = serde_json::to_vec(payload)?;
        self.post_bytes(path, "application/json", &bytes)
    }

    pub(super) fn ensure_authenticated(&mut self, access_token: Option<&str>) -> Result<()> {
        let session_resp = self.get_bytes("/api/session")?;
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
            let token = access_token
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    UifumiError::Format(
                        "Uimori 접속 토큰이 필요합니다. 연결 설정에서 접속 토큰을 입력해 주세요."
                            .into(),
                    )
                })?;
            let login_resp = self.post_json("/api/session", &json!({ "token": token }))?;
            parse_json_or_err(&login_resp, "로그인")?;
            self.owns_session = true;
        }
        Ok(())
    }

    pub(super) fn logout_session(&mut self) {
        if !self.owns_session {
            return;
        }
        self.owns_session = false;
        let Some(cookie) = self.cookie_header() else {
            return;
        };
        let url = format!("{}/api/session", self.base);
        for attempt in 0..2 {
            let result = self
                .agent
                .delete(&url)
                .config()
                .timeout_global(Some(Duration::from_secs(5)))
                .build()
                .header("Origin", &self.origin)
                .header("Cookie", &cookie)
                .call();
            match result {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let _ = resp.into_body().with_config().limit(64 * 1024).read_to_vec();
                    if status < 500 {
                        self.cookies.clear();
                        return;
                    }
                    if attempt == 1 {
                        return;
                    }
                }
                Err(_) if attempt == 0 => continue,
                Err(_) => return,
            }
        }
    }
}

impl Drop for UimoriClient {
    fn drop(&mut self) {
        self.logout_session();
    }
}

pub(super) fn ensure_ok_status(resp: &HttpBytesResponse, step: &str) -> Result<()> {
    if resp.status == 401 {
        return Err(UifumiError::Format(
            "Uimori 인증이 필요합니다 (401). 연결 설정에서 접속 토큰을 확인해 주세요.".into(),
        ));
    }
    if resp.status < 200 || resp.status >= 300 {
        let body_str = String::from_utf8_lossy(&resp.body);
        let detail = serde_json::from_str::<Value>(&body_str)
            .ok()
            .and_then(|v| {
                v.get("message")
                    .or_else(|| v.get("error"))
                    .or_else(|| v.get("code"))
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| body_str.chars().take(240).collect());
        return Err(UifumiError::Format(format!(
            "Uimori {step} 실패 (HTTP {}): {detail}",
            resp.status
        )));
    }
    Ok(())
}

pub(super) fn parse_json_or_err(resp: &HttpBytesResponse, step: &str) -> Result<Value> {
    ensure_ok_status(resp, step)?;
    serde_json::from_slice::<Value>(&resp.body).map_err(Into::into)
}

