use super::sync_preset::reconcile_risup_values;
use super::*;
use crate::workspace::{
    init_workspace, load_workspace, pack_to_bytes, save_workspace, unpack_bytes_to_dir,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use std::thread;
use std::time::Duration;

#[test]
fn pushes_charx_links_and_syncs_in_place_on_second_save() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    init_workspace(dir, ArtifactKind::Charx, "MockBot").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");
    let expected_origin = base_url.clone();

    let handle = thread::spawn(move || {
        let mut logout_count = 0usize;
        for _ in 0..11 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock uimori push server timed out");
            let url = req.url().to_string();
            let origin_ok = req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Origin") && h.value.as_str() == expected_origin);
            assert!(origin_ok, "Origin header missing on {url}");

            let mut body_bytes = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body_bytes);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":true,"authenticated":false}"#,
                ),
                ("POST", "/api/session") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(parsed["token"], "secret-test-token");
                    tiny_http::Response::from_string(
                        r#"{"required":true,"authenticated":true}"#,
                    )
                    .with_header(
                        tiny_http::Header::from_bytes(
                            &b"Set-Cookie"[..],
                            &b"uimori_session=abc123; Path=/; HttpOnly"[..],
                        )
                        .unwrap(),
                    )
                    .with_header(
                        tiny_http::Header::from_bytes(
                            &b"Set-Cookie"[..],
                            &b"uimori_csrf=xyz789; Path=/"[..],
                        )
                        .unwrap(),
                    )
                }
                ("DELETE", "/api/session") => {
                    let has_session_cookie = req.headers().iter().any(|h| {
                        h.field.equiv("Cookie")
                            && h.value.as_str().contains("uimori_session=abc123")
                    });
                    assert!(has_session_cookie, "Session cookie missing on logout");
                    logout_count += 1;
                    tiny_http::Response::from_string(
                        r#"{"required":true,"authenticated":false}"#,
                    )
                }
                ("POST", "/api/uploads") => {
                    let has_cookies = req.headers().iter().any(|h| {
                        h.field.equiv("Cookie")
                            && h.value.as_str().contains("uimori_session=abc123")
                            && h.value.as_str().contains("uimori_csrf=xyz789")
                    });
                    assert!(has_cookies, "Merged session cookies missing on upload");
                    tiny_http::Response::from_string(
                        r#"{"uploadId":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":100,"sha256":"abc"}"#,
                    )
                }
                ("POST", "/api/risu-imports/prepare") => tiny_http::Response::from_string(
                    r#"{"preparedId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","digest":"deadbeef","title":"MockBot"}"#,
                ),
                ("POST", "/api/risu-imports/apply") => tiny_http::Response::from_string(
                    r#"{"receipt":{"id":"rcpt_1","created":true,"items":[{"key":"bot","id":"bot_123"}]},"chat":{"id":"chat_456"}}"#,
                ),
                ("GET", "/api/resources/content/bot_123") => tiny_http::Response::from_string(
                    r#"{"id":"bot_123","revision":1,"kind":"bot","title":"MockBot","description":"","text":"","loading":"discoverable","relatedIds":[],"package":{"version":2,"nativeRisu":{"version":1,"card":{"name":"MockBot","assets":[]},"module":{"assets":[]},"assets":[],"sourceHash":"old"}}}"#,
                ),
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(parsed["kind"], "content");
                    assert_eq!(parsed["id"], "bot_123");
                    assert_eq!(parsed["expectedRevision"], 1);
                    assert_eq!(
                        parsed["model"]["package"]["nativeRisu"]["card"]["first_mes"],
                        "Updated line!"
                    );
                    tiny_http::Response::from_string(
                        r#"{"saved":{"id":"bot_123","revision":2},"created":false}"#,
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
        logout_count
    });

    let first = push_to_uimori(
        dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: Some("secret-test-token".into()),
            create_chat: true,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(first.target_id, "bot_123");
    assert!(!first.synced_in_place);
    assert!(get_uimori_link(dir).is_some());

    let mut doc = load_workspace(dir).unwrap();
    doc.first_message = "Updated line!".into();
    save_workspace(dir, &doc).unwrap();

    let second = push_to_uimori(
        dir,
        &UimoriPushRequest {
            base_url,
            access_token: Some("secret-test-token".into()),
            create_chat: true,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(handle.join().unwrap(), 2);

    assert!(second.synced_in_place);
    assert_eq!(second.target_id, "bot_123");
    assert_eq!(second.revision, Some(2));
}

#[test]
fn new_import_sends_the_exact_previewed_archive_with_a_content_length() {
    for (kind, size) in [
        (ArtifactKind::Charx, 5 * 1024 * 1024),
        (ArtifactKind::Risum, 256),
    ] {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, kind, "Import").unwrap();
        let assets = dir.join("assets/other");
        fs::create_dir_all(&assets).unwrap();
        let data = vec![0x55; size];
        fs::write(assets.join("large.webp"), &data).unwrap();
        let (name, _, bytes) = pack_to_bytes(dir).unwrap();
        let len = bytes.len() as u64;
        assert!(len > size as u64);
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let request = UimoriPushRequest {
            base_url: format!("http://{}", server.server_addr()),
            create_new: true,
            ..Default::default()
        };
        let preview = preview_push_to_uimori(dir, &request).unwrap();
        assert_eq!(preview["byte_size"], len);
        let handle = thread::spawn(move || {
            for (method, url, reply) in [
                ("GET", "/api/session", json!({"required": false})),
                ("POST", "/api/uploads", json!({"uploadId": "upload"})),
                (
                    "POST",
                    "/api/risu-imports/prepare",
                    json!({"digest": "prepared"}),
                ),
                (
                    "POST",
                    "/api/risu-imports/apply",
                    json!({"receipt": {"id": "new_id"}}),
                ),
            ] {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert_eq!((req.method().as_str(), req.url()), (method, url));
                let mut body = Vec::new();
                req.as_reader().read_to_end(&mut body).unwrap();
                if url == "/api/uploads" {
                    assert_eq!(req.body_length(), Some(bytes.len()));
                    assert!(body == bytes, "upload differs from local export");
                } else if method == "POST" {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(payload["source"]["name"], name);
                    assert_eq!(payload["kind"], preview["content_kind"]);
                }
                req.respond(tiny_http::Response::from_string(reply.to_string()))
                    .unwrap();
            }
        });
        let result = push_to_uimori(dir, &request).unwrap();
        handle.join().unwrap();
        assert_eq!(result.byte_size, len);
        let link = get_uimori_link(dir).unwrap();
        assert_eq!(
            link.asset_hashes["assets/other/large.webp"],
            crate::sha256_hex(&data)
        );
    }
}

#[test]
fn dry_run_and_save_reject_the_same_incompatible_risu_targets_before_writing() {
    for (kind, resource, target, reason) in [
        (
            ArtifactKind::Charx,
            "content",
            json!({"kind": "module", "package":{"nativeRisu":{}}}),
            "종류",
        ),
        (
            ArtifactKind::Charx,
            "content",
            json!({"kind": "bot", "package":{}}),
            "package.nativeRisu",
        ),
        (
            ArtifactKind::Risup,
            "prompt-preset",
            json!({"program":{}}),
            "program.nativeRisuPreset",
        ),
    ] {
        let stage = tempfile::tempdir().unwrap();
        init_workspace(stage.path(), kind, "Rejected").unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let request = UimoriPushRequest {
            base_url: format!("http://{}", server.server_addr()),
            target_id: Some("existing".into()),
            ..Default::default()
        };
        let handle = thread::spawn(move || {
            let mut remote = target;
            remote["id"] = json!("existing");
            remote["revision"] = json!(4);
            for _ in 0..2 {
                for (path, reply) in [
                    ("/api/session".to_owned(), json!({"required": false})),
                    (
                        format!("/api/resources/{resource}/existing"),
                        remote.clone(),
                    ),
                ] {
                    let req = server
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap()
                        .unwrap();
                    assert_eq!(req.method().as_str(), "GET");
                    assert_eq!(req.url(), path);
                    req.respond(tiny_http::Response::from_string(reply.to_string()))
                        .unwrap();
                }
            }
        });
        let preview = preview_push_to_uimori(stage.path(), &request)
            .unwrap_err()
            .to_string();
        let save = push_to_uimori(stage.path(), &request)
            .unwrap_err()
            .to_string();
        handle.join().unwrap();
        assert!(preview.contains(reason), "{preview}");
        assert_eq!(preview, save);
        assert!(get_uimori_link(stage.path()).is_none());
    }
}

#[test]
fn revokes_session_on_drop_even_when_request_fails_and_retries_transient_logout_error() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");
    let expected_origin = base_url.clone();

    let handle = thread::spawn(move || {
        let mut delete_attempts = 0usize;
        for _ in 0..5 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock uimori error-logout server timed out");
            let url = req.url().to_string();
            let origin_ok = req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Origin") && h.value.as_str() == expected_origin);
            assert!(origin_ok, "Origin header missing on {url}");
            let mut body_bytes = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body_bytes);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":true,"authenticated":false}"#,
                ),
                ("POST", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":true,"authenticated":true}"#,
                )
                .with_header(
                    tiny_http::Header::from_bytes(
                        &b"Set-Cookie"[..],
                        &b"uimori_session=errtok999; Path=/; HttpOnly"[..],
                    )
                    .unwrap(),
                ),
                ("GET", "/api/library?view=summary") => {
                    tiny_http::Response::from_string(r#"{"message":"boom"}"#)
                        .with_status_code(500)
                }
                ("DELETE", "/api/session") => {
                    let has_cookie = req.headers().iter().any(|h| {
                        h.field.equiv("Cookie")
                            && h.value.as_str().contains("uimori_session=errtok999")
                    });
                    assert!(has_cookie, "Session cookie missing on error-path logout");
                    delete_attempts += 1;
                    if delete_attempts == 1 {
                        tiny_http::Response::from_string(r#"{"message":"busy"}"#)
                            .with_status_code(503)
                    } else {
                        tiny_http::Response::from_string(
                            r#"{"required":true,"authenticated":false}"#,
                        )
                    }
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
        delete_attempts
    });

    let err = list_uimori_library(&base_url, Some("secret-test-token"))
        .expect_err("500 library response should fail");
    assert!(err.to_string().contains("500"));
    assert_eq!(handle.join().unwrap(), 2);
}

#[test]
fn lists_and_pulls_charx_from_mock_uimori_library() {
    let src_stage = tempfile::tempdir().unwrap();
    let dst_stage = tempfile::tempdir().unwrap();
    let src_dir = src_stage.path();
    let dst_dir = dst_stage.path();
    init_workspace(src_dir, ArtifactKind::Charx, "LibraryBot").unwrap();
    let image = vec![0x42; 5 * 1024 * 1024];
    fs::create_dir_all(src_dir.join("assets")).unwrap();
    fs::write(src_dir.join("assets/large.webp"), &image).unwrap();
    let (_, _, charx_bytes) = pack_to_bytes(src_dir).unwrap();
    let byte_size = charx_bytes.len() as u64;

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..4 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock uimori library server timed out");
            let url = req.url().to_string();
            let resp = match url.as_str() {
                "/api/session" => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                "/api/library?view=summary" => tiny_http::Response::from_string(
                    r#"{"contents":[{"id":"bot_9","revision":3,"kind":"bot","title":"LibraryBot","hasPackage":true}],"promptPresets":[{"id":"pr_1","revision":2,"title":"Pheme","role":"main"}]}"#,
                ),
                "/api/content/bot_9/risu-export" => {
                    tiny_http::Response::from_data(charx_bytes.clone())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"3"[..])
                                .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Content-Disposition"[..],
                                &b"attachment; filename=\"uimori.charx\""[..],
                            )
                            .unwrap(),
                        )
                }
                other => panic!("Unexpected request: {other}"),
            };
            let _ = req.respond(resp);
        }
    });

    let list = list_uimori_library(&base_url, None).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "bot_9");
    assert_eq!(list[1].id, "pr_1");

    let pulled = pull_from_uimori(
        &UimoriPullRequest {
            base_url,
            access_token: None,
            resource_kind: "content".into(),
            target_id: "bot_9".into(),
        },
        dst_dir,
    )
    .unwrap();
    handle.join().unwrap();

    assert_eq!(pulled.title, "LibraryBot");
    assert_eq!(pulled.byte_size, byte_size);
    assert!(fs::read(dst_dir.join("assets/large.webp")).unwrap() == image);
    assert_eq!(pulled.revision, Some(3));
    let link = get_uimori_link(dst_dir).expect("uimori link must be recorded");
    assert_eq!(link.target_id, "bot_9");
    assert_eq!(link.last_revision, Some(3));
    assert_eq!(
        link.asset_hashes["assets/large.webp"],
        crate::sha256_hex(&image)
    );
}

