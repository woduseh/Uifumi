use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Component, Path},
    sync::{Arc, Condvar, Mutex},
    thread,
};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use uifumi_core::{assets::get_or_create_thumbnail, session::StudioSession};

const MAX_CONCURRENT_REQUESTS: usize = 16;
const DEFAULT_MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
const ASSET_UPLOAD_MAX_BODY_BYTES: usize = 128 * 1024 * 1024;

struct ConcurrencyLimiter {
    active: Mutex<usize>,
    ready: Condvar,
    limit: usize,
}

impl ConcurrencyLimiter {
    fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(0),
            ready: Condvar::new(),
            limit,
        }
    }

    fn acquire(self: &Arc<Self>) -> ConcurrencyPermit {
        let mut count = self.active.lock().unwrap_or_else(|e| e.into_inner());
        while *count >= self.limit {
            count = self.ready.wait(count).unwrap_or_else(|e| e.into_inner());
        }
        *count += 1;
        ConcurrencyPermit {
            limiter: Arc::clone(self),
        }
    }
}

struct ConcurrencyPermit {
    limiter: Arc<ConcurrencyLimiter>,
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        let mut count = self
            .limiter
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *count = count.saturating_sub(1);
        self.limiter.ready.notify_one();
    }
}

fn is_valid_port(raw: &str) -> bool {
    !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) && raw.parse::<u16>().is_ok()
}

fn is_allowed_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Some(rest) = trimmed.strip_prefix("http://") else {
        return false;
    };
    if rest.is_empty()
        || rest.contains('/')
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
        || rest.bytes().any(|b| b.is_ascii_whitespace())
    {
        return false;
    }

    if let Some(after_v6) = rest.strip_prefix("[::1]") {
        return after_v6.is_empty() || after_v6.strip_prefix(':').is_some_and(is_valid_port);
    }

    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if !matches!(host, "localhost" | "127.0.0.1") {
        return false;
    }
    match port {
        None => true,
        Some(p) => is_valid_port(p),
    }
}

fn request_header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

fn is_allowed_loopback_host(host_hdr: &str) -> bool {
    let trimmed = host_hdr.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('@')
        || trimmed.bytes().any(|b| b.is_ascii_whitespace())
    {
        return false;
    }
    if let Some(after_v6) = trimmed.strip_prefix("[::1]") {
        return after_v6.is_empty() || after_v6.strip_prefix(':').is_some_and(is_valid_port);
    }
    let (host, port) = match trimmed.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    if !matches!(host, "localhost" | "127.0.0.1") {
        return false;
    }
    match port {
        None => true,
        Some(p) => is_valid_port(p),
    }
}

fn validate_host(req: &Request) -> bool {
    match request_header(req, "Host") {
        None => true,
        Some(host) => is_allowed_loopback_host(host),
    }
}

fn validate_origin(req: &Request) -> Result<Option<String>, ()> {
    match request_header(req, "Origin") {
        None => Ok(None),
        Some(origin) if is_allowed_loopback_origin(origin) => Ok(Some(origin.trim().to_string())),
        Some(_) => Err(()),
    }
}

fn attach_cors<R: std::io::Read>(mut resp: Response<R>, origin: Option<&str>) -> Response<R> {
    if let Some(orig) = origin {
        if let Ok(h) = Header::from_bytes("Access-Control-Allow-Origin", orig) {
            resp = resp.with_header(h);
        }
        if let Ok(h) = Header::from_bytes("Vary", "Origin") {
            resp = resp.with_header(h);
        }
    }
    resp
}

fn json_response(
    status: u16,
    value: Value,
    origin: Option<&str>,
) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(&value).unwrap_or_default();
    let mut resp = Response::from_data(body).with_status_code(StatusCode(status));
    if let Ok(h) = Header::from_bytes("Content-Type", "application/json; charset=utf-8") {
        resp = resp.with_header(h);
    }
    attach_cors(resp, origin)
}

fn content_type_for_ext(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".avif") {
        "image/avif"
    } else if lower.ends_with(".bmp") {
        "image/bmp"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".ogg") {
        "audio/ogg"
    } else if lower.ends_with(".mp4") {
        "video/mp4"
    } else {
        "application/octet-stream"
    }
}

