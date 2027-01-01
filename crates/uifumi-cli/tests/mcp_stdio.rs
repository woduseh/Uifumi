use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
use tempfile::tempdir;

// Standard 1x1 red PNG (IHDR + IDAT + IEND with valid CRCs).
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

struct McpProcess {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl McpProcess {
    fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_uifumi"))
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("failed to spawn uifumi mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send_raw(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn initialize(&mut self) {
        let init = self.call_raw(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }));
        assert_eq!(init["result"]["protocolVersion"], json!("2025-06-18"));
        assert!(init["result"]["instructions"]
            .as_str()
            .is_some_and(|s| s.contains("_order.yaml") && s.contains(".uifumi/raw.json")));
        self.send_raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    }

    fn call_raw(&mut self, req: &Value) -> Value {
        let line = serde_json::to_string(req).unwrap();
        self.send_raw(&line);
        let mut resp_line = String::new();
        let n = self.stdout.read_line(&mut resp_line).unwrap();
        assert!(n > 0, "unexpected EOF from uifumi mcp");
        serde_json::from_str(resp_line.trim()).expect("MCP response must be valid JSON")
    }

    fn finish(self) {
        drop(self.stdin);
        let status = self.child.wait_with_output().unwrap().status;
        assert!(status.success(), "uifumi mcp exited with {status}");
    }
}

#[test]
fn mcp_chat_export_is_rejected_on_preview_unpack_and_roundtrip() {
    let stage = tempdir().unwrap();
    let input = stage.path().join("history.json");
    let ws = stage.path().join("workspace");
    let chat = json!({"name": "test", "note": "private-note", "message": [], "localLore": []});
    let export = json!({"type":"risuChat","ver":1,"data":chat});
    fs::write(&input, export.to_string()).unwrap();
    let mut mcp = McpProcess::spawn();
    mcp.initialize();
    for (id, name, args) in [
        (
            2,
            "risu_unpack",
            json!({"source_path":input,"target_dir":ws,"dry_run":true}),
        ),
        (
            3,
            "risu_unpack",
            json!({"source_path":input,"target_dir":ws}),
        ),
        (
            4,
            "risu_diagnose",
            json!({"action":"roundtrip","archive_path":input}),
        ),
    ] {
        let response = mcp.call_raw(&json!({
            "jsonrpc":"2.0", "id":id, "method":"tools/call",
            "params":{"name":name,"arguments":args}
        }));
        let result = &response["result"];
        assert_eq!(result["isError"], true, "{response}");
        let error = result["content"][0]["text"].as_str().unwrap();
        assert!(
            error.contains("risuChat") && error.contains("RisuAI 채팅 가져오기"),
            "{error}"
        );
        assert!(!result.to_string().contains("private-note"));
        assert!(!ws.exists());
    }
    mcp.finish();
}

#[test]
fn mcp_unpack_preview_rejects_a_plain_png_just_like_unpack() {
    let stage = tempdir().unwrap();
    let png = stage.path().join("plain.png");
    let ws = stage.path().join("out");
    fs::write(&png, TINY_PNG).unwrap();
    let mut mcp = McpProcess::spawn();
    mcp.initialize();
    for (id, dry_run) in [(2, true), (3, false)] {
        let response = mcp.call_raw(&json!({
            "jsonrpc":"2.0", "id":id, "method":"tools/call",
            "params":{"name":"risu_unpack","arguments":{
                "source_path":png,"target_dir":ws,"dry_run":dry_run
            }}
        }));
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(response.to_string().contains("ccv3/chara"));
        assert!(!ws.exists());
    }
    mcp.finish();
}