#[test]
fn https_request_uses_native_tls_without_panicking() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            drop(stream);
        }
    });

    let err = list_uimori_library(&format!("https://{addr}"), None).unwrap_err();
    handle.join().unwrap();

    match err {
        UifumiError::Format(msg) => {
            assert!(
                msg.contains("Uimori 서버에 연결하지 못했습니다"),
                "unexpected error message: {msg}"
            );
        }
        other => panic!("expected Format error, got: {other:?}"),
    }
}

#[test]
fn incremental_asset_sync_uploads_only_changed_blobs_in_place() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    init_workspace(dir, ArtifactKind::Charx, "AssetBot").unwrap();

    let png_a: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 1];
    let png_b: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 2];
    let png_a_v2: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 3];
    fs::create_dir_all(dir.join("assets").join("icon")).unwrap();
    fs::create_dir_all(dir.join("assets").join("other")).unwrap();
    let icon_path = dir.join("assets").join("icon").join("main.png");
    let extra_path = dir.join("assets").join("other").join("smile.png");
    fs::write(&icon_path, &png_a).unwrap();

    let initial_hashes = compute_workspace_asset_hashes(dir);
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    save_uimori_link(
        dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "bot_assets_1".into(),
            title: "AssetBot".into(),
            last_revision: Some(1),
            asset_hashes: initial_hashes,
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    fs::write(&extra_path, &png_b).unwrap();
    let mut raw = crate::workspace::load_raw_sidecar(dir).unwrap();
    raw.card = Some(json!({"data": {"assets": [
        {"uri": "embeded://assets/other/smile.png", "name": "happy", "ext": "png"},
        {"uri": "embedded://assets/other/smile.png", "name": "cheer", "ext": "png"}
    ]}}));
    crate::workspace::write_raw_sidecar(dir, &raw).unwrap();

    let hash_a = "1".repeat(64);
    let hash_b = "2".repeat(64);
    let hash_a_v2 = "3".repeat(64);
    let hash_a_c = hash_a.clone();
    let hash_b_c = hash_b.clone();
    let hash_a_v2_c = hash_a_v2.clone();

    let handle = thread::spawn(move || {
        let mut blob_uploads = 0usize;
        let mut rev = 1i64;
        let mut stored_pkg = json!({
            "version": 2,
            "id": "bot_assets_1",
            "revision": 1,
            "title": "AssetBot",
            "description": "",
            "images": [{
                "id": "image-0",
                "title": "원격에서 편집한 제목",
                "description": "원본 설명",
                "blobHash": hash_a_c,
                "mime": "image/webp",
                "allowedUse": "both"
            }, {
                "id": "image-1",
                "title": "대표 이미지",
                "description": "두 번째 별칭",
                "blobHash": hash_a_c,
                "mime": "image/webp",
                "allowedUse": "profile"
            }],
            "portraitImageId": "image-1",
            "lore": [],
            "nativeRisu": {
                "version": 1,
                "card": {
                    "name": "AssetBot",
                    "assets": [{
                        "type": "icon",
                        "uri": "embeded://assets/icon/main.png",
                        "name": "main",
                        "ext": "png"
                    }, {
                        "type": "x-risu-asset",
                        "uri": "embeded://assets/icon/main.png",
                        "name": "avatar",
                        "ext": "png",
                        "custom": {"keep": true}
                    }]
                },
                "module": { "assets": [], "extensions": { "uimori": { "flag": true } } },
                "assets": [{
                    "name": "main",
                    "uri": "embeded://assets/icon/main.png",
                    "imageId": "image-0"
                }, {
                    "name": "avatar",
                    "uri": "embeded://assets/icon/main.png",
                    "imageId": "image-1"
                }],
                "sourceHash": "0".repeat(64)
            }
        });

        for _ in 0..8 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock asset sync server timed out");
            let url = req.url().to_string();
            let mut body = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/resources/content/bot_assets_1") => {
                    let doc = json!({
                        "id": "bot_assets_1",
                        "revision": rev,
                        "kind": "bot",
                        "title": "AssetBot",
                        "description": "",
                        "text": "",
                        "loading": "discoverable",
                        "relatedIds": [],
                        "package": stored_pkg,
                    });
                    tiny_http::Response::from_string(doc.to_string())
                }
                ("POST", "/api/package-image-blobs") => {
                    blob_uploads += 1;
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    let decoded = B64.decode(parsed["base64"].as_str().unwrap()).unwrap();
                    let h = if decoded.last() == Some(&2) {
                        hash_b_c.clone()
                    } else {
                        hash_a_v2_c.clone()
                    };
                    tiny_http::Response::from_string(
                        json!({
                            "hash": h,
                            "mime": "image/webp",
                            "url": format!("/api/package-image-blobs/{h}")
                        })
                        .to_string(),
                    )
                }
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(parsed["id"], "bot_assets_1");
                    assert_eq!(parsed["expectedRevision"], rev);
                    stored_pkg = parsed["model"]["package"].clone();
                    let native = &stored_pkg["nativeRisu"];
                    let images = native["assets"].as_array().unwrap();
                    assert_eq!(images[0]["imageId"], "image-0");
                    assert_eq!(images[1]["imageId"], "image-1");
                    assert_eq!(images[1]["name"], "avatar");
                    assert_eq!(native["card"]["assets"][1]["custom"]["keep"], true);
                    if rev == 1 {
                        assert_eq!(images.len(), 4);
                        assert_eq!(images[2]["name"], "happy");
                        assert_eq!(images[3]["name"], "cheer");
                        assert_eq!(images[2]["imageId"], images[3]["imageId"]);
                        assert_eq!(native["card"]["assets"][3]["name"], "cheer");
                    } else {
                        assert_eq!(images.len(), 3);
                        assert_eq!(images[2]["name"], "pose");
                        assert_eq!(images[2]["imageId"], "image-0");
                        assert_eq!(native["card"]["assets"].as_array().unwrap().len(), 3);
                        assert_eq!(native["card"]["assets"][2]["vendor"], "added");
                    }
                    rev += 1;
                    tiny_http::Response::from_string(
                        json!({ "saved": { "id": "bot_assets_1", "revision": rev }, "created": false })
                            .to_string(),
                    )
                }
                other => panic!("Unexpected request during incremental sync: {other:?}"),
            };
            let _ = req.respond(resp);
        }
        (blob_uploads, stored_pkg)
    });

    let add_res = push_to_uimori(
        dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(add_res.synced_in_place);
    assert_eq!(add_res.target_id, "bot_assets_1");
    assert_eq!(add_res.revision, Some(2));

    fs::write(&icon_path, &png_a_v2).unwrap();
    fs::remove_file(&extra_path).unwrap();
    raw.card = Some(json!({"data": {"assets": [
        {"uri": "embeded://assets/icon/main.png", "name": "avatar", "custom": {"keep": false}},
        {"uri": "embedded://assets/icon/main.png", "name": "pose", "vendor": "added"}
    ]}}));
    crate::workspace::write_raw_sidecar(dir, &raw).unwrap();

    let mod_del_res = push_to_uimori(
        dir,
        &UimoriPushRequest {
            base_url,
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    let (blob_uploads, final_pkg) = handle.join().unwrap();

    assert!(mod_del_res.synced_in_place);
    assert_eq!(mod_del_res.target_id, "bot_assets_1");
    assert_eq!(mod_del_res.revision, Some(3));
    assert_eq!(blob_uploads, 2);
    assert_eq!(final_pkg["portraitImageId"], "image-1");
    let final_imgs = final_pkg["images"].as_array().unwrap();
    assert_eq!(final_imgs.len(), 2);
    assert_eq!(final_imgs[0]["id"], "image-0");
    assert_eq!(final_imgs[0]["blobHash"], hash_a_v2);
    assert_eq!(final_imgs[0]["title"], "원격에서 편집한 제목");
    assert_eq!(final_imgs[0]["description"], "원본 설명");
    assert_eq!(final_imgs[1]["id"], "image-1");
    assert_eq!(final_imgs[1]["blobHash"], hash_a_v2);
    assert_eq!(final_imgs[1]["title"], "대표 이미지");
    assert_eq!(final_imgs[1]["description"], "두 번째 별칭");
    assert_eq!(final_imgs[1]["allowedUse"], "profile");
    assert_eq!(
        final_pkg["nativeRisu"]["module"]["extensions"]["uimori"]["flag"],
        true
    );
}

type ImageSaves = Vec<(Vec<u8>, Value)>;

fn linked_image_server(
    dir: &Path,
    kind: &'static str,
    mut package: Value,
    save_count: usize,
) -> (UimoriPushRequest, thread::JoinHandle<ImageSaves>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let (asset_hashes, asset_stats) = compute_workspace_asset_hashes_with_cache(dir, None, true);
    save_uimori_link(
        dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            resource_kind: "content".into(),
            content_kind: Some(kind.into()),
            target_id: "image_sync".into(),
            title: "Order".into(),
            last_revision: Some(1),
            asset_hashes,
            asset_stats,
        },
    )
    .unwrap();

    let handle = thread::spawn(move || {
        let mut uploads = Vec::new();
        let mut saves = Vec::new();
        while saves.len() < save_count {
            let mut request = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            let mut body = Vec::new();
            request.as_reader().read_to_end(&mut body).unwrap();
            let response = match (request.method().as_str(), request.url()) {
                ("GET", "/api/session") => json!({"required": false}),
                ("GET", "/api/resources/content/image_sync") => {
                    json!({"id": "image_sync", "kind": kind, "revision": saves.len() + 1, "package": package})
                }
                ("POST", "/api/package-image-blobs") => {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    let bytes = B64.decode(payload["base64"].as_str().unwrap()).unwrap();
                    uploads.push(*bytes.last().unwrap());
                    json!({"hash": crate::sha256_hex(&bytes), "mime": "image/png"})
                }
                ("POST", "/api/resources/save") => {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    package = payload["model"]["package"].clone();
                    uploads.sort_unstable();
                    saves.push((std::mem::take(&mut uploads), package.clone()));
                    json!({"saved": {"revision": saves.len() + 1}})
                }
                other => panic!("unexpected image request: {other:?}"),
            };
            request
                .respond(tiny_http::Response::from_string(response.to_string()))
                .unwrap();
        }
        saves
    });
    let req = UimoriPushRequest {
        base_url,
        force_rehash: true,
        ..Default::default()
    };
    (req, handle)
}

#[test]
fn remote_onboarding_survives_until_the_workspace_owns_it_and_can_then_be_removed() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path();
    init_workspace(dir, ArtifactKind::Charx, "Intro").unwrap();
    let remote = json!({"title": "remote", "html": "<p>hello</p>", "vendor": {"keep": 42}});
    let package = json!({
        "images": [],
        "nativeRisu": {
            "card": {"extensions": {"risuai": {"onboarding": remote}}},
            "assets": []
        }
    });
    let (req, handle) = linked_image_server(dir, "bot", package, 3);
    fs::write(dir.join("description.md"), "Only the text changed").unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::create_dir_all(dir.join("onboarding")).unwrap();
    let config = dir.join("onboarding/config.yaml");
    fs::write(&config, "enabled: true\ntitle: local\n").unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::remove_file(config).unwrap();
    push_to_uimori(dir, &req).unwrap();
    let saves = handle.join().unwrap();
    let key = "/nativeRisu/card/extensions/risuai/onboarding";
    assert_eq!(saves[0].1.pointer(key), Some(&remote));
    assert_eq!(saves[1].1.pointer(key).unwrap()["title"], "local");
    assert!(saves[2].1.pointer(key).is_none());
    assert!(saves.iter().all(|(uploads, _)| uploads.is_empty()));
}