fn parse_query_param(url: &str, key: &str) -> Option<String> {
    let (_, q) = url.split_once('?')?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(s) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(s, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn is_safe_rel_asset_path(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') {
        return false;
    }
    let normalized = rel.replace('\\', "/");
    let mut normals = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(seg) => normals.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    normals.len() >= 2 && normals[0] == "assets"
}

fn read_limited_body<R: Read>(reader: R, max_bytes: usize) -> Result<Vec<u8>, u16> {
    let mut buf = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut buf)
        .map_err(|_| 400u16)?;
    if buf.len() > max_bytes {
        return Err(413u16);
    }
    Ok(buf)
}

fn build_cli_app_info() -> Value {
    let cli_path = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "uifumi.exe".to_string());
    let home_dir = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    let default_uimori_url = uifumi_core::uimori::resolve_uimori_url(None);
    let has_env_uimori_token = uifumi_core::uimori::resolve_uimori_token(None, None).is_some();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cli_path": cli_path,
        "home_dir": home_dir,
        "default_uimori_url": default_uimori_url,
        "has_env_uimori_token": has_env_uimori_token
    })
}

fn attach_sandbox_asset_headers<R: std::io::Read>(mut resp: Response<R>) -> Response<R> {
    if let Ok(h) = Header::from_bytes("X-Content-Type-Options", "nosniff") {
        resp = resp.with_header(h);
    }
    if let Ok(h) = Header::from_bytes("Content-Security-Policy", "default-src 'none'; sandbox") {
        resp = resp.with_header(h);
    }
    resp
}

