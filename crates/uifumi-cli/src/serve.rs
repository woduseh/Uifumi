use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    process::Command,
    sync::{Mutex, OnceLock},
};
use tiny_http::{Header, Method, Response, Server, StatusCode};
use uifumi_core::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset, import_asset_bytes,
        import_asset_files, list_workspace_assets, optimize_assets_webp, rename_workspace_asset,
        UploadedAssetBytes,
    },
    codec_charx::parse_png_card,
    danbooru::{search_tags, validate_tags},
    diagnose::diagnose_workspace,
    diff::diff_targets,
    simulate::{simulate_workspace, SimulateRequest},
    uimori::{push_to_uimori, UimoriPushRequest},
    workspace::{
        init_workspace, load_workspace, materialize_workspace_files, pack_from_dir,
        save_workspace_incremental, unpack_to_dir, ArtifactKind, WorkspaceDocument,
    },
};

fn bridge_snapshots() -> &'static Mutex<HashMap<String, BTreeMap<String, Vec<u8>>>> {
    static MAP: OnceLock<Mutex<HashMap<String, BTreeMap<String, Vec<u8>>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_snapshot(dir: &str, doc: &WorkspaceDocument) {
    if let Ok(snap) = materialize_workspace_files(doc) {
        if let Ok(mut guard) = bridge_snapshots().lock() {
            guard.insert(dir.to_string(), snap);
        }
    }
}