#[test]
fn charx_sync_reuses_pulled_images_and_keeps_an_unbound_remote_portrait_until_explicit_wipe() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path();
    init_workspace(dir, ArtifactKind::Charx, "Images").unwrap();
    let image = |tag: u8| [b"\x89PNG\r\n\x1a\n".as_slice(), &[tag]].concat();
    fs::create_dir_all(dir.join("assets/uimori")).unwrap();
    let drawing = dir.join("assets/uimori/drawing.png");
    let old = dir.join("assets/old.png");
    fs::write(&drawing, image(1)).unwrap();
    fs::write(&old, image(2)).unwrap();
    let row = |id: &str, tag| {
        json!({
            "id": id, "title": id, "mime": "image/png", "blobHash": crate::sha256_hex(&image(tag)),
            "description": format!("remote-{id}"), "allowedUse": "both",
        })
    };
    let portrait = row("portrait", 3);
    let package = json!({
        "images": [row("drawing", 1), row("old", 2), portrait],
        "portraitImageId": "portrait",
        "nativeRisu": {
            "version": 1,
            "card": {"assets": [{"name": "old", "uri": "embeded://assets/old.png"}]},
            "assets": [{"name": "old", "uri": "embeded://assets/old.png", "imageId": "old"}]
        }
    });
    let (req, handle) = linked_image_server(dir, "bot", package, 3);
    fs::remove_file(old).unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::write(&drawing, image(4)).unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::remove_file(drawing).unwrap();
    push_to_uimori(
        dir,
        &UimoriPushRequest {
            allow_empty_assets: true,
            ..req
        },
    )
    .unwrap();
    let saves = handle.join().unwrap();
    assert!(saves[0].0.is_empty());
    assert_eq!(saves[1].0, [4]);
    for (index, tag) in [1, 4].into_iter().enumerate() {
        let pkg = &saves[index].1;
        let images = pkg["images"].as_array().unwrap();
        assert_eq!(images.len(), 2);
        assert!(images.contains(&portrait));
        assert_eq!(pkg["portraitImageId"], "portrait");
        let drawn = images.iter().find(|img| img["id"] == "drawing").unwrap();
        assert_eq!(drawn["description"], "remote-drawing");
        assert_eq!(drawn["blobHash"], crate::sha256_hex(&image(tag)));
        assert_eq!(pkg["nativeRisu"]["assets"][0]["imageId"], "drawing");
    }
    assert_eq!(saves[2].1["images"], json!([]));
    assert_eq!(saves[2].1["nativeRisu"]["assets"], json!([]));
    assert!(saves[2].1.get("portraitImageId").is_none());
}

#[test]
fn standalone_module_does_not_promote_an_asset_named_main_to_an_icon() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path();
    init_workspace(dir, ArtifactKind::Risum, "No icon").unwrap();
    let package = json!({
        "images": [],
        "nativeRisu": {"version": 1, "card": {}, "assets": [], "module": {"assets": []}}
    });
    let (req, handle) = linked_image_server(dir, "module", package, 1);
    fs::create_dir_all(dir.join("assets")).unwrap();
    fs::write(dir.join("assets/main.png"), b"\x89PNG\r\n\x1a\nA").unwrap();
    push_to_uimori(dir, &req).unwrap();
    let saves = handle.join().unwrap();
    let pkg = &saves[0].1;
    assert_eq!(
        pkg["nativeRisu"]["module"]["assets"],
        json!([["main", "", "png"]])
    );
    assert!(pkg.get("portraitImageId").is_none());
    assert!(pkg["nativeRisu"]["module"].get("icon").is_none());
}

#[test]
fn risum_sync_keeps_export_order_duplicate_names_and_the_separate_icon() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path();
    let image = |tag: u8| [b"\x89PNG\r\n\x1a\n".as_slice(), &[tag]].concat();
    let tuples = json!([
        ["Z", "original/z.png", "png", {"author": "Z"}],
        ["A", "original/a.png", "png"],
        ["Twin", "original/one.png", "png"],
        ["Twin", "original/two.png", "png", {"author": "Twin 2"}],
        ["main", "original/main.png", "png"]
    ]);
    let source = json!({"type": "risuModule", "module": {"name": "Order", "assets": tuples}});
    let bytes = (0..5).map(image).collect::<Vec<_>>();
    let archive = crate::codec_risum::build_risum(&source, &bytes).unwrap();
    unpack_bytes_to_dir("risum", "Order", &archive, dir).unwrap();
    let mut raw = crate::workspace::load_raw_sidecar(dir).unwrap();
    // Legacy sidecars had only three fields. Keep this tuple's server-only tail.
    raw.risum_asset_map[3].extra.clear();
    crate::workspace::write_raw_sidecar(dir, &raw).unwrap();
    let file = |index: usize| dir.join(&raw.risum_asset_map[index].file_path);
    // The standalone Uimori importer appends a separate icon after module.assets.
    let icon = format!("data:image/png;base64,{}", B64.encode(image(5)));
    let mut package = json!({
        "images": [],
        "portraitImageId": "image-5",
        "nativeRisu": {
            "version": 1, "card": {}, "assets": [],
            "module": {"name": "Order", "assets": tuples, "icon": icon}
        }
    });
    for index in 0..=5 {
        let name = tuples[index][0].as_str().unwrap_or("main");
        let id = format!("image-{index}");
        package["images"].as_array_mut().unwrap().push(json!({
            "id": id, "title": name, "description": format!("metadata-{index}"),
            "mime": "image/png", "blobHash": crate::sha256_hex(&image(index as u8)),
            "allowedUse": if index == 5 { "profile" } else { "both" }
        }));
        package["nativeRisu"]["assets"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name": name, "uri": format!("embeded://module-assets/{index}"), "imageId": id,
            }));
    }
    let (req, handle) = linked_image_server(dir, "module", package, 4);
    fs::write(file(0), image(10)).unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::remove_file(file(0)).unwrap();
    fs::remove_file(file(2)).unwrap();
    fs::write(dir.join("assets/0-before.png"), image(11)).unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::write(file(2), image(12)).unwrap();
    fs::write(file(3), image(13)).unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::write(dir.join("description.md"), "only text").unwrap();
    push_to_uimori(dir, &req).unwrap();
    let saves = handle.join().unwrap();
    let added = json!(["0-before", "", "png"]);
    for (step, expected, tags, uploads) in [
        (0, tuples.clone(), vec![10, 1, 2, 3, 4], vec![10]),
        (
            1,
            json!([tuples[1], tuples[3], tuples[4], added]),
            vec![1, 3, 4, 11],
            vec![11],
        ),
        (
            2,
            json!([tuples[1], tuples[2], tuples[3], tuples[4], added]),
            vec![1, 12, 13, 4, 11],
            vec![12, 13],
        ),
        (
            3,
            json!([tuples[1], tuples[2], tuples[3], tuples[4], added]),
            vec![1, 12, 13, 4, 11],
            vec![],
        ),
    ] {
        let (actual_uploads, pkg) = &saves[step];
        let native = &pkg["nativeRisu"];
        assert_eq!(native["module"]["assets"], expected, "step {step}");
        assert_eq!(actual_uploads, &uploads, "step {step}");
        assert_eq!(pkg["portraitImageId"], "image-5");
        assert_eq!(native["module"]["icon"], icon);
        let bindings = native["assets"].as_array().unwrap();
        let images = pkg["images"].as_array().unwrap();
        assert_eq!(bindings.len(), tags.len() + 1);
        assert_eq!(images.len(), tags.len() + 1);
        // risu-export.ts chooses the numbered URI first, independently of array order.
        for (index, tag) in tags.iter().chain([5].iter()).enumerate() {
            let uri = format!("embeded://module-assets/{index}");
            let binding = bindings.iter().find(|b| b["uri"] == uri).unwrap();
            let row = images
                .iter()
                .find(|im| im["id"] == binding["imageId"])
                .unwrap();
            assert_eq!(
                row["blobHash"],
                crate::sha256_hex(&image(*tag)),
                "step {step}, index {index}"
            );
            if *tag == 3 || *tag == 13 {
                assert_eq!(row["id"], "image-3");
                assert_eq!(row["description"], "metadata-3");
            }
            if *tag == 5 {
                assert_eq!(row["id"], "image-5");
                assert_eq!(row["allowedUse"], "profile");
            } else {
                assert_eq!(binding["name"], expected[index][0]);
            }
        }
    }
}

#[test]
fn sync_stages_one_blob_per_digest_and_tracks_edits_during_the_request() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path();
    init_workspace(dir, ArtifactKind::Charx, "Snapshot").unwrap();
    let assets = dir.join("assets/other");
    fs::create_dir_all(&assets).unwrap();
    let a = b"\x89PNG\r\n\x1a\nA";
    // Force the batch to spill, whichever order the hashing workers finish in.
    let mut large = b"\x89PNG\r\n\x1a\nB".to_vec();
    large.resize(5 * 1024 * 1024, 7);
    let b = large.as_slice();
    let edited = b"\x89PNG\r\n\x1a\nedited";
    let changing_path = assets.join("a.png");
    fs::write(&changing_path, a).unwrap();
    fs::write(assets.join("alias.png"), a).unwrap();
    fs::write(assets.join("b.png"), b).unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let handle = thread::spawn(move || {
        let mut pkg = json!({"images": [], "nativeRisu": {"card": {"assets": []}, "assets": []}});
        let mut uploads = Vec::new();
        let mut saves = Vec::new();
        let mut preview = true;
        while saves.len() < 3 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            let mut body = Vec::new();
            req.as_reader().read_to_end(&mut body).unwrap();
            let response = match (req.method().as_str(), req.url()) {
                ("GET", "/api/session") => json!({"required": false}),
                ("GET", "/api/resources/content/bot_snapshot") => {
                    // An editor saves after the local snapshot, before upload.
                    if preview {
                        preview = false;
                    } else if saves.is_empty() {
                        fs::write(&changing_path, edited).unwrap();
                    }
                    json!({"id": "bot_snapshot", "kind": "bot", "revision": saves.len() + 1, "package": pkg})
                }
                ("POST", "/api/package-image-blobs") => {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    let bytes = B64.decode(payload["base64"].as_str().unwrap()).unwrap();
                    let hash = crate::sha256_hex(&bytes);
                    uploads.push(hash.clone());
                    json!({"hash": hash, "mime": "image/png"})
                }
                ("POST", "/api/resources/save") => {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    pkg = payload["model"]["package"].clone();
                    saves.push((std::mem::take(&mut uploads), pkg.clone()));
                    if saves.len() == 1 {
                        // A remote edit links two paths to one image. Only the first
                        // path was edited locally and needs a new image on the next push.
                        let shared = pkg["images"][0]["id"].clone();
                        pkg["nativeRisu"]["assets"][1]["imageId"] = shared.clone();
                        pkg["portraitImageId"] = shared;
                        pkg["images"].as_array_mut().unwrap().remove(1);
                    }
                    json!({"saved": {"revision": saves.len() + 1}})
                }
                other => panic!("unexpected snapshot request: {other:?}"),
            };
            req.respond(tiny_http::Response::from_string(response.to_string()))
                .unwrap();
        }
        saves
    });
    let req = UimoriPushRequest {
        base_url,
        target_id: Some("bot_snapshot".into()),
        ..Default::default()
    };
    let preview = preview_push_to_uimori(dir, &req).unwrap();
    assert_eq!(preview["changed_asset_count"], 3);
    assert!(get_uimori_link(dir).is_none());
    push_to_uimori(dir, &req).unwrap();
    let first = get_uimori_link(dir).unwrap();
    push_to_uimori(dir, &req).unwrap();
    fs::write(dir.join("description.md"), "text only").unwrap();
    push_to_uimori(
        dir,
        &UimoriPushRequest {
            force_rehash: true,
            ..req
        },
    )
    .unwrap();
    let saves = handle.join().unwrap();
    let (uploads, pkg) = &saves[0];
    assert_eq!(uploads.len(), 2);
    assert!(uploads.contains(&crate::sha256_hex(a)));
    assert!(uploads.contains(&crate::sha256_hex(b)));
    let images = pkg["images"].as_array().unwrap();
    assert_eq!(images.len(), 3);
    assert_ne!(images[0]["id"], images[1]["id"]);
    assert_eq!(
        images[0]["blobHash"],
        first.asset_hashes["assets/other/a.png"]
    );
    assert_eq!(
        images[1]["blobHash"],
        first.asset_hashes["assets/other/alias.png"]
    );
    let stat = &first.asset_stats["assets/other/a.png"];
    assert_eq!(stat.sha256, crate::sha256_hex(a));
    assert_eq!(stat.size, a.len() as u64);
    assert_eq!(saves[1].0, [crate::sha256_hex(edited)]);
    let second = &saves[1].1;
    assert_ne!(second["images"][0]["id"], images[0]["id"]);
    assert_eq!(second["images"][0]["blobHash"], crate::sha256_hex(edited));
    assert_eq!(second["images"][1]["id"], images[0]["id"]);
    assert_eq!(second["images"][1]["blobHash"], crate::sha256_hex(a));
    assert_eq!(second["portraitImageId"], images[0]["id"]);
    assert_eq!(
        second["nativeRisu"]["assets"][1]["imageId"],
        images[0]["id"]
    );
    assert!(saves[2].0.is_empty());
    assert_eq!(saves[2].1["images"], saves[1].1["images"]);
    let last = get_uimori_link(dir).unwrap();
    assert_eq!(
        last.asset_hashes["assets/other/a.png"],
        crate::sha256_hex(edited)
    );
    let stat = &last.asset_stats["assets/other/a.png"];
    assert_eq!(stat.sha256, crate::sha256_hex(edited));
    assert_eq!(stat.size, edited.len() as u64);
}