fn handle_request(mut req: Request, session: &StudioSession) {
    if !validate_host(&req) {
        let _ = req.respond(json_response(
            403,
            json!({ "error": "허용되지 않은 Host 헤더입니다." }),
            None,
        ));
        return;
    }
    let origin = match validate_origin(&req) {
        Ok(o) => o,
        Err(()) => {
            let _ = req.respond(json_response(
                403,
                json!({ "error": "허용되지 않은 Origin입니다." }),
                None,
            ));
            return;
        }
    };
    let origin_ref = origin.as_deref();
    let url = req.url().to_string();
    let path_only = url.split('?').next().unwrap_or("");

    if req.method() == &Method::Options {
        let mut resp = Response::empty(204);
        if let Ok(h) = Header::from_bytes("Access-Control-Allow-Methods", "GET, POST, OPTIONS") {
            resp = resp.with_header(h);
        }
        if let Ok(h) = Header::from_bytes(
            "Access-Control-Allow-Headers",
            "Content-Type, X-Uifumi-Client",
        ) {
            resp = resp.with_header(h);
        }
        let _ = req.respond(attach_cors(resp, origin_ref));
        return;
    }

    if path_only == "/api/health" {
        if req.method() != &Method::Get {
            let _ = req.respond(json_response(
                405,
                json!({ "error": "GET 메서드만 허용됩니다." }),
                origin_ref,
            ));
            return;
        }
        let _ = req.respond(json_response(200, json!({ "status": "ok" }), origin_ref));
        return;
    }

    if path_only == "/api/asset" {
        if req.method() != &Method::Get {
            let _ = req.respond(json_response(
                405,
                json!({ "error": "GET 메서드만 허용됩니다." }),
                origin_ref,
            ));
            return;
        }
        let ws = parse_query_param(&url, "workspace").unwrap_or_default();
        let rel = parse_query_param(&url, "path").unwrap_or_default();
        let norm_rel = rel.replace('\\', "/");
        if ws.is_empty() || !is_safe_rel_asset_path(&norm_rel) || !norm_rel.starts_with("assets/") {
            let _ = req.respond(attach_cors(Response::empty(400), origin_ref));
            return;
        }
        let ws_path = Path::new(&ws);
        let full = ws_path.join(norm_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !session.is_path_within_opened_root(ws_path, &full) {
            let _ = req.respond(json_response(
                403,
                json!({ "error": "열려 있는 작업 폴더 밖의 에셋에는 접근할 수 없습니다." }),
                origin_ref,
            ));
            return;
        }
        match fs::File::open(&full) {
            Ok(file) => {
                let mut resp = Response::from_file(file);
                if let Ok(h) = Header::from_bytes("Content-Type", content_type_for_ext(&norm_rel)) {
                    resp = resp.with_header(h);
                }
                let _ = req.respond(attach_cors(attach_sandbox_asset_headers(resp), origin_ref));
            }
            Err(_) => {
                let _ = req.respond(attach_cors(Response::empty(404), origin_ref));
            }
        }
        return;
    }

    if path_only == "/api/thumb" {
        if req.method() != &Method::Get {
            let _ = req.respond(json_response(
                405,
                json!({ "error": "GET 메서드만 허용됩니다." }),
                origin_ref,
            ));
            return;
        }
        let ws = parse_query_param(&url, "workspace").unwrap_or_default();
        let rel = parse_query_param(&url, "path").unwrap_or_default();
        if ws.is_empty() || !is_safe_rel_asset_path(&rel) {
            let _ = req.respond(attach_cors(Response::empty(400), origin_ref));
            return;
        }
        let ws_path = Path::new(&ws);
        let full = ws_path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !session.is_path_within_opened_root(ws_path, &full) {
            let _ = req.respond(json_response(
                403,
                json!({ "error": "열려 있는 작업 폴더 밖의 에셋에는 접근할 수 없습니다." }),
                origin_ref,
            ));
            return;
        }
        match get_or_create_thumbnail(ws_path, &rel) {
            Ok((bytes, mime)) => {
                let mut resp = Response::from_data(bytes);
                if let Ok(h) = Header::from_bytes("Content-Type", mime) {
                    resp = resp.with_header(h);
                }
                if let Ok(h) = Header::from_bytes("Cache-Control", "public, max-age=3600") {
                    resp = resp.with_header(h);
                }
                let _ = req.respond(attach_cors(attach_sandbox_asset_headers(resp), origin_ref));
            }
            Err(_) => {
                let _ = req.respond(attach_cors(Response::empty(404), origin_ref));
            }
        }
        return;
    }

    if let Some(cmd_name) = path_only.strip_prefix("/api/invoke/") {
        if req.method() != &Method::Post {
            let _ = req.respond(json_response(
                405,
                json!({ "error": "POST 메서드만 허용됩니다." }),
                origin_ref,
            ));
            return;
        }
        let client_hdr = request_header(&req, "X-Uifumi-Client");
        if client_hdr != Some("studio") {
            let _ = req.respond(json_response(
                403,
                json!({ "error": "X-Uifumi-Client 헤더가 필요합니다." }),
                origin_ref,
            ));
            return;
        }

        let max_bytes = if cmd_name == "manage_assets" {
            ASSET_UPLOAD_MAX_BODY_BYTES
        } else {
            DEFAULT_MAX_BODY_BYTES
        };
        let raw_body = match read_limited_body(req.as_reader(), max_bytes) {
            Ok(bytes) => bytes,
            Err(413) => {
                let _ = req.respond(json_response(
                    413,
                    json!({ "error": "요청 본문이 허용 크기를 초과했습니다." }),
                    origin_ref,
                ));
                return;
            }
            Err(_) => {
                let _ = req.respond(json_response(
                    400,
                    json!({ "error": "요청 본문을 읽을 수 없습니다." }),
                    origin_ref,
                ));
                return;
            }
        };

        let payload: Value = if raw_body.iter().all(|b| b.is_ascii_whitespace()) {
            json!({})
        } else {
            match serde_json::from_slice(&raw_body) {
                Ok(val) => val,
                Err(err) => {
                    let _ = req.respond(json_response(
                        400,
                        json!({ "error": format!("잘못된 JSON 요청입니다: {err}") }),
                        origin_ref,
                    ));
                    return;
                }
            }
        };

        let result = if cmd_name == "get_app_info" {
            Ok(build_cli_app_info())
        } else {
            session
                .dispatch_with_meta(cmd_name, payload)
                .map(|outcome| outcome.value)
        };
        match result {
            Ok(val) => {
                let _ = req.respond(json_response(200, val, origin_ref));
            }
            Err(err) => {
                let _ = req.respond(json_response(400, json!({ "error": err }), origin_ref));
            }
        }
        return;
    }

    let _ = req.respond(attach_cors(Response::empty(404), origin_ref));
}

pub fn run_http_bridge(port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let addr = format!("127.0.0.1:{port}");
    let server = Server::http(&addr).map_err(|e| e.to_string())?;
    let session = Arc::new(StudioSession::new());
    let limiter = Arc::new(ConcurrencyLimiter::new(MAX_CONCURRENT_REQUESTS));
    eprintln!("Uifumi 로컬 브리지 서버가 http://{addr} 에서 실행 중입니다.");

    for req in server.incoming_requests() {
        let permit = limiter.acquire();
        let session = Arc::clone(&session);
        thread::spawn(move || {
            let _permit = permit;
            handle_request(req, &session);
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        content_type_for_ext, is_allowed_loopback_host, is_allowed_loopback_origin,
        is_safe_rel_asset_path, read_limited_body,
    };

    #[test]
    fn loopback_origin_check_strictly_validates_host_and_port() {
        assert!(is_allowed_loopback_origin("http://127.0.0.1:5175"));
        assert!(is_allowed_loopback_origin("http://127.0.0.1"));
        assert!(is_allowed_loopback_origin("http://localhost:5175"));
        assert!(is_allowed_loopback_origin("http://localhost"));
        assert!(is_allowed_loopback_origin("http://[::1]"));
        assert!(is_allowed_loopback_origin("http://[::1]:5175"));

        assert!(!is_allowed_loopback_origin("http://localhost.evil.com"));
        assert!(!is_allowed_loopback_origin("http://127.0.0.1.evil.com"));
        assert!(!is_allowed_loopback_origin("http://localhost:80@evil.com"));
        assert!(!is_allowed_loopback_origin("http://localhost/foo"));
        assert!(!is_allowed_loopback_origin("http://localhost:"));
        assert!(!is_allowed_loopback_origin("http://localhost:99999"));
        assert!(!is_allowed_loopback_origin("https://localhost:5175"));
        assert!(!is_allowed_loopback_origin("https://example.com"));
        assert!(!is_allowed_loopback_origin("null"));
    }

    #[test]
    fn loopback_host_check_blocks_dns_rebinding_hosts() {
        assert!(is_allowed_loopback_host("127.0.0.1:17420"));
        assert!(is_allowed_loopback_host("localhost:17420"));
        assert!(is_allowed_loopback_host("[::1]:17420"));
        assert!(is_allowed_loopback_host("127.0.0.1"));
        assert!(!is_allowed_loopback_host("evil.com:17420"));
        assert!(!is_allowed_loopback_host("127.0.0.1.evil.com:17420"));
        assert!(!is_allowed_loopback_host("localhost@evil.com"));
        assert!(!is_allowed_loopback_host(""));
    }

    #[test]
    fn safe_rel_asset_path_allows_double_dot_filenames_but_blocks_traversal() {
        assert!(is_safe_rel_asset_path("assets/other/foo..bar.png"));
        assert!(is_safe_rel_asset_path("assets/icon/avatar.webp"));
        assert!(!is_safe_rel_asset_path(""));
        assert!(!is_safe_rel_asset_path("assets"));
        assert!(!is_safe_rel_asset_path("uifumi.yaml"));
        assert!(!is_safe_rel_asset_path("description.md"));
        assert!(!is_safe_rel_asset_path("../secret.txt"));
        assert!(!is_safe_rel_asset_path("assets/../../secret.txt"));
        assert!(!is_safe_rel_asset_path("/etc/passwd"));
        assert!(!is_safe_rel_asset_path(r"C:\Windows\win.ini"));
    }

    #[test]
    fn content_type_covers_all_supported_media_formats() {
        assert_eq!(content_type_for_ext("a.avif"), "image/avif");
        assert_eq!(content_type_for_ext("a.bmp"), "image/bmp");
        assert_eq!(content_type_for_ext("a.mp3"), "audio/mpeg");
        assert_eq!(content_type_for_ext("a.ogg"), "audio/ogg");
        assert_eq!(content_type_for_ext("a.mp4"), "video/mp4");
    }

    #[test]
    fn read_limited_body_enforces_cap() {
        let ok = read_limited_body(&b"hello"[..], 5).unwrap();
        assert_eq!(ok, b"hello");
        assert_eq!(read_limited_body(&b"hello!"[..], 5), Err(413));
    }
}
