use serde_json::{json, Value};
use std::{fs, path::Path};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use uifumi_core::session::StudioSession;

fn is_allowed_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    for prefix in ["http://127.0.0.1", "http://localhost"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with(':') || rest.starts_with('/') {
                return true;
            }
        }
    }
    false
}

fn request_header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

fn validate_origin(req: &Request) -> Result<Option<String>, ()> {
    match request_header(req, "Origin") {
        None => Ok(None),
        Some(origin) if is_allowed_loopback_origin(origin) => Ok(Some(origin.trim().to_string())),
        Some(_) => Err(()),
    }
}

fn attach_cors<R: std::io::Read>(
    mut resp: Response<R>,
    origin: Option<&str>,
) -> Response<R> {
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
    let resp = Response::from_data(body)
        .with_status_code(StatusCode(status))
        .with_header(Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap());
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

fn build_cli_app_info() -> Value {
    let cli_path = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "uifumi.exe".to_string());
    let home_dir = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cli_path": cli_path,
        "home_dir": home_dir
    })
}

pub fn run_http_bridge(port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let addr = format!("127.0.0.1:{port}");
    let server = Server::http(&addr).map_err(|e| e.to_string())?;
    let session = StudioSession::new();
    eprintln!("Uifumi 로컬 브리지 서버가 http://{addr} 에서 실행 중입니다.");

    for mut req in server.incoming_requests() {
        let origin = match validate_origin(&req) {
            Ok(o) => o,
            Err(()) => {
                let _ = req.respond(json_response(
                    403,
                    json!({ "error": "허용되지 않은 Origin입니다." }),
                    None,
                ));
                continue;
            }
        };
        let origin_ref = origin.as_deref();
        let url = req.url().to_string();

        if req.method() == &Method::Options {
            let resp = Response::empty(204)
                .with_header(
                    Header::from_bytes("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
                        .unwrap(),
                )
                .with_header(
                    Header::from_bytes(
                        "Access-Control-Allow-Headers",
                        "Content-Type, X-Uifumi-Client",
                    )
                    .unwrap(),
                );
            let _ = req.respond(attach_cors(resp, origin_ref));
            continue;
        }

        if url.starts_with("/api/health") {
            let _ = req.respond(json_response(200, json!({ "status": "ok" }), origin_ref));
            continue;
        }

        if url.starts_with("/api/asset") {
            let ws = parse_query_param(&url, "workspace").unwrap_or_default();
            let rel = parse_query_param(&url, "path").unwrap_or_default();
            if rel.contains("..") || ws.is_empty() {
                let _ = req.respond(Response::empty(400));
                continue;
            }
            let ws_path = Path::new(&ws);
            let full = ws_path.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if !session.is_path_within_opened_root(ws_path, &full) {
                let _ = req.respond(json_response(
                    403,
                    json!({ "error": "열려 있는 작업 폴더 밖의 에셋에는 접근할 수 없습니다." }),
                    origin_ref,
                ));
                continue;
            }
            match fs::read(&full) {
                Ok(bytes) => {
                    let resp = Response::from_data(bytes).with_header(
                        Header::from_bytes("Content-Type", content_type_for_ext(&rel)).unwrap(),
                    );
                    let _ = req.respond(attach_cors(resp, origin_ref));
                }
                Err(_) => {
                    let _ = req.respond(Response::empty(404));
                }
            }
            continue;
        }

        if let Some(cmd) = url.strip_prefix("/api/invoke/") {
            let client_hdr = request_header(&req, "X-Uifumi-Client");
            if client_hdr != Some("studio") {
                let _ = req.respond(json_response(
                    403,
                    json!({ "error": "X-Uifumi-Client 헤더가 필요합니다." }),
                    origin_ref,
                ));
                continue;
            }
            let cmd_name = cmd.split('?').next().unwrap_or("");
            let mut buf = String::new();
            let _ = req.as_reader().read_to_string(&mut buf);
            let payload: Value = if buf.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&buf).unwrap_or_else(|_| json!({}))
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
            continue;
        }

        let _ = req.respond(Response::empty(404));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_allowed_loopback_origin;

    #[test]
    fn loopback_origin_check_rejects_spoofed_subdomains() {
        assert!(is_allowed_loopback_origin("http://127.0.0.1:5175"));
        assert!(is_allowed_loopback_origin("http://localhost:5175"));
        assert!(is_allowed_loopback_origin("http://localhost"));
        assert!(!is_allowed_loopback_origin("http://localhost.evil.com"));
        assert!(!is_allowed_loopback_origin("https://example.com"));
        assert!(!is_allowed_loopback_origin("null"));
    }
}