#[test]
fn rejected_parallel_upload_never_saves_content_or_advances_the_link() {
    let ws = tempfile::tempdir().unwrap();
    let dir = ws.path();
    init_workspace(dir, ArtifactKind::Charx, "Rejected").unwrap();
    let assets = dir.join("assets/other");
    fs::create_dir_all(&assets).unwrap();
    for name in ["a", "b"] {
        fs::write(
            assets.join(format!("{name}.png")),
            [b"\x89PNG\r\n\x1a\n", name.as_bytes()].concat(),
        )
        .unwrap();
    }
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", server.server_addr().to_ip().unwrap());
    save_uimori_link(
        dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            resource_kind: "content".into(),
            content_kind: Some("bot".into()),
            target_id: "bot_rejected".into(),
            title: "Rejected".into(),
            last_revision: Some(7),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();
    let link_path = dir.join(".uifumi/uimori-link.json");
    let before = fs::read(&link_path).unwrap();
    let handle = thread::spawn(move || {
        let mut uploads = 0;
        loop {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap();
            let mut body = Vec::new();
            req.as_reader().read_to_end(&mut body).unwrap();
            let response = match (req.method().as_str(), req.url()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(r#"{"required":true}"#),
                ("POST", "/api/session") => tiny_http::Response::from_string("{}").with_header(
                    tiny_http::Header::from_bytes("Set-Cookie", "session=mock; Path=/").unwrap(),
                ),
                ("GET", "/api/resources/content/bot_rejected") => tiny_http::Response::from_string(
                    r#"{"id":"bot_rejected","kind":"bot","revision":7,"package":{"nativeRisu":{"card":{}}}}"#,
                ),
                ("POST", "/api/package-image-blobs") => {
                    assert!(req
                        .headers()
                        .iter()
                        .any(|h| h.field.equiv("Cookie") && h.value.as_str() == "session=mock"));
                    uploads += 1;
                    if uploads == 1 {
                        tiny_http::Response::from_string(r#"{"hash":"first","mime":"image/png"}"#)
                    } else {
                        tiny_http::Response::from_string(r#"{"message":"image rejected"}"#)
                            .with_status_code(413)
                    }
                }
                ("DELETE", "/api/session") => {
                    req.respond(tiny_http::Response::from_string("{}")).unwrap();
                    return uploads;
                }
                other => panic!("unexpected request after failed upload: {other:?}"),
            };
            req.respond(response).unwrap();
        }
    });
    let error = push_to_uimori(
        dir,
        &UimoriPushRequest {
            base_url,
            access_token: Some("mock".into()),
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert_eq!(handle.join().unwrap(), 2);
    assert!(
        error.contains("assets/other/")
            && error.contains("413")
            && error.contains("image rejected"),
        "{error}"
    );
    assert_eq!(fs::read(&link_path).unwrap(), before);
}

#[test]
fn parses_uifumi_deep_link_and_finds_linked_workspace() {
    let parsed = parse_uifumi_uri(
        "uifumi://open?url=https%3A%2F%2Fuimori.example.ts.net%2F&kind=content&id=bot_42&title=%EA%B3%A0%EC%84%9C%EA%B4%80&token=ignored",
    )
    .unwrap();
    assert_eq!(parsed.base_url, "https://uimori.example.ts.net");
    assert_eq!(parsed.resource_kind, "content");
    assert_eq!(parsed.target_id, "bot_42");
    assert_eq!(parsed.title.as_deref(), Some("고서관"));

    assert!(
        parse_uifumi_uri("http://open?url=http://127.0.0.1:4310&kind=content&id=a").is_none()
    );
    assert!(
        parse_uifumi_uri("uifumi://open?url=http://127.0.0.1:4310&kind=evil&id=a").is_none()
    );
    assert!(
        parse_uifumi_uri("uifumi://open?url=http://127.0.0.1:4310&kind=content&id=../bad")
            .is_none()
    );

    let root = tempfile::tempdir().unwrap();
    let ws = root.path().join("my-bot");
    init_workspace(&ws, ArtifactKind::Charx, "고서관").unwrap();
    save_uimori_link(
        &ws,
        &UimoriLinkState {
            persona_sync: None,
            base_url: "https://uimori.example.ts.net".into(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "bot_42".into(),
            title: "고서관".into(),
            last_revision: Some(5),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let found = find_linked_workspace(
        &[root.path().to_path_buf()],
        "https://uimori.example.ts.net/",
        "content",
        "bot_42",
    );
    assert_eq!(found.as_deref(), Some(ws.as_path()));
}

#[test]
fn risup_in_place_sync_reconciles_values_and_surfaces_http_400_without_duplicating() {
    let reconciled = reconcile_risup_values(
        "=Group=group\nmode=모드=select=RP,소설\ncot=추론=check\nnote=메모=text\n=End=groupEnd\n",
        &json!({
            "removed_old_key": "1",
            "mode": "9",
            "cot": true,
            "note": "hello"
        }),
    );
    assert_eq!(
        reconciled,
        json!({
            "mode": "0",
            "cot": "1",
            "note": "hello"
        })
    );

    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    init_workspace(dir, ArtifactKind::Risup, "MockPreset").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    save_uimori_link(
        dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "prompt-preset".into(),
            target_id: "preset_existing".into(),
            title: "MockPreset".into(),
            last_revision: Some(1),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let handle = thread::spawn(move || {
        for _ in 0..3 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock preset server timed out");
            let resp = match (req.method().as_str(), req.url()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/resources/prompt-preset/preset_existing") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"preset_existing","revision":1,"role":"main","program":{"version":1,"nativeRisuPreset":{"version":1,"preset":{}}},"values":{"stale_key":"1"}}"#,
                    )
                }
                ("POST", "/api/resources/save") => {
                    tiny_http::Response::from_string(r#"{"message":"validation failed"}"#)
                        .with_status_code(400)
                }
                other => {
                    panic!("Unexpected fallback request (should not duplicate!): {other:?}")
                }
            };
            let _ = req.respond(resp);
        }
    });

    let err = push_to_uimori(
        dir,
        &UimoriPushRequest {
            base_url,
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap_err();
    handle.join().unwrap();
    assert!(err.to_string().contains("400"));
    assert_eq!(get_uimori_link(dir).unwrap().target_id, "preset_existing");
}

#[test]
fn asset_stat_cache_reuses_old_entries_and_honors_force_rehash() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path();
    init_workspace(dir, ArtifactKind::Charx, "CacheBot").unwrap();
    let other = dir.join("assets").join("other");
    fs::create_dir_all(&other).unwrap();
    let img_path = other.join("sample.png");
    fs::write(&img_path, b"payload-v1").unwrap();

    std::thread::sleep(Duration::from_millis(80));
    let (hashes1, stats1) = compute_workspace_asset_hashes_with_cache(dir, None, false);
    let rel = "assets/other/sample.png";
    let real_hash = hashes1.get(rel).unwrap().clone();
    assert_eq!(stats1.get(rel).unwrap().sha256, real_hash);

    let mut poisoned_stats = stats1.clone();
    poisoned_stats.get_mut(rel).unwrap().sha256 = "cached_sentinel".into();

    let (hashes_cached, _) =
        compute_workspace_asset_hashes_with_cache(dir, Some(&poisoned_stats), false);
    assert_eq!(
        hashes_cached.get(rel).map(String::as_str),
        Some("cached_sentinel"),
        "unchanged aged file must reuse stat cache without re-reading"
    );

    let (hashes_forced, _) =
        compute_workspace_asset_hashes_with_cache(dir, Some(&poisoned_stats), true);
    assert_eq!(
        hashes_forced.get(rel).map(String::as_str),
        Some(real_hash.as_str()),
        "force_rehash must bypass stat cache"
    );
}

#[test]
fn modern_receipt_uuid_is_never_used_in_place_of_a_missing_resource_id() {
    let receipt = json!({"receipt":{"id":"receipt-only","items":[
        {"key":"prompt","id":"preset","revision":2}
    ]}});
    assert!(import_report::registered_target(&receipt, Some("persona")).is_err());
    assert_eq!(
        import_report::registered_target(&receipt, None).unwrap(),
        ("preset".into(), 2)
    );
}

#[test]
fn persona_probe_is_advisory_and_retry_never_reimports_the_card() {
    let native = json!({
        "id":"p1", "revision":1, "kind":"persona", "format":"native-persona-v1"
    });
    let risu = json!({
        "id":"p1", "revision":1, "kind":"persona", "package":{"nativeRisu":{"card":{}}}
    });
    for (status, probe, expected, retry) in [
        (200, native.clone(), PersonaSync::Native, native.clone()),
        (
            503,
            json!({"message":"temporary"}),
            PersonaSync::Unknown,
            native,
        ),
        (
            200,
            json!({"id":"other", "revision":1, "kind":"persona",
            "format":"native-persona-v1"}),
            PersonaSync::Unknown,
            risu.clone(),
        ),
        (
            200,
            json!({"id":"p1", "revision":1, "kind":"persona"}),
            PersonaSync::Unknown,
            risu,
        ),
    ] {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().to_owned();
        init_workspace(&ws, ArtifactKind::Charx, "Synthetic").unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let request = UimoriPushRequest {
            base_url: format!("http://{}", server.server_addr()),
            content_kind: Some("persona".into()),
            ..Default::default()
        };
        let can_sync = retry.get("package").is_some();
        let handle = thread::spawn(move || {
            let respond = |method: &str, path: &str, code: u16, reply: Value| {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert_eq!((req.method().as_str(), req.url()), (method, path));
                let mut body = Vec::new();
                req.as_reader().read_to_end(&mut body).unwrap();
                if path.ends_with("/apply") {
                    let payload: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(payload["allowPartial"], true);
                    assert_eq!(payload["createChat"], false);
                }
                if path.ends_with("/p1") {
                    let link = get_uimori_link(&ws).expect("persist the ID before the probe");
                    assert_eq!(link.target_id, "p1");
                }
                req.respond(
                    tiny_http::Response::from_string(reply.to_string()).with_status_code(code),
                )
                .unwrap();
            };
            respond("GET", "/api/session", 200, json!({}));
            respond("POST", "/api/uploads", 200, json!({"uploadId":"u1"}));
            respond(
                "POST",
                "/api/risu-imports/prepare",
                200,
                json!({
                    "format":"charx", "digest":"digest", "findings":[]
                }),
            );
            respond(
                "POST",
                "/api/risu-imports/apply",
                200,
                json!({
                    "receipt":{"id":"receipt", "created":true, "items":[
                        {"key":"other", "id":"other"}, {"key":"persona","id":"p1","revision":1}
                    ]}
                }),
            );
            respond("GET", "/api/resources/content/p1", status, probe);
            respond("GET", "/api/session", 200, json!({}));
            respond("GET", "/api/resources/content/p1", 200, retry);
            if can_sync {
                respond(
                    "POST",
                    "/api/resources/save",
                    200,
                    json!({"saved":{"id":"p1","revision":2}}),
                );
            }
        });
        let result = push_to_uimori(stage.path(), &request).unwrap();
        assert!(result.created && !result.synced_in_place);
        assert_eq!(result.target_id, "p1");
        assert_eq!(result.persona_sync, Some(expected));
        assert_eq!(
            get_uimori_link(stage.path()).unwrap().persona_sync,
            Some(expected)
        );
        assert!(result.warnings[0].contains("원본 공방"));
        assert!(result.unsupported_findings.is_empty());
        if expected == PersonaSync::Native {
            assert!(result.warnings[0].contains(".charx"));
            assert!(result.warnings[0].contains("native-persona-v1"));
        }
        let second = push_to_uimori(stage.path(), &request);
        handle.join().unwrap();
        let link = get_uimori_link(stage.path()).unwrap();
        assert_eq!(link.target_id, "p1");
        if can_sync {
            assert!(second.unwrap().synced_in_place);
            assert_eq!(link.persona_sync, Some(PersonaSync::Risu));
            assert_eq!(link.last_revision, Some(2));
        } else {
            assert!(second
                .unwrap_err()
                .to_string()
                .contains("native-persona-v1"));
            assert_eq!(link.persona_sync, Some(PersonaSync::Native));
            assert_eq!(link.last_revision, Some(1));
        }
    }
}

#[test]
fn pushes_persona_charx_and_preserves_unmanaged_server_extensions_on_module_and_persona() {
    let stage = tempfile::tempdir().unwrap();
    let persona_dir = stage.path().join("persona_ws");
    init_workspace(&persona_dir, ArtifactKind::Charx, "Seo Yuhan").unwrap();

    let mod_dir = stage.path().join("mod_ws");
    init_workspace(&mod_dir, ArtifactKind::Risum, "CompanionMod").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    save_uimori_link(
        &mod_dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "mod_99".into(),
            title: "CompanionMod".into(),
            last_revision: Some(1),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let handle = thread::spawn(move || {
        for _ in 0..8 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock server timed out");
            let url = req.url().to_string();
            let mut body_bytes = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body_bytes);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("POST", "/api/uploads") => tiny_http::Response::from_string(
                    r#"{"uploadId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","bytes":100,"sha256":"abc"}"#,
                ),
                ("POST", "/api/risu-imports/prepare") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(parsed["kind"], "persona");
                    tiny_http::Response::from_string(
                        r#"{"preparedId":"p_1","digest":"deadbeef","title":"Seo Yuhan","findings":[{"level":"warning","code":"lore-not-activated"}]}"#,
                    )
                }
                ("POST", "/api/risu-imports/apply") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(parsed["kind"], "persona");
                    assert_eq!(parsed["createChat"], false);
                    tiny_http::Response::from_string(
                        r#"{"receipt":{"id":"rcpt_p","created":true,"items":[{"key":"persona","id":"per_1"}]}}"#,
                    )
                }
                ("GET", "/api/resources/content/per_1") => tiny_http::Response::from_string(
                    r#"{"id":"per_1","kind":"persona","revision":1,"package":{"nativeRisu":{"card":{"description":"{{getvar::x}}"}}}}"#,
                ),
                ("GET", "/api/resources/content/mod_99") => tiny_http::Response::from_string(
                    r#"{"id":"mod_99","revision":1,"kind":"module","title":"CompanionMod","description":"","text":"","loading":"discoverable","relatedIds":[],"package":{"version":2,"nativeRisu":{"version":1,"card":{},"module":{"name":"CompanionMod","assets":[],"extensions":{"uimori":{"translationGuide":{"instructions":"서버 전용 가이드","terms":[]}}}},"assets":[],"sourceHash":"old"}}}"#,
                ),
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(parsed["model"]["kind"], "module");
                    assert_eq!(
                        parsed.pointer("/model/package/nativeRisu/module/extensions/uimori/translationGuide/instructions"),
                        Some(&json!("서버 전용 가이드")),
                        "unmanaged server translationGuide must be preserved on in-place module sync"
                    );
                    tiny_http::Response::from_string(
                        r#"{"saved":{"id":"mod_99","revision":2},"created":false}"#,
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    let persona_res = push_to_uimori(
        &persona_dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: true,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: Some("persona".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(persona_res.target_id, "per_1");
    assert_eq!(persona_res.persona_sync, Some(PersonaSync::Risu));
    assert!(persona_res.warnings.is_empty());
    assert_eq!(get_uimori_link(&persona_dir).unwrap().persona_sync, Some(PersonaSync::Risu));
    assert_eq!(
        get_uimori_link(&persona_dir).unwrap().content_kind.as_deref(),
        Some("persona")
    );

    let mod_res = push_to_uimori(
        &mod_dir,
        &UimoriPushRequest {
            base_url,
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    handle.join().unwrap();
    assert!(mod_res.synced_in_place);
    assert_eq!(mod_res.revision, Some(2));
}

#[test]
fn in_place_sync_preserves_server_uimori_extensions_null_module_and_pull_records_persona_kind() {
    let stage = tempfile::tempdir().unwrap();
    let ws_dir = stage.path().join("persona_sync");
    init_workspace(&ws_dir, ArtifactKind::Charx, "Seo Yuhan").unwrap();

    let pulled_dir = stage.path().join("pulled_persona");
    let (_, _, charx_bytes) = pack_to_bytes(&ws_dir).unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    save_uimori_link(
        &ws_dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "persona_7".into(),
            title: "Seo Yuhan".into(),
            last_revision: Some(2),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let handle = thread::spawn(move || {
        for _ in 0..5 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock server timed out");
            let url = req.url().to_string();
            let mut body_bytes = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body_bytes);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/resources/content/persona_7") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"persona_7","revision":2,"kind":"persona","title":"Seo Yuhan","description":"","text":"","loading":"pinned","relatedIds":[],"package":{"version":2,"nativeRisu":{"version":1,"card":{"name":"Seo Yuhan","extensions":{"uimori":{"illustrationProfiles":[{"id":"seo-yuhan","name":"Seo Yuhan","appearance":"old","referenceImageId":"srv-img-1","referenceCrop":{"x":0.1,"y":0.2,"w":0.5,"h":0.5},"outfits":[{"id":"suit","label":"Suit","prompt":"old","referenceImageId":"srv-outfit-1","referenceCrop":{"x":0.0,"y":0.0,"w":1.0,"h":1.0}}]}]}}},"module":null,"assets":[],"sourceHash":"old"}}}"#,
                    )
                }
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(parsed["model"]["kind"], "persona");
                    assert_eq!(
                        parsed.pointer("/model/package/nativeRisu/module"),
                        Some(&Value::Null),
                        "pure-card persona must keep nativeRisu.module as null"
                    );
                    let prof = parsed
                        .pointer("/model/package/nativeRisu/card/extensions/uimori/illustrationProfiles/0")
                        .expect("preserved server profile");
                    assert_eq!(prof["referenceImageId"], "srv-img-1");
                    assert_eq!(prof["referenceCrop"]["x"], 0.1);
                    assert_eq!(prof["outfits"][0]["referenceImageId"], "srv-outfit-1");
                    assert_eq!(prof["outfits"][0]["referenceCrop"]["w"], 1.0);
                    tiny_http::Response::from_string(
                        r#"{"saved":{"id":"persona_7","revision":3},"created":false}"#,
                    )
                }
                ("GET", "/api/content/persona_7/risu-export") => {
                    tiny_http::Response::from_data(charx_bytes.clone())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"3"[..])
                                .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"X-Uimori-Content-Kind"[..],
                                &b"persona"[..],
                            )
                            .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Content-Disposition"[..],
                                &b"attachment; filename=\"uimori.charx\""[..],
                            )
                            .unwrap(),
                        )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    let sync_res = push_to_uimori(
        &ws_dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(sync_res.synced_in_place);
    assert_eq!(sync_res.revision, Some(3));

    pull_from_uimori(
        &UimoriPullRequest {
            base_url,
            access_token: None,
            resource_kind: "content".into(),
            target_id: "persona_7".into(),
        },
        &pulled_dir,
    )
    .unwrap();
    handle.join().unwrap();

    let pulled_link = get_uimori_link(&pulled_dir).expect("pulled uimori link");
    assert_eq!(pulled_link.content_kind.as_deref(), Some("persona"));
}

#[test]
fn keep_remote_assets_preserves_server_images_and_blocks_accidental_empty_wipe() {
    let stage = tempfile::tempdir().unwrap();
    let bot_dir = stage.path().join("bot_ws");
    init_workspace(&bot_dir, ArtifactKind::Charx, "NoLocalAssetsBot").unwrap();
    let mut doc = load_workspace(&bot_dir).unwrap();
    doc.first_message = "Patched on Linux without assets!".into();
    save_workspace(&bot_dir, &doc).unwrap();

    let mod_dir = stage.path().join("mod_ws");
    init_workspace(&mod_dir, ArtifactKind::Risum, "NoLocalAssetsMod").unwrap();
    let mut mdoc = load_workspace(&mod_dir).unwrap();
    mdoc.description = "Updated module text!".into();
    save_workspace(&mod_dir, &mdoc).unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let prior_hashes = BTreeMap::from([(
        "assets/icon/main.webp".to_string(),
        "deadbeef".repeat(8),
    )]);
    save_uimori_link(
        &bot_dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "bot_keep_1".into(),
            title: "NoLocalAssetsBot".into(),
            last_revision: Some(4),
            asset_hashes: prior_hashes.clone(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();
    save_uimori_link(
        &mod_dir,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "mod_keep_1".into(),
            title: "NoLocalAssetsMod".into(),
            last_revision: Some(2),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let remote_hash = "a".repeat(64);
    let remote_hash_c = remote_hash.clone();
    let handle = thread::spawn(move || {
        let bot_remote = json!({
            "id": "bot_keep_1",
            "revision": 4,
            "kind": "bot",
            "title": "NoLocalAssetsBot",
            "description": "",
            "text": "",
            "loading": "discoverable",
            "relatedIds": [],
            "package": {
                "version": 2,
                "images": [{
                    "id": "image-0",
                    "title": "main",
                    "description": "",
                    "blobHash": remote_hash_c,
                    "mime": "image/webp",
                    "allowedUse": "profile"
                }],
                "portraitImageId": "image-0",
                "nativeRisu": {
                    "version": 1,
                    "card": {
                        "name": "NoLocalAssetsBot",
                        "assets": [{
                            "type": "icon",
                            "uri": "embeded://assets/icon/main.webp",
                            "name": "main",
                            "ext": "webp"
                        }]
                    },
                    "module": { "assets": [["bgm", "embeded://__risu_module__/0.webp", "webp"]] },
                    "assets": [{
                        "name": "main",
                        "uri": "embeded://assets/icon/main.webp",
                        "imageId": "image-0"
                    }],
                    "sourceHash": "0".repeat(64)
                }
            }
        });
        let mod_remote = json!({
            "id": "mod_keep_1",
            "revision": 2,
            "kind": "module",
            "title": "NoLocalAssetsMod",
            "description": "",
            "text": "",
            "loading": "discoverable",
            "relatedIds": [],
            "package": {
                "version": 2,
                "images": [{
                    "id": "image-0",
                    "title": "badge",
                    "description": "",
                    "blobHash": remote_hash_c,
                    "mime": "image/webp",
                    "allowedUse": "both"
                }],
                "nativeRisu": {
                    "version": 1,
                    "card": {},
                    "module": {
                        "name": "NoLocalAssetsMod",
                        "assets": [["badge", "embeded://module-assets/image-0.webp", "webp"]]
                    },
                    "assets": [{
                        "name": "badge",
                        "uri": "embeded://module-assets/image-0.webp",
                        "imageId": "image-0"
                    }],
                    "sourceHash": "0".repeat(64)
                }
            }
        });

        // 1) Guarded push without keep_remote_assets: session + get content (2 reqs)
        // 2) Charx push with keep_remote_assets: session + get content + save (3 reqs)
        // 3) Risum push with keep_remote_assets: session + get content + save (3 reqs)
        for _ in 0..8 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock keep_remote_assets server timed out");
            let url = req.url().to_string();
            let mut body = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/resources/content/bot_keep_1") => {
                    tiny_http::Response::from_string(bot_remote.to_string())
                }
                ("GET", "/api/resources/content/mod_keep_1") => {
                    tiny_http::Response::from_string(mod_remote.to_string())
                }
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    if parsed["id"] == "bot_keep_1" {
                        let pkg = &parsed["model"]["package"];
                        assert_eq!(pkg["portraitImageId"], "image-0");
                        assert_eq!(pkg["images"].as_array().unwrap().len(), 1);
                        assert_eq!(pkg["images"][0]["blobHash"], remote_hash_c);
                        assert_eq!(pkg["nativeRisu"]["assets"].as_array().unwrap().len(), 1);
                        assert_eq!(pkg["nativeRisu"]["card"]["assets"].as_array().unwrap().len(), 1);
                        assert_eq!(pkg["nativeRisu"]["module"]["assets"].as_array().unwrap().len(), 1);
                        assert_eq!(
                            pkg["nativeRisu"]["card"]["first_mes"],
                            "Patched on Linux without assets!"
                        );
                        tiny_http::Response::from_string(
                            r#"{"saved":{"id":"bot_keep_1","revision":5},"created":false}"#,
                        )
                    } else {
                        let pkg = &parsed["model"]["package"];
                        assert_eq!(pkg["images"].as_array().unwrap().len(), 1);
                        assert_eq!(pkg["nativeRisu"]["assets"].as_array().unwrap().len(), 1);
                        assert_eq!(pkg["nativeRisu"]["module"]["assets"].as_array().unwrap().len(), 1);
                        assert_eq!(
                            pkg["nativeRisu"]["module"]["description"],
                            "Updated module text!"
                        );
                        tiny_http::Response::from_string(
                            r#"{"saved":{"id":"mod_keep_1","revision":3},"created":false}"#,
                        )
                    }
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    // 1) Without keep_remote_assets, empty local assets + remote assets must fail safely
    let blocked = push_to_uimori(
        &bot_dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(
        blocked.to_string().contains("--keep-remote-assets"),
        "unexpected guard error: {blocked}"
    );
    assert_eq!(get_uimori_link(&bot_dir).unwrap().last_revision, Some(4));

    // 2) With keep_remote_assets, charx updates in place and keeps remote images & link hashes
    let bot_res = push_to_uimori(
        &bot_dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: true,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(bot_res.synced_in_place);
    assert_eq!(bot_res.revision, Some(5));
    let updated_link = get_uimori_link(&bot_dir).unwrap();
    assert_eq!(updated_link.last_revision, Some(5));
    assert_eq!(updated_link.asset_hashes, prior_hashes);

    // 3) With keep_remote_assets, risum module updates in place and keeps remote assets
    let mod_res = push_to_uimori(
        &mod_dir,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: true,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(mod_res.synced_in_place);
    assert_eq!(mod_res.revision, Some(3));

    handle.join().unwrap();

    // 4) Rejects keep_remote_assets for create_new or unlinked workspace
    let unlinked_dir = stage.path().join("unlinked_ws");
    init_workspace(&unlinked_dir, ArtifactKind::Charx, "Unlinked").unwrap();
    let req_keep = UimoriPushRequest {
        base_url,
        access_token: None,
        create_chat: false,
        force_rehash: false,
        keep_remote_assets: true,
        content_kind: None,
        ..Default::default()
    };
    assert!(push_to_uimori_as_new(&bot_dir, &req_keep).is_err());
    assert!(push_to_uimori(&unlinked_dir, &req_keep).is_err());
}

#[test]
fn list_uimori_library_excludes_native_works_and_native_presets() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock library filter server timed out");
            let resp = match req.url() {
                "/api/session" => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                "/api/library?view=summary" => tiny_http::Response::from_string(
                    json!({
                        "contents": [
                            {"id": "bot_risu", "revision": 3, "kind": "bot", "title": "RisuBot", "hasPackage": true},
                            {"id": "mod_risu", "revision": 2, "kind": "module", "title": "RisuMod", "hasPackage": true},
                            {"id": "work_native_clean", "revision": 1, "kind": "bot", "format": "native-work-v1", "title": "NativeWork"},
                            {"id": "work_native_with_pkg", "revision": 1, "kind": "bot", "format": "native-work-v1", "title": "NativeWorkPkg", "hasPackage": true},
                            {"id": "persona_native", "revision": 1, "kind": "persona", "format": "native-persona-v1", "title": "NativePersona", "hasPackage": true},
                            {"id": "module_native", "revision": 1, "kind": "module", "format": "native-module-v1", "title": "NativeModule", "hasPackage": true},
                            {"id": "plain_no_pkg", "revision": 1, "kind": "bot", "title": "PlainDoc", "hasPackage": false}
                        ],
                        "promptPresets": [
                            {"id": "pr_risu", "revision": 4, "title": "Pheme Risu", "role": "main", "programKind": "risu"},
                            {"id": "pr_legacy", "revision": 1, "title": "Legacy Preset", "role": "translation"},
                            {"id": "pr_native_summary", "revision": 2, "title": "Pheme Native", "role": "main", "programKind": "native-semantic"},
                            {"id": "pr_native_full", "revision": 2, "title": "Native Full", "role": "main", "program": {"kind": "native-semantic", "version": 1}},
                            {"id": "pr_native_trans", "revision": 2, "title": "Hermeneia Native", "role": "translation", "programKind": "native-translation-v1"},
                            {"id": "pr_unknown", "revision": 1, "title": "Future Preset", "role": "main", "programKind": "future-v2"}
                        ]
                    })
                    .to_string(),
                ),
                other => panic!("Unexpected request: {other}"),
            };
            let _ = req.respond(resp);
        }
    });

    let list = list_uimori_library(&base_url, None).unwrap();
    handle.join().unwrap();

    let summary: Vec<(&str, &str, ArtifactKind)> = list
        .iter()
        .map(|item| (item.id.as_str(), item.resource_kind.as_str(), item.artifact_kind))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("bot_risu", "content", ArtifactKind::Charx),
            ("mod_risu", "content", ArtifactKind::Risum),
            ("pr_risu", "prompt-preset", ArtifactKind::Risup),
            ("pr_legacy", "prompt-preset", ArtifactKind::Risup),
        ]
    );
}

#[test]
fn explicit_pull_and_sync_reject_native_work_and_native_preset_without_create_new_hint() {
    let stage = tempfile::tempdir().unwrap();
    let charx_ws = stage.path().join("charx_ws");
    let risup_ws = stage.path().join("risup_ws");
    init_workspace(&charx_ws, ArtifactKind::Charx, "LinkedBot").unwrap();
    init_workspace(&risup_ws, ArtifactKind::Risup, "LinkedPreset").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    save_uimori_link(
        &charx_ws,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "work_native_1".into(),
            title: "LinkedBot".into(),
            last_revision: Some(1),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();
    save_uimori_link(
        &risup_ws,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "prompt-preset".into(),
            target_id: "preset_native_2".into(),
            title: "LinkedPreset".into(),
            last_revision: Some(1),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let handle = thread::spawn(move || {
        for _ in 0..16 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock native guard server timed out");
            let resp = match (req.method().as_str(), req.url()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/content/work_native_1/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                    )
                    .with_status_code(409)
                }
                ("GET", "/api/resources/content/work_native_1") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"work_native_1","revision":9,"kind":"bot","format":"native-work-v1","title":"Native Work","description":"","work":{}}"#,
                    )
                }
                ("GET", "/api/prompt-presets/preset_native_1/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"NATIVE_PRESET_RISUP_UNSUPPORTED"}"#,
                    )
                    .with_status_code(400)
                }
                ("GET", "/api/resources/prompt-preset/preset_native_1") => {
                    tiny_http::Response::from_string(r#"{"code":"NOT_FOUND"}"#)
                        .with_status_code(404)
                }
                ("GET", "/api/prompt-presets/preset_native_2/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                    )
                    .with_status_code(409)
                }
                ("GET", "/api/resources/prompt-preset/preset_native_2") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"preset_native_2","revision":4,"title":"Pheme Native","role":"main","program":{"kind":"native-semantic","version":1}}"#,
                    )
                }
                ("GET", "/api/content/bot_broken/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                    )
                    .with_status_code(409)
                }
                ("GET", "/api/resources/content/bot_broken") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"bot_broken","revision":1,"kind":"module","title":"BrokenMod","package":{}}"#,
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    // 1) Pull native-work-v1 content -> clear Korean native-work error, no --create-new
    let pull_work_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "content".into(),
            target_id: "work_native_1".into(),
        },
        &stage.path().join("pull_work"),
    )
    .unwrap_err()
    .to_string();
    assert!(pull_work_err.contains("네이티브 작품"), "{pull_work_err}");
    assert!(pull_work_err.contains("native-work-v1"), "{pull_work_err}");
    assert!(pull_work_err.contains("Uimori 스튜디오"), "{pull_work_err}");
    assert!(pull_work_err.contains("resource_patch"), "{pull_work_err}");
    assert!(!pull_work_err.contains("--create-new"), "{pull_work_err}");

    // 2) Pull native-semantic preset (direct 400 code) -> clear Korean native-preset error
    let pull_preset_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "prompt-preset".into(),
            target_id: "preset_native_1".into(),
        },
        &stage.path().join("pull_preset_1"),
    )
    .unwrap_err()
    .to_string();
    assert!(pull_preset_err.contains("네이티브 창작 프리셋"), "{pull_preset_err}");
    assert!(pull_preset_err.contains("native-semantic"), "{pull_preset_err}");
    assert!(pull_preset_err.contains("Uimori 스튜디오"), "{pull_preset_err}");
    assert!(pull_preset_err.contains("resource_patch"), "{pull_preset_err}");
    assert!(!pull_preset_err.contains("--create-new"), "{pull_preset_err}");

    // 3) Pull native-semantic preset (fallback metadata probe on 409)
    let pull_preset_probe_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "prompt-preset".into(),
            target_id: "preset_native_2".into(),
        },
        &stage.path().join("pull_preset_2"),
    )
    .unwrap_err()
    .to_string();
    assert!(
        pull_preset_probe_err.contains("네이티브 창작 프리셋"),
        "{pull_preset_probe_err}"
    );
    assert!(
        !pull_preset_probe_err.contains("--create-new"),
        "{pull_preset_probe_err}"
    );

    // 4) Non-native broken Risu module still surfaces original HTTP 409 error
    let pull_broken_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "content".into(),
            target_id: "bot_broken".into(),
        },
        &stage.path().join("pull_broken"),
    )
    .unwrap_err()
    .to_string();
    assert!(pull_broken_err.contains("409"), "{pull_broken_err}");
    assert!(
        pull_broken_err.contains("RISU_EXPORT_MODULE_UNSUPPORTED"),
        "{pull_broken_err}"
    );
    assert!(!pull_broken_err.contains("네이티브 작품"), "{pull_broken_err}");

    // 5) In-place sync against native-work-v1 -> clear Korean error without --create-new
    let sync_work_err = push_to_uimori(
        &charx_ws,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(sync_work_err.contains("네이티브 작품"), "{sync_work_err}");
    assert!(sync_work_err.contains("native-work-v1"), "{sync_work_err}");
    assert!(sync_work_err.contains("Uimori 스튜디오"), "{sync_work_err}");
    assert!(sync_work_err.contains("resource_patch"), "{sync_work_err}");
    assert!(!sync_work_err.contains("--create-new"), "{sync_work_err}");

    // 6) In-place sync against native-semantic preset -> clear Korean error without --create-new
    let sync_preset_err = push_to_uimori(
        &risup_ws,
        &UimoriPushRequest {
            base_url,
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: false,
            content_kind: None,
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(sync_preset_err.contains("네이티브 창작 프리셋"), "{sync_preset_err}");
    assert!(sync_preset_err.contains("native-semantic"), "{sync_preset_err}");
    assert!(sync_preset_err.contains("Uimori 스튜디오"), "{sync_preset_err}");
    assert!(sync_preset_err.contains("resource_patch"), "{sync_preset_err}");
    assert!(!sync_preset_err.contains("--create-new"), "{sync_preset_err}");

    handle.join().unwrap();
}

#[test]
fn explicit_pull_and_sync_reject_native_persona_module_and_translation_formats() {
    let stage = tempfile::tempdir().unwrap();
    let ws = stage.path().join("linked_mod");
    let preset_ws = stage.path().join("linked_preset");
    init_workspace(&ws, ArtifactKind::Risum, "LinkedMod").unwrap();
    init_workspace(&preset_ws, ArtifactKind::Risup, "LinkedTransPreset").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..13 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock native persona/module/translation guard server timed out");
            let resp = match (req.method().as_str(), req.url()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/content/persona_native_1/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                    )
                    .with_status_code(409)
                }
                ("GET", "/api/resources/content/persona_native_1") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"persona_native_1","revision":2,"kind":"persona","format":"native-persona-v1","title":"Native Persona","persona":{}}"#,
                    )
                }
                ("GET", "/api/content/module_native_1/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                    )
                    .with_status_code(409)
                }
                ("GET", "/api/resources/content/module_native_1") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"module_native_1","revision":3,"kind":"module","format":"native-module-v1","title":"Native Module","module":{}}"#,
                    )
                }
                ("GET", "/api/prompt-presets/preset_trans_1/risu-export") => {
                    tiny_http::Response::from_string(
                        r#"{"code":"NATIVE_PRESET_RISUP_UNSUPPORTED"}"#,
                    )
                    .with_status_code(400)
                }
                ("GET", "/api/resources/prompt-preset/preset_trans_1") => {
                    tiny_http::Response::from_string(
                        r#"{"id":"preset_trans_1","revision":2,"title":"Hermeneia Native","role":"translation","program":{"kind":"native-translation-v1","version":1}}"#,
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    let pull_persona_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "content".into(),
            target_id: "persona_native_1".into(),
        },
        &stage.path().join("pull_persona"),
    )
    .unwrap_err()
    .to_string();
    assert!(pull_persona_err.contains("네이티브 페르소나"), "{pull_persona_err}");
    assert!(pull_persona_err.contains("native-persona-v1"), "{pull_persona_err}");

    let pull_module_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "content".into(),
            target_id: "module_native_1".into(),
        },
        &stage.path().join("pull_module"),
    )
    .unwrap_err()
    .to_string();
    assert!(pull_module_err.contains("네이티브 모듈"), "{pull_module_err}");
    assert!(pull_module_err.contains("native-module-v1"), "{pull_module_err}");

    let sync_module_err = push_to_uimori(
        &ws,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            access_token: None,
            create_chat: false,
            target_id: Some("module_native_1".into()),
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(sync_module_err.contains("네이티브 모듈"), "{sync_module_err}");
    assert!(sync_module_err.contains("native-module-v1"), "{sync_module_err}");

    let pull_trans_err = pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "prompt-preset".into(),
            target_id: "preset_trans_1".into(),
        },
        &stage.path().join("pull_trans"),
    )
    .unwrap_err()
    .to_string();
    assert!(pull_trans_err.contains("네이티브 번역 프리셋"), "{pull_trans_err}");
    assert!(pull_trans_err.contains("native-translation-v1"), "{pull_trans_err}");

    let sync_trans_err = push_to_uimori(
        &preset_ws,
        &UimoriPushRequest {
            base_url,
            access_token: None,
            create_chat: false,
            target_id: Some("preset_trans_1".into()),
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(sync_trans_err.contains("네이티브 번역 프리셋"), "{sync_trans_err}");
    assert!(sync_trans_err.contains("native-translation-v1"), "{sync_trans_err}");

    handle.join().unwrap();
}

#[test]
fn frictionless_sync_updates_ahead_remote_while_honoring_explicit_cas_target_id_empty_wipe_and_dry_run(
) {
    let stage = tempfile::tempdir().unwrap();
    let linked_ws = stage.path().join("linked_ws");
    init_workspace(&linked_ws, ArtifactKind::Charx, "FrictionlessBot").unwrap();
    let mut doc = load_workspace(&linked_ws).unwrap();
    doc.first_message = "Agent frictionless update".into();
    save_workspace(&linked_ws, &doc).unwrap();

    let unlinked_ws = stage.path().join("unlinked_ws");
    init_workspace(&unlinked_ws, ArtifactKind::Charx, "RelinkedBot").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    save_uimori_link(
        &linked_ws,
        &UimoriLinkState {
            persona_sync: None,
            base_url: base_url.clone(),
            content_kind: None,
                resource_kind: "content".into(),
            target_id: "bot_v062".into(),
            title: "FrictionlessBot".into(),
            last_revision: Some(3),
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        },
    )
    .unwrap();

    let remote_hash = "b".repeat(64);
    let handle = thread::spawn(move || {
        let mut current_rev = 7i64;
        let mut has_remote_asset = true;
        for _ in 0..10 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock v062 server timed out");
            let url = req.url().to_string();
            let mut body = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body);

            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/resources/content/bot_v062") => {
                    let images = if has_remote_asset {
                        json!([{
                            "id": "image-0",
                            "title": "main",
                            "description": "",
                            "blobHash": remote_hash,
                            "mime": "image/webp",
                            "allowedUse": "profile"
                        }])
                    } else {
                        json!([])
                    };
                    let assets = if has_remote_asset {
                        json!([{
                            "name": "main",
                            "uri": "embeded://assets/icon/main.webp",
                            "imageId": "image-0"
                        }])
                    } else {
                        json!([])
                    };
                    let payload = json!({
                        "id": "bot_v062",
                        "revision": current_rev,
                        "kind": "bot",
                        "title": "FrictionlessBot",
                        "description": "",
                        "text": "",
                        "loading": "pinned",
                        "relatedIds": ["mod_1"],
                        "package": {
                            "version": 2,
                            "images": images,
                            "portraitImageId": if has_remote_asset { json!("image-0") } else { Value::Null },
                            "nativeRisu": {
                                "version": 1,
                                "card": { "name": "FrictionlessBot", "assets": [] },
                                "module": { "assets": [["bgm", "embeded://__risu_module__/0.webp", "webp"]] },
                                "assets": assets,
                                "sourceHash": "0".repeat(64)
                            }
                        }
                    });
                    tiny_http::Response::from_string(payload.to_string())
                }
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(parsed["id"], "bot_v062");
                    assert_eq!(parsed["expectedRevision"], current_rev);
                    assert_eq!(parsed["model"]["loading"], "pinned");
                    assert_eq!(parsed["model"]["relatedIds"], json!(["mod_1"]));
                    let pkg = &parsed["model"]["package"];
                    if current_rev == 8 {
                        assert_eq!(pkg["images"].as_array().unwrap().len(), 0);
                        assert!(pkg.get("portraitImageId").is_none());
                        assert_eq!(pkg["nativeRisu"]["assets"].as_array().unwrap().len(), 0);
                        assert_eq!(pkg["nativeRisu"]["module"]["assets"].as_array().unwrap().len(), 0);
                        has_remote_asset = false;
                    }
                    current_rev += 1;
                    tiny_http::Response::from_string(
                        json!({
                            "saved": { "id": "bot_v062", "revision": current_rev },
                            "created": false
                        })
                        .to_string(),
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
        (current_rev, has_remote_asset)
    });

    let preview = preview_push_to_uimori(
        &linked_ws,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            keep_remote_assets: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["mode"], "in_place");
    assert_eq!(preview["remote_revision"], 7);
    assert_eq!(get_uimori_link(&linked_ws).unwrap().last_revision, Some(3));

    let synced = push_to_uimori(
        &linked_ws,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            create_chat: false,
            keep_remote_assets: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(synced.synced_in_place);
    assert_eq!(synced.revision, Some(8));
    assert_eq!(get_uimori_link(&linked_ws).unwrap().last_revision, Some(8));

    let stale_err = push_to_uimori(
        &linked_ws,
        &UimoriPushRequest {
            base_url: base_url.clone(),
            create_chat: false,
            keep_remote_assets: true,
            expected_revision: Some(3),
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(stale_err.contains("r3, 서재 r8"), "{stale_err}");

    let wiped = push_to_uimori(
        &unlinked_ws,
        &UimoriPushRequest {
            base_url,
            create_chat: false,
            allow_empty_assets: true,
            target_id: Some("bot_v062".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(wiped.synced_in_place);
    assert_eq!(wiped.revision, Some(9));
    let new_link = get_uimori_link(&unlinked_ws).unwrap();
    assert_eq!(new_link.target_id, "bot_v062");
    assert_eq!(new_link.last_revision, Some(9));

    let (final_rev, has_remote_asset) = handle.join().unwrap();
    assert_eq!(final_rev, 9);
    assert!(!has_remote_asset);
}

#[test]
fn audit_all_uimori_skips_native_items_and_explicit_audit_reports_native_error() {
    let src_stage = tempfile::tempdir().unwrap();
    init_workspace(src_stage.path(), ArtifactKind::Charx, "AuditRisuBot").unwrap();
    let (_, _, charx_bytes) = pack_to_bytes(src_stage.path()).unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..7 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock audit server timed out");
            let resp = match req.url() {
                "/api/session" => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                "/api/library?view=summary" => tiny_http::Response::from_string(
                    json!({
                        "contents": [
                            {"id": "bot_ok", "revision": 1, "kind": "bot", "title": "AuditRisuBot", "hasPackage": true},
                            {"id": "work_native", "revision": 1, "kind": "bot", "format": "native-work-v1", "title": "SkipNativeWork"}
                        ],
                        "promptPresets": [
                            {"id": "preset_native", "revision": 1, "title": "SkipNativePreset", "role": "main", "programKind": "native-semantic"}
                        ]
                    })
                    .to_string(),
                ),
                "/api/content/bot_ok/risu-export" => {
                    tiny_http::Response::from_data(charx_bytes.clone())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"1"[..])
                                .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Content-Disposition"[..],
                                &b"attachment; filename=\"uimori.charx\""[..],
                            )
                            .unwrap(),
                        )
                }
                "/api/content/work_native/risu-export" => {
                    tiny_http::Response::from_string(
                        r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                    )
                    .with_status_code(409)
                }
                "/api/resources/content/work_native" => tiny_http::Response::from_string(
                    r#"{"id":"work_native","revision":1,"kind":"bot","format":"native-work-v1","title":"SkipNativeWork","description":"","work":{}}"#,
                ),
                other => panic!("Unexpected audit request (native item leaked?): {other}"),
            };
            let _ = req.respond(resp);
        }
    });

    let bulk = crate::ops::execute_diagnose_op_with_auth(
        crate::ops::DiagnoseOpRequest {
            action: "audit".into(),
            all_uimori: true,
            base_url: Some(base_url.clone()),
            ..Default::default()
        },
        |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
    )
    .unwrap();
    assert_eq!(bulk["total"], 1);
    assert_eq!(bulk["passed"], 1);
    assert_eq!(bulk["failed"], 0);

    let single_err = crate::ops::execute_diagnose_op_with_auth(
        crate::ops::DiagnoseOpRequest {
            action: "audit".into(),
            uimori_id: Some("work_native".into()),
            resource_kind: Some("content".into()),
            base_url: Some(base_url),
            ..Default::default()
        },
        |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
    )
    .unwrap_err();
    assert!(single_err.contains("네이티브 작품"), "{single_err}");
    assert!(!single_err.contains("--create-new"), "{single_err}");

    handle.join().unwrap();
}