#[test]
fn batch_push_reports_only_unsupported_prepare_findings_per_registration() {
    use std::{thread, time::Duration};
    use uifumi_core::workspace::{init_workspace, ArtifactKind};
    let stage = tempdir().unwrap();
    let dirs = [
        ArtifactKind::Charx,
        ArtifactKind::Risum,
        ArtifactKind::Risup,
    ]
    .map(|kind| {
        let name = format!("{kind:?}");
        let ws = stage.path().join(&name);
        init_workspace(&ws, kind, &name).unwrap();
        ws
    });
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    let handle = thread::spawn(move || {
        for (id, findings) in [
            (
                "bot",
                json!([
                    {"level":"info","code":"asset-role"},
                    {"level":"unsupported","code":"asset-unavailable"},
                    {"level":"unsupported","code":"future-code","params":{"value":7}}
                ]),
            ),
            (
                "module",
                json!([
                    {"level":"unsupported","code":"lore-decorator-placement","params":{"decorator":"depth"}}
                ]),
            ),
            (
                "prompt",
                json!([
                    {"level":"warning","code":"RISU_PRESET_HOST_MEMORY"},
                    {"level":"unsupported","code":"RISU_PRESET_UNSUPPORTED_BLOCK","params":{"position":3,"type":"other"}},
                    {"level":"unsupported","code":"RISU_PRESET_UNSUPPORTED_BLOCK","params":{"position":7,"type":"custom"}}
                ]),
            ),
        ] {
            let preset = id == "prompt";
            let route = if preset {
                "risu-preset-imports"
            } else {
                "risu-imports"
            };
            let respond = |method: &str, path: &str, body: Value| {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert_eq!((req.method().as_str(), req.url()), (method, path));
                let mut payload = Vec::new();
                req.as_reader().read_to_end(&mut payload).unwrap();
                if path.ends_with("/apply") {
                    let payload: Value = serde_json::from_slice(&payload).unwrap();
                    assert_eq!(payload["allowPartial"], true);
                    assert_eq!(payload["digest"], id);
                }
                req.respond(tiny_http::Response::from_string(body.to_string()))
                    .unwrap();
            };
            respond("GET", "/api/session", json!({}));
            if !preset {
                respond("POST", "/api/uploads", json!({"uploadId":"upload"}));
            }
            respond(
                "POST",
                &format!("/api/{route}/prepare"),
                json!({
                    "digest":id, "findings":findings, "description":"private-description"
                }),
            );
            let mut applied = json!({"receipt":{"id":"receipt","items":[{"id":id,"key":id}]}});
            if preset {
                applied["preset"] = json!({"id":id,"revision":1});
            }
            respond("POST", &format!("/api/{route}/apply"), applied);
        }
    });
    let mut mcp = McpProcess::spawn();
    mcp.initialize();
    let response = mcp.call_raw(&json!({
        "jsonrpc":"2.0", "id":2, "method":"tools/call",
        "params":{"name":"risu_pack","arguments":{
            "action":"uimori_push","workspace_dirs":dirs,"base_url":url,"access_token":"synthetic"
        }}
    }));
    mcp.finish();
    handle.join().unwrap();
    let report = &response["result"]["structuredContent"];
    assert_eq!(report["succeeded"], 3, "{response}");
    assert!(!response.to_string().contains("private-description"));
    let items = &report["items"];
    for (i, count) in [2, 1, 2].into_iter().enumerate() {
        assert_eq!(items[i]["ok"], true);
        assert!(items[i]["warnings"][0].as_str().unwrap().contains("미지원"));
        assert_eq!(
            items[i]["unsupported_findings"].as_array().unwrap().len(),
            count
        );
    }
    assert_eq!(items[0]["unsupported_findings"][1]["code"], "future-code");
    assert_eq!(items[0]["unsupported_findings"][1]["params"]["value"], 7);
    assert!(items[1]["unsupported_findings"][0]["message"]
        .as_str()
        .unwrap()
        .contains("@@depth"));
    let blocks = &items[2]["unsupported_findings"];
    assert_eq!(blocks[0]["params"]["position"], 3);
    assert!(blocks[1]["message"]
        .as_str()
        .unwrap()
        .contains("7번 블록(custom)"));
}