fn json_response(status: u16, value: Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(&value).unwrap_or_default();
    Response::from_data(body)
        .with_status_code(StatusCode(status))
        .with_header(Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap())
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

fn dispatch_command(cmd: &str, body: Value) -> Result<Value, String> {
    let get_str = |k: &str| -> Result<String, String> {
        body.get(k)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| format!("필수 파라미터 누락: {k}"))
    };

    match cmd {
        "open_archive_unpack" => {
            let src = get_str("sourcePath")?;
            let dst = get_str("targetDir")?;
            let summary =
                unpack_to_dir(Path::new(&src), Path::new(&dst)).map_err(|e| e.to_string())?;
            if let Ok(doc) = load_workspace(Path::new(&dst)) {
                store_snapshot(&dst, &doc);
            }
            serde_json::to_value(summary).map_err(|e| e.to_string())
        }
        "init_new_workspace" => {
            let dir = get_str("workspaceDir")?;
            let kind_str = get_str("kind")?;
            let name = get_str("name")?;
            let kind = match kind_str.as_str() {
                "risum" => ArtifactKind::Risum,
                "risup" => ArtifactKind::Risup,
                _ => ArtifactKind::Charx,
            };
            let doc = init_workspace(Path::new(&dir), kind, &name).map_err(|e| e.to_string())?;
            store_snapshot(&dir, &doc);
            serde_json::to_value(doc).map_err(|e| e.to_string())
        }
        "load_workspace" => {
            let dir = get_str("workspaceDir")?;
            let doc = load_workspace(Path::new(&dir)).map_err(|e| e.to_string())?;
            store_snapshot(&dir, &doc);
            serde_json::to_value(doc).map_err(|e| e.to_string())
        }
        "save_workspace" => {
            let dir = get_str("workspaceDir")?;
            let doc_val = body
                .get("document")
                .cloned()
                .ok_or_else(|| "document 파라미터가 필요합니다.".to_string())?;
            let doc: WorkspaceDocument =
                serde_json::from_value(doc_val).map_err(|e| e.to_string())?;
            let baseline = bridge_snapshots()
                .lock()
                .ok()
                .and_then(|g| g.get(&dir).cloned());
            let report = save_workspace_incremental(Path::new(&dir), baseline.as_ref(), &doc)
                .map_err(|e| e.to_string())?;
            if let Ok(mut guard) = bridge_snapshots().lock() {
                guard.insert(dir, report.snapshot);
            }
            Ok(json!({
                "ok": true,
                "written": report.written,
                "deleted": report.deleted
            }))
        }
        "pack_workspace" => {
            let dir = get_str("workspaceDir")?;
            let out = get_str("outputPath")?;
            let report =
                pack_from_dir(Path::new(&dir), Path::new(&out)).map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "push_to_uimori" => {
            let dir = get_str("workspaceDir")?;
            let req_val = body.get("request").cloned().unwrap_or_else(|| json!({}));
            let req: UimoriPushRequest =
                serde_json::from_value(req_val).map_err(|e| e.to_string())?;
            let result = push_to_uimori(Path::new(&dir), &req).map_err(|e| e.to_string())?;
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
        "diff_targets" => {
            let left = get_str("leftPath")?;
            let right = get_str("rightPath")?;
            let report = diff_targets(Path::new(&left), Path::new(&right))
                .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "diagnose_workspace" => {
            let dir = get_str("workspaceDir")?;
            let report = diagnose_workspace(Path::new(&dir)).map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "simulate_workspace" => {
            let dir = get_str("workspaceDir")?;
            let req_val = body.get("request").cloned().unwrap_or_else(|| json!({}));
            let req: SimulateRequest =
                serde_json::from_value(req_val).map_err(|e| e.to_string())?;
            let out = simulate_workspace(Path::new(&dir), &req).map_err(|e| e.to_string())?;
            serde_json::to_value(out).map_err(|e| e.to_string())
        }
        "manage_assets" => {
            let dir = get_str("workspaceDir")?;
            let action = get_str("action")?;
            let ws = Path::new(&dir);
            match action.as_str() {
                "list" => serde_json::to_value(
                    list_workspace_assets(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "optimize_webp" => serde_json::to_value(
                    optimize_assets_webp(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "analyze_wizard" => serde_json::to_value(
                    analyze_asset_wizard(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "apply_wizard" => {
                    let target = body
                        .get("target")
                        .and_then(|v| v.as_str())
                        .unwrap_or("global_note");
                    let custom = body.get("customBlock").and_then(|v| v.as_str());
                    let block =
                        apply_asset_wizard(ws, target, custom).map_err(|e| e.to_string())?;
                    Ok(json!({ "block": block }))
                }
                "import_files" => {
                    let paths: Vec<String> = body
                        .get("sourcePaths")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let convert_webp = body
                        .get("convertWebp")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let subdir = body
                        .get("subdir")
                        .and_then(|v| v.as_str())
                        .unwrap_or("other");
                    serde_json::to_value(
                        import_asset_files(ws, &paths, subdir, convert_webp)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())
                }
                "import_bytes" => {
                    let items: Vec<UploadedAssetBytes> = serde_json::from_value(
                        body.get("items").cloned().unwrap_or_else(|| json!([])),
                    )
                    .map_err(|e| e.to_string())?;
                    let convert_webp = body
                        .get("convertWebp")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let subdir = body
                        .get("subdir")
                        .and_then(|v| v.as_str())
                        .unwrap_or("other");
                    serde_json::to_value(
                        import_asset_bytes(ws, &items, subdir, convert_webp)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())
                }
                "rename" => {
                    let rel = get_str("relPath")?;
                    let new_name = get_str("newName")?;
                    let next_path =
                        rename_workspace_asset(ws, &rel, &new_name).map_err(|e| e.to_string())?;
                    Ok(json!({ "path": next_path }))
                }
                "delete" => {
                    let rel = get_str("relPath")?;
                    delete_workspace_asset(ws, &rel).map_err(|e| e.to_string())?;
                    Ok(json!({ "ok": true }))
                }
                other => Err(format!("지원하지 않는 에셋 작업: {other}")),
            }
        }
        "search_danbooru" => {
            let query = body.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let category = body.get("category").and_then(|v| v.as_str());
            let limit = body.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize;
            if let Some(tags_arr) = body.get("validateTags").and_then(|v| v.as_array()) {
                let tags: Vec<String> = tags_arr
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                serde_json::to_value(validate_tags(&tags)).map_err(|e| e.to_string())
            } else {
                serde_json::to_value(search_tags(query, category, limit))
                    .map_err(|e| e.to_string())
            }
        }
        "get_app_info" => {
            let cli_path = std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| "uifumi.exe".to_string());
            let home_dir = std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .unwrap_or_default();
            Ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "cli_path": cli_path,
                "home_dir": home_dir
            }))
        }
        "inspect_dropped_path" => {
            let raw = get_str("path")?;
            let p = Path::new(&raw);
            if p.is_dir() && p.join("uifumi.yaml").exists() {
                return Ok(json!({ "kind": "workspace", "path": raw }));
            }
            if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "charx" | "risum" | "risup" | "json") {
                    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("workspace");
                    let parent = p.parent().unwrap_or_else(|| Path::new("."));
                    return Ok(json!({
                        "kind": "archive",
                        "path": raw,
                        "suggested_target_dir": parent.join(format!("{stem}-workspace")).to_string_lossy().to_string()
                    }));
                }
                if ext == "png" {
                    if let Ok(bytes) = fs::read(p) {
                        if parse_png_card(&bytes).is_ok() {
                            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("workspace");
                            let parent = p.parent().unwrap_or_else(|| Path::new("."));
                            return Ok(json!({
                                "kind": "archive",
                                "also_image": true,
                                "path": raw,
                                "suggested_target_dir": parent.join(format!("{stem}-workspace")).to_string_lossy().to_string()
                            }));
                        }
                    }
                    return Ok(json!({ "kind": "image", "path": raw }));
                }
                if matches!(
                    ext.as_str(),
                    "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" | "mp3" | "ogg" | "mp4"
                ) {
                    return Ok(json!({ "kind": "image", "path": raw }));
                }
            }
            Ok(json!({ "kind": "unknown", "path": raw }))
        }
        "open_in_os" => {
            let dir = get_str("workspaceDir")?;
            let target = get_str("target")?;
            match target.as_str() {
                "explorer" => {
                    let _ = Command::new("explorer.exe").arg(&dir).spawn();
                }
                "terminal" => {
                    let _ = Command::new("wt.exe")
                        .args(["-d", &dir])
                        .spawn()
                        .or_else(|_| {
                            Command::new("powershell.exe")
                                .args(["-NoExit", "-Command", &format!("Set-Location '{dir}'")])
                                .spawn()
                        });
                }
                "antigravity" => {
                    let _ = Command::new("agy").arg(&dir).spawn();
                }
                _ => {}
            }
            Ok(json!({ "ok": true }))
        }
        _ => Err(format!("알 수 없는 커맨드입니다: {cmd}")),
    }
}

pub fn run_http_bridge(port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let addr = format!("127.0.0.1:{port}");
    let server = Server::http(&addr).map_err(|e| e.to_string())?;
    eprintln!("Uifumi 로컬 브리지 서버가 http://{addr} 에서 실행 중입니다.");

    for mut req in server.incoming_requests() {
        let url = req.url().to_string();
        if req.method() == &Method::Options {
            let resp = Response::empty(204)
                .with_header(Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap())
                .with_header(
                    Header::from_bytes("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
                        .unwrap(),
                )
                .with_header(
                    Header::from_bytes("Access-Control-Allow-Headers", "Content-Type").unwrap(),
                );
            let _ = req.respond(resp);
            continue;
        }

        if url.starts_with("/api/health") {
            let _ = req.respond(json_response(200, json!({ "status": "ok" })));
            continue;
        }

        if url.starts_with("/api/asset") {
            let ws = parse_query_param(&url, "workspace").unwrap_or_default();
            let rel = parse_query_param(&url, "path").unwrap_or_default();
            if rel.contains("..") || ws.is_empty() {
                let _ = req.respond(Response::empty(400));
                continue;
            }
            let full = Path::new(&ws).join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            match fs::read(&full) {
                Ok(bytes) => {
                    let resp = Response::from_data(bytes)
                        .with_header(
                            Header::from_bytes("Content-Type", content_type_for_ext(&rel)).unwrap(),
                        )
                        .with_header(
                            Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap(),
                        );
                    let _ = req.respond(resp);
                }
                Err(_) => {
                    let _ = req.respond(Response::empty(404));
                }
            }
            continue;
        }

        if let Some(cmd) = url.strip_prefix("/api/invoke/") {
            let cmd_name = cmd.split('?').next().unwrap_or("");
            let mut buf = String::new();
            let _ = req.as_reader().read_to_string(&mut buf);
            let payload: Value = if buf.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(&buf).unwrap_or_else(|_| json!({}))
            };
            match dispatch_command(cmd_name, payload) {
                Ok(val) => {
                    let _ = req.respond(json_response(200, val));
                }
                Err(err) => {
                    let _ = req.respond(json_response(400, json!({ "error": err })));
                }
            }
            continue;
        }

        let _ = req.respond(Response::empty(404));
    }
    Ok(())
}