#[test]
fn pull_auto_detects_prompt_preset_on_404_and_uimori_list_filters_by_query_and_kind() {
    let src_stage = tempfile::tempdir().unwrap();
    init_workspace(src_stage.path(), ArtifactKind::Risup, "AutoPreset").unwrap();
    let (_, _, risup_bytes) = pack_to_bytes(src_stage.path()).unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..8 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock auto-detect server timed out");
            let resp = match req.url() {
                "/api/session" => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                "/api/library?view=summary" => tiny_http::Response::from_string(
                    json!({
                        "contents": [
                            {"id": "bot_alpha", "revision": 1, "kind": "bot", "title": "Dragon Knight", "hasPackage": true},
                            {"id": "mod_beta", "revision": 2, "kind": "module", "title": "UI Pack", "hasPackage": true}
                        ],
                        "promptPresets": [
                            {"id": "preset_42", "revision": 3, "title": "AutoPreset", "role": "main", "programKind": "risu"}
                        ]
                    })
                    .to_string(),
                ),
                "/api/content/preset_42/risu-export" => {
                    tiny_http::Response::from_string(r#"{"error":"not found"}"#)
                        .with_status_code(404)
                }
                "/api/prompt-presets/preset_42/risu-export" => {
                    tiny_http::Response::from_data(risup_bytes.clone())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"3"[..])
                                .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Content-Disposition"[..],
                                &b"attachment; filename=\"auto.risup\""[..],
                            )
                            .unwrap(),
                        )
                }
                other => panic!("Unexpected auto-detect request: {other}"),
            };
            let _ = req.respond(resp);
        }
    });

    let filtered = crate::ops::execute_unpack_op_with_auth(
        crate::ops::UnpackOpRequest {
            action: "uimori_list".into(),
            base_url: Some(base_url.clone()),
            resource_kind: Some("prompt-preset".into()),
            query: Some("autopreset".into()),
            ..Default::default()
        },
        |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
    )
    .unwrap();
    assert_eq!(filtered["total_count"], 3);
    assert_eq!(filtered["count"], 1);
    assert_eq!(filtered["items"][0]["id"], "preset_42");

    let pull_stage = tempfile::tempdir().unwrap();
    let pulled = crate::ops::execute_unpack_op_with_auth(
        crate::ops::UnpackOpRequest {
            action: "uimori_pull".into(),
            target_dir: Some(pull_stage.path().to_string_lossy().to_string()),
            target_id: Some("preset_42".into()),
            resource_kind: None,
            base_url: Some(base_url.clone()),
            ..Default::default()
        },
        |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
    )
    .unwrap();
    assert_eq!(pulled["artifact_kind"], "risup");
    let link = get_uimori_link(pull_stage.path()).unwrap();
    assert_eq!(link.resource_kind, "prompt-preset");
    assert_eq!(link.target_id, "preset_42");

    let audit = crate::ops::execute_diagnose_op_with_auth(
        crate::ops::DiagnoseOpRequest {
            action: "audit".into(),
            target_id: Some("preset_42".into()),
            resource_kind: None,
            base_url: Some(base_url),
            ..Default::default()
        },
        |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
    )
    .unwrap();
    assert_eq!(audit["ok"], true);
    assert_eq!(audit["passed"], 1);

    handle.join().unwrap();
}