#[test]
fn audit_reports_disk_only_findings_and_keeps_per_stage_errors_for_unreadable_workspaces() {
    use uifumi_core::workspace::{init_workspace, ArtifactKind};
    let stage = tempdir().unwrap();
    let ws = stage.path().join("hand-written");
    init_workspace(&ws, ArtifactKind::Charx, "Handwritten").unwrap();
    let order = ws.join("lorebook/_order.yaml");
    fs::create_dir_all(order.parent().unwrap()).unwrap();
    let text = "# keep\nfolders:\n  - id: f1\n    name: One\norder:\n  - folder:missing\n";
    fs::write(&order, text).unwrap();
    let mut mcp = McpProcess::spawn();
    mcp.initialize();
    let audit = json!({
        "jsonrpc":"2.0", "id":2, "method":"tools/call", "params":{
            "name":"risu_diagnose", "arguments":{"action":"audit","workspace_dir":ws}
        }
    });
    let response = mcp.call_raw(&audit);
    let item = &response["result"]["structuredContent"]["items"][0];
    assert!(
        item["warnings"].as_array().is_some_and(|warnings| warnings
            .iter()
            .any(|f| f["code"] == "lore.folder-order-mismatch")),
        "{response}"
    );
    assert!(item.get("tests_ok").is_none());
    assert_eq!(fs::read_to_string(&order).unwrap(), text);

    fs::create_dir_all(ws.join(".uifumi/tests")).unwrap();
    fs::write(ws.join("uifumi.yaml"), "kind: [").unwrap();
    let response = mcp.call_raw(&audit);
    let item = &response["result"]["structuredContent"]["items"][0];
    for field in [
        "doctor_error",
        "diagnose_error",
        "simulate_error",
        "tests_error",
    ] {
        assert!(
            item[field]
                .as_str()
                .is_some_and(|s| s.contains("uifumi.yaml")),
            "{response}"
        );
    }
    assert_eq!(item["ok"], false);
    assert_eq!(item["tests_ok"], false);
    mcp.finish();
}