#[test]
fn sync_content_surfaces_actionable_errors_for_unsupported_or_rejected_assets() {
    let ws = tempfile::tempdir().unwrap();
    init_workspace(ws.path(), ArtifactKind::Charx, "BadAssetBot").unwrap();
    let bad_dir = ws.path().join("assets").join("other");
    fs::create_dir_all(&bad_dir).unwrap();
    fs::write(bad_dir.join("first.png"), b"\x89PNG\r\n\x1a\nvalid").unwrap();
    fs::write(bad_dir.join("mystery.bin"), b"not-an-image").unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock error server timed out");
            let resp = match req.url() {
                "/api/session" => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                "/api/resources/content/bot_err" => tiny_http::Response::from_string(
                    json!({
                        "id": "bot_err",
                        "revision": 1,
                        "kind": "bot",
                        "title": "BadAssetBot",
                        "description": "",
                        "text": "",
                        "package": {
                            "version": 2,
                            "images": [],
                            "nativeRisu": {
                                "version": 1,
                                "card": { "name": "BadAssetBot", "assets": [] },
                                "assets": []
                            }
                        }
                    })
                    .to_string(),
                ),
                other => panic!("Unexpected request: {other}"),
            };
            let _ = req.respond(resp);
        }
    });

    let err = push_to_uimori(
        ws.path(),
        &UimoriPushRequest {
            base_url,
            target_id: Some("bot_err".into()),
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("assets/other/mystery.bin") && err.contains("PNG·JPEG·WebP·GIF·AVIF"),
        "expected actionable asset error, got: {err}"
    );
    handle.join().unwrap();
}

#[test]
fn uimori_pull_and_in_place_push_preserve_character_onboarding() {
    let charx_bytes = crate::codec_charx::build_charx_bytes(&crate::codec_charx::CharxArchive {
        card: json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "SyncOnboardingBot",
                "description": "Desc",
                "first_mes": "Hello!",
                "extensions": {
                    "risuai": {
                        "onboarding": {
                            "enabled": true,
                            "mode": "form",
                            "title": "초기 설정",
                            "questions": [{
                                "id": "q1",
                                "title": "난이도",
                                "type": "single",
                                "varName": "difficulty",
                                "options": [{ "label": "보통", "value": "normal" }]
                            }],
                            "html": "<button risu-change-var-name=\"difficulty\" risu-change-var-value=\"hard\">Hard</button>",
                            "floatingButton": true,
                            "floatingButtonHTML": "<button>Open</button>",
                            "customVendorKey": "keep-me"
                        }
                    }
                }
            }
        }),
        module_json: None,
        risum_assets: vec![],
        assets: vec![],
        x_meta: Default::default(),
        extra_entries: vec![],
    })
    .unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..5 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock onboarding sync server timed out");
            let url = req.url().to_string();
            let mut body_bytes = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body_bytes);
            let resp = match (req.method().as_str(), url.as_str()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/content/bot_ob/risu-export") => {
                    tiny_http::Response::from_data(charx_bytes.clone())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"4"[..])
                                .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Content-Disposition"[..],
                                &b"attachment; filename=\"sync.charx\""[..],
                            )
                            .unwrap(),
                        )
                }
                ("GET", "/api/resources/content/bot_ob") => tiny_http::Response::from_string(
                    json!({
                        "id": "bot_ob",
                        "revision": 4,
                        "kind": "bot",
                        "title": "SyncOnboardingBot",
                        "description": "",
                        "text": "",
                        "package": {
                            "version": 2,
                            "images": [],
                            "nativeRisu": {
                                "version": 1,
                                "card": { "name": "SyncOnboardingBot", "assets": [] },
                                "assets": []
                            }
                        }
                    })
                    .to_string(),
                ),
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    let ob = parsed
                        .pointer("/model/package/nativeRisu/card/extensions/risuai/onboarding")
                        .expect("pushed onboarding payload");
                    assert_eq!(ob["enabled"], true);
                    assert_eq!(ob["title"], "업데이트된 설정");
                    assert_eq!(ob["questions"][0]["varName"], "difficulty");
                    assert_eq!(ob["floatingButton"], true);
                    assert_eq!(ob["floatingButtonHTML"], "<button>Open</button>");
                    assert_eq!(ob["customVendorKey"], "keep-me");
                    assert_eq!(ob["html"], "<div>Updated Onboarding</div>");
                    tiny_http::Response::from_string(
                        r#"{"saved":{"id":"bot_ob","revision":5},"created":false}"#,
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    let stage = tempfile::tempdir().unwrap();
    let ws_dir = stage.path().join("pulled_ob");
    pull_from_uimori(
        &UimoriPullRequest {
            base_url: base_url.clone(),
            access_token: None,
            resource_kind: "content".into(),
            target_id: "bot_ob".into(),
        },
        &ws_dir,
    )
    .unwrap();

    assert!(ws_dir.join("onboarding/config.yaml").is_file());
    assert!(ws_dir.join("onboarding/index.html").is_file());
    assert!(ws_dir.join("onboarding/floating-button.html").is_file());

    let mut doc = load_workspace(&ws_dir).unwrap();
    let ob = doc.onboarding.as_mut().expect("pulled onboarding");
    ob.title = "업데이트된 설정".into();
    ob.html = "<div>Updated Onboarding</div>".into();
    save_workspace(&ws_dir, &doc).unwrap();

    let pushed = push_to_uimori(
        &ws_dir,
        &UimoriPushRequest {
            base_url,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(pushed.synced_in_place);
    assert_eq!(pushed.revision, Some(5));
    handle.join().unwrap();
}

#[test]
fn in_place_sync_preserves_uimori_v1_linked_modules_and_package_extensions() {
    let stage = tempfile::tempdir().unwrap();
    let dir = stage.path().join("linked_v1_bot");
    init_workspace(&dir, ArtifactKind::Charx, "LinkedV1Bot").unwrap();

    let mut raw = crate::workspace::read_raw_sidecar(&dir);
    raw.module_json = Some(json!({"x-flat-vendor": 17, "extensions":{"uimori":{"local":true}}}));
    crate::workspace::write_raw_sidecar(&dir, &raw).unwrap();
    fs::write(
        dir.join("translation-guide.json"),
        r#"{"instructions":"local guide"}"#,
    )
    .unwrap();

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr().to_ip().unwrap();
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        for _ in 0..3 {
            let mut req = server
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .expect("mock uimori v1 linked modules server timed out");
            let mut body_bytes = Vec::new();
            let _ = req.as_reader().read_to_end(&mut body_bytes);
            let resp = match (req.method().as_str(), req.url()) {
                ("GET", "/api/session") => tiny_http::Response::from_string(
                    r#"{"required":false,"authenticated":true}"#,
                ),
                ("GET", "/api/resources/content/bot_v1_linked") => tiny_http::Response::from_string(
                    json!({
                        "id": "bot_v1_linked",
                        "revision": 7,
                        "kind": "bot",
                        "title": "LinkedV1Bot",
                        "description": "",
                        "text": "",
                        "loading": "discoverable",
                        "relatedIds": [],
                        "package": {
                            "version": 2,
                            "modules": [{"id": "mod_shared_1", "enabled": true}],
                            "translationGuide": {"glossary": [{"source": "A", "target": "가"}]},
                            "appearanceProfiles": [{"id": "ap_1", "name": "Hero"}],
                            "images": [],
                            "nativeRisu": {
                                "version": 1,
                                "card": {
                                    "name": "LinkedV1Bot",
                                    "assets": [],
                                    "extensions": {
                                        "risuai": {"onboarding":{"title":"remote only"}},
                                        "uimori": {"customFlag": true, "translationGuide":{"instructions":"old"}}
                                    }
                                },
                                "module": {"extensions":{"uimori":{"remote":true}}},
                                "assets": [],
                                "sourceHash": "old"
                            }
                        }
                    })
                    .to_string(),
                ),
                ("POST", "/api/resources/save") => {
                    let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                    assert_eq!(
                        parsed.pointer("/model/package/modules/0/id"),
                        Some(&json!("mod_shared_1"))
                    );
                    assert_eq!(
                        parsed.pointer("/model/package/translationGuide/glossary/0/target"),
                        Some(&json!("가"))
                    );
                    assert_eq!(
                        parsed.pointer("/model/package/appearanceProfiles/0/name"),
                        Some(&json!("Hero"))
                    );
                    assert_eq!(
                        parsed.pointer("/model/package/nativeRisu/card/extensions/uimori/customFlag"),
                        Some(&json!(true))
                    );
                    let native = &parsed["model"]["package"]["nativeRisu"];
                    assert_eq!(native["card"]["extensions"]["risuai"]["onboarding"]["title"], "remote only");
                    assert_eq!(
                        native["card"]["extensions"]["uimori"]["translationGuide"]["instructions"],
                        "local guide"
                    );
                    assert_eq!(native["module"]["x-flat-vendor"], 17);
                    assert_eq!(native["module"]["extensions"]["uimori"]["local"], true);
                    assert_eq!(native["module"]["extensions"]["uimori"]["remote"], true);
                    tiny_http::Response::from_string(
                        r#"{"saved":{"id":"bot_v1_linked","revision":8},"created":false}"#,
                    )
                }
                other => panic!("Unexpected request: {other:?}"),
            };
            let _ = req.respond(resp);
        }
    });

    let res = push_to_uimori(
        &dir,
        &UimoriPushRequest {
            base_url,
            target_id: Some("bot_v1_linked".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(res.synced_in_place);
    assert_eq!(res.revision, Some(8));
    handle.join().unwrap();
}