#[test]
fn mcp_stdio_e2e_protocol_six_tools_image_preview_and_safety_guards() {
    let stage = tempdir().unwrap();
    let root = stage.path();
    let ws = root.join("demo-bot");
    let sample_png = root.join("smile.png");
    fs::write(&sample_png, TINY_PNG).unwrap();

    let mut mcp = McpProcess::spawn();

    // 1. Handshake (2025-06-18) + notification (must produce no output)
    mcp.initialize();

    // 2. tools/list: 6 tools with MCP annotations
    let list_resp = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list"
    }));
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 6);
    let find_tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap();
    assert_eq!(find_tool("risu_diagnose")["annotations"]["readOnlyHint"], json!(true));
    assert_eq!(find_tool("risu_simulate")["annotations"]["readOnlyHint"], json!(true));
    assert_eq!(find_tool("risu_refactor")["annotations"]["readOnlyHint"], json!(false));

    // 3. Init workspace + overwrite protection
    let init_ws = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "risu_unpack",
            "arguments": {
                "action": "init",
                "target_dir": ws.to_string_lossy(),
                "kind": "charx",
                "name": "StdioBot"
            }
        }
    }));
    assert!(init_ws["result"]["structuredContent"].is_object());
    assert_eq!(init_ws["result"]["structuredContent"]["name"], json!("StdioBot"));

    let overwrite_blocked = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "risu_unpack",
            "arguments": {
                "action": "init",
                "target_dir": ws.to_string_lossy(),
                "kind": "charx",
                "name": "StdioBot"
            }
        }
    }));
    assert_eq!(overwrite_blocked["result"]["isError"], json!(true));

    // Add a variable, greeting, and a failing test suite to verify audit/refactor/inspect/test
    fs::write(ws.join("variables.txt"), "hp=100\n").unwrap();
    fs::write(ws.join("first-message.md"), "Hello {{getvar::hp}} {{getvar::undef_var}}").unwrap();
    let tests_dir = ws.join(".uifumi").join("tests");
    fs::create_dir_all(&tests_dir).unwrap();
    fs::write(
        tests_dir.join("smoke.yaml"),
        "scenarios:\n  - name: check_hp\n    turns:\n      - user: hi\n        expect:\n          output_contains:\n            - MISSING_MARKER\n",
    )
    .unwrap();

    // 4. Assets: missing source_paths fails, valid import succeeds, list is Object, preview returns ImageContent, missing delete fails
    let bad_import = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "import",
                "source_paths": [root.join("does-not-exist.png").to_string_lossy()]
            }
        }
    }));
    assert_eq!(bad_import["result"]["isError"], json!(true));

    let good_import = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "import",
                "source_paths": [sample_png.to_string_lossy()],
                "subdir": "other"
            }
        }
    }));
    let imported_rel = good_import["result"]["structuredContent"]["imported"][0]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(imported_rel, "assets/other/smile.png");

    let list_assets = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "list",
                "subdir": "other"
            }
        }
    }));
    assert!(list_assets["result"]["structuredContent"].is_object());
    assert_eq!(list_assets["result"]["structuredContent"]["count"], json!(1));

    let preview = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 8,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "preview",
                "rel_path": imported_rel
            }
        }
    }));
    let preview_content = preview["result"]["content"].as_array().unwrap();
    assert_eq!(preview_content.len(), 2);
    assert_eq!(preview_content[1]["type"], json!("image"));
    assert_eq!(preview_content[1]["mimeType"], json!("image/webp"));
    assert!(!preview_content[1]["data"].as_str().unwrap().is_empty());
    assert_eq!(
        preview["result"]["structuredContent"]["image_attached"],
        json!(true)
    );

    let bad_delete = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "delete",
                "rel_path": "assets/other/nope.png"
            }
        }
    }));
    assert_eq!(bad_delete["result"]["isError"], json!(true));

    // 5. Diagnose inspect + filtered diagnose + audit preserving warnings & test_failures
    let inspect = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/call",
        "params": {
            "name": "risu_diagnose",
            "arguments": {
                "action": "inspect",
                "workspace_dir": ws.to_string_lossy()
            }
        }
    }));
    assert_eq!(inspect["result"]["structuredContent"]["counts"]["assets"], json!(1));
    assert_eq!(inspect["result"]["structuredContent"]["counts"]["test_suites"], json!(1));

    let audit = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {
            "name": "risu_diagnose",
            "arguments": {
                "action": "audit",
                "workspace_dir": ws.to_string_lossy()
            }
        }
    }));
    let audit_item = &audit["result"]["structuredContent"]["items"][0];
    assert_eq!(audit_item["ok"], json!(false));
    assert!(audit_item["warnings"].as_array().is_some_and(|w| !w.is_empty()));
    assert!(audit_item["test_failures"]
        .as_array()
        .is_some_and(|f| !f.is_empty()));

    let diag_summary = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": {
            "name": "risu_diagnose",
            "arguments": {
                "action": "diagnose",
                "workspace_dir": ws.to_string_lossy(),
                "severity": "warning",
                "summary_only": true
            }
        }
    }));
    assert!(diag_summary["result"]["structuredContent"].get("findings").is_none());
    assert!(
        diag_summary["result"]["structuredContent"]["warning_count"]
            .as_u64()
            .unwrap()
            >= 1
    );

    // 6. Refactor dry_run + batch partial receipts in pack
    let pack_batch = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "tools/call",
        "params": {
            "name": "risu_pack",
            "arguments": {
                "action": "pack",
                "items": [
                    {
                        "workspace_dir": ws.to_string_lossy(),
                        "output_path": root.join("ok.charx").to_string_lossy()
                    },
                    {
                        "workspace_dir": root.join("missing-ws").to_string_lossy(),
                        "output_path": root.join("fail.charx").to_string_lossy()
                    }
                ]
            }
        }
    }));
    let pack_sc = &pack_batch["result"]["structuredContent"];
    assert_eq!(pack_sc["ok"], json!(false));
    assert_eq!(pack_sc["succeeded"], json!(1));
    assert_eq!(pack_sc["failed"], json!(1));
    assert_eq!(pack_sc["items"][0]["ok"], json!(true));
    assert_eq!(pack_sc["items"][1]["ok"], json!(false));

    // 6b. Pack dry_run + unpack workspace_dir alias ergonomics
    let dry_out = root.join("dry-run.charx");
    let pack_dry = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 131,
        "method": "tools/call",
        "params": {
            "name": "risu_pack",
            "arguments": {
                "action": "pack",
                "workspace_dir": ws.to_string_lossy(),
                "output_path": dry_out.to_string_lossy(),
                "dry_run": true
            }
        }
    }));
    assert_eq!(
        pack_dry["result"]["structuredContent"]["dry_run"],
        json!(true)
    );
    let packed_size = fs::metadata(root.join("ok.charx")).unwrap().len();
    assert_eq!(
        pack_dry["result"]["structuredContent"]["byte_size"],
        packed_size
    );
    let dry_batch = mcp.call_raw(&json!({
        "jsonrpc": "2.0", "id": "preview-batch", "method": "tools/call",
        "params": {"name": "risu_pack", "arguments": {
            "action": "pack", "dry_run": true,
            "items": [
                {"workspace_dir": ws, "output_path": dry_out},
                {"workspace_dir": root.join("missing-ws"), "output_path": dry_out}
            ]
        }}
    }));
    let result = &dry_batch["result"]["structuredContent"];
    assert_eq!(result["succeeded"], 1);
    assert_eq!(result["failed"], 1);
    assert_eq!(result["items"][0]["byte_size"], packed_size);
    assert_eq!(result["items"][1]["dry_run"], true);
    assert_eq!(result["items"][1]["ok"], false);
    assert!(
        !dry_out.exists(),
        "dry_run pack must not write output archive"
    );

    let unpack_alias_dir = root.join("unpacked-via-workspace-dir-alias");
    let unpack_alias = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 132,
        "method": "tools/call",
        "params": {
            "name": "risu_unpack",
            "arguments": {
                "action": "unpack",
                "source_path": root.join("ok.charx").to_string_lossy(),
                "workspace_dir": unpack_alias_dir.to_string_lossy()
            }
        }
    }));
    assert_eq!(
        unpack_alias["result"]["structuredContent"]["name"],
        json!("StdioBot")
    );
    assert!(unpack_alias_dir.join("uifumi.yaml").is_file());

    // 6c. Agent ergonomics: data-URI base64 import to custom nested subdir, traversal rejection,
    //     full-res & batch preview, edittrans + llm_mock simulate, uncapped audit warnings, danbooru limit > 100
    const TINY_PNG_B64: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVQI12P4z8AAAAMBAQAY3Y2wAAAAAElFTkSuQmCC";
    let data_uri_png = format!("data:image/png;base64,{TINY_PNG_B64}");
    let nested_import = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 133,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "import",
                "subdir": "other/chars/alice",
                "items": [{ "filename": "badge.png", "data_base64": data_uri_png }]
            }
        }
    }));
    let nested_rel = nested_import["result"]["structuredContent"]["imported"][0]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(nested_rel, "assets/other/chars/alice/badge.png");

    let bad_subdir = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 134,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "import",
                "subdir": "../escape",
                "items": [{ "filename": "x.png", "data_base64": data_uri_png }]
            }
        }
    }));
    assert_eq!(bad_subdir["result"]["isError"], json!(true));

    let full_preview = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 135,
        "method": "tools/call",
        "params": {
            "name": "risu_assets",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "action": "preview",
                "mode": "full",
                "rel_paths": [imported_rel, nested_rel]
            }
        }
    }));
    let full_content = full_preview["result"]["content"].as_array().unwrap();
    assert_eq!(full_content.len(), 3);
    assert_eq!(full_content[1]["type"], json!("image"));
    assert_eq!(full_content[1]["mimeType"], json!("image/png"));
    assert_eq!(full_content[1]["data"], json!(TINY_PNG_B64));
    assert_eq!(full_content[2]["type"], json!("image"));
    assert_eq!(full_content[2]["mimeType"], json!("image/png"));
    assert_eq!(full_content[2]["data"], json!(TINY_PNG_B64));
    assert_eq!(full_preview["result"]["structuredContent"]["count"], json!(2));
    assert_eq!(full_preview["result"]["structuredContent"]["mode"], json!("full"));

    let lua_dir = ws.join("scripts").join("lua");
    fs::create_dir_all(&lua_dir).unwrap();
    fs::write(
        lua_dir.join("probe.lua"),
        "function onFormSubmit(id, data)\n  local r = LLM(id, data):await()\n  setChatVar(id, 'reply', r.result)\nend\n",
    )
    .unwrap();
    let regex_dir = ws.join("scripts").join("regex");
    fs::create_dir_all(&regex_dir).unwrap();
    fs::write(
        regex_dir.join("trans.yaml"),
        "comment: trans_rule\ntype: edittrans\nflag: g\nable_flag: true\nin: HELLO\nout: ANNYEONG\n",
    )
    .unwrap();
    let sim_v063 = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 136,
        "method": "tools/call",
        "params": {
            "name": "risu_simulate",
            "arguments": {
                "workspace_dir": ws.to_string_lossy(),
                "mode": "edittrans",
                "lua_event": "form",
                "message": "btn=go",
                "input_text": "HELLO {{getvar::reply}}",
                "llm_mock": "OK_MOCK"
            }
        }
    }));
    assert_eq!(
        sim_v063["result"]["structuredContent"]["after_regex"],
        json!("ANNYEONG OK_MOCK")
    );

    // Uncapped audit warnings (>20 warnings must not be silently truncated when limit is omitted)
    let many_undef = (0..25)
        .map(|i| format!("{{{{getvar::missing_{i}}}}}"))
        .collect::<Vec<_>>()
        .join(" ");
    fs::write(ws.join("first-message.md"), &many_undef).unwrap();
    let full_audit = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 137,
        "method": "tools/call",
        "params": {
            "name": "risu_diagnose",
            "arguments": {
                "action": "audit",
                "workspace_dir": ws.to_string_lossy()
            }
        }
    }));
    let full_audit_item = &full_audit["result"]["structuredContent"]["items"][0];
    assert!(
        full_audit_item["warnings"]
            .as_array()
            .is_some_and(|w| w.len() >= 25),
        "audit without explicit limit must return all warnings, got: {full_audit_item}"
    );
    assert!(full_audit_item.get("warnings_truncated").is_none());

    // 7. Protocol errors: unknown tool (-32602), unknown arg field (isError), malformed JSON (-32700)
    let unknown_tool = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 14,
        "method": "tools/call",
        "params": { "name": "nonexistent_tool", "arguments": {} }
    }));
    assert_eq!(unknown_tool["error"]["code"], json!(-32602));

    let unknown_arg = mcp.call_raw(&json!({
        "jsonrpc": "2.0",
        "id": 15,
        "method": "tools/call",
        "params": {
            "name": "risu_diagnose",
            "arguments": { "action": "diagnose", "typo_field": true }
        }
    }));
    assert_eq!(unknown_arg["result"]["isError"], json!(true));

    mcp.send_raw("{not valid json");
    let mut err_line = String::new();
    mcp.stdout.read_line(&mut err_line).unwrap();
    let parse_err: Value = serde_json::from_str(err_line.trim()).unwrap();
    assert_eq!(parse_err["error"]["code"], json!(-32700));

    mcp.finish();
}
