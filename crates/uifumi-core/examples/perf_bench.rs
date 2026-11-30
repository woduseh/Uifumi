use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    io::Cursor,
    path::Path,
    time::Instant,
};
use uifumi_core::{
    assets::{optimize_assets_webp, optimize_assets_webp_with_options},
    codec_charx::{build_charx_bytes, CharxArchive, CharxAsset},
    codec_risum::build_risum,
    danbooru::{search_tags, validate_tags},
    diagnose::{diagnose_document, diagnose_document_incremental, IncrementalDiagnosisCache},
    doctor::unpack_and_verify_fast,
    simulate::{simulate_document, SimulateRequest},
    uimori::compute_workspace_asset_hashes_with_cache,
    workspace::{load_workspace, pack_from_dir, unpack_to_dir},
};

fn make_deterministic_webp_blob(seed: u32, size: usize) -> Vec<u8> {
    let mut buf = vec![0u8; size];
    buf[0..4].copy_from_slice(b"RIFF");
    let riff_len = (size - 8) as u32;
    buf[4..8].copy_from_slice(&riff_len.to_le_bytes());
    buf[8..16].copy_from_slice(b"WEBPVP8 ");
    let mut x = seed.wrapping_mul(0x9E37_79B9).wrapping_add(1);
    for chunk in buf[16..].chunks_mut(4) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let bytes = x.to_le_bytes();
        let n = chunk.len();
        chunk.copy_from_slice(&bytes[..n]);
    }
    buf
}

fn make_synthetic_png(seed: u32, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let r = ((x.wrapping_mul(3) + y + seed * 17) & 0xFF) as u8;
        let g = ((y.wrapping_mul(5) + (x ^ y) + seed * 31) & 0xFF) as u8;
        let b = (((x + y).wrapping_mul(2) + seed * 47) & 0xFF) as u8;
        image::Rgba([r, g, b, 255])
    });
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

fn build_large_charx(path: &Path, asset_count: usize, asset_size: usize) {
    let mut lorebook = Vec::with_capacity(310);
    for f in 0..10 {
        lorebook.push(json!({
            "key": format!("folder:f{f}"),
            "secondkey": "",
            "comment": format!("카테고리_{f}"),
            "content": "",
            "mode": "folder",
            "insertorder": 100 + f,
            "alwaysActive": false,
            "selective": false,
            "useRegex": false
        }));
    }
    for i in 0..300 {
        let use_regex = i % 15 == 0;
        lorebook.push(json!({
            "id": format!("lore_{i:04}"),
            "key": if use_regex {
                format!(r"\b(keyword_{i}|alias_{i})\b")
            } else {
                format!("keyword_{i}, alias_{i}, city_{}", i % 20)
            },
            "secondkey": if i % 5 == 0 { format!("sub_{i}") } else { String::new() },
            "comment": format!("세계관 항목 {i}"),
            "content": format!(
                "{{{{#when::var::flag_{}}}}}항목 {i} 설명: {{{{getvar::hp}}}} / {{{{user}}}} / {{{{char}}}}\n본문 문단 데이터 {i}.\n{{{{/}}}}",
                i % 10
            ),
            "mode": "normal",
            "folder": format!("folder:f{}", i % 10),
            "insertorder": 100 + (i % 50),
            "alwaysActive": i < 10,
            "selective": i % 5 == 0,
            "useRegex": use_regex,
            "position": "before_char",
            "depth": 2,
            "probability": 100,
            "useProbability": true
        }));
    }

    let mut regex = Vec::with_capacity(50);
    for i in 0..50 {
        let pattern = if i % 10 == 0 {
            format!(r"(?<=HP:)\s*(\d+)_{i}")
        } else {
            format!(r"\[TAG_{i}:([^\]]+)\]")
        };
        regex.push(json!({
            "comment": format!("Rule_{i}"),
            "in": pattern,
            "out": format!("<span class=\"t{i}\">$1</span>"),
            "type": "editdisplay",
            "flag": "g",
            "ableFlag": true
        }));
    }

    let mut triggers = Vec::new();
    for i in 0..5 {
        triggers.push(json!({
            "comment": format!("lua_trigger_{i}"),
            "type": if i == 0 { "display" } else { "output" },
            "conditions": [],
            "effect": [{
                "type": "triggerlua",
                "code": format!(
                    "local v = tonumber(getChatVar(id, 'hp')) or 100\nsetChatVar(id, 'flag_{i}', tostring(v))\n"
                )
            }],
            "lowLevelAccess": false
        }));
    }

    let mut assets = Vec::with_capacity(asset_count);
    for i in 0..asset_count {
        assets.push(CharxAsset {
            path: format!("assets/other/sprite_{i:03}.webp"),
            data: make_deterministic_webp_blob(i as u32 + 1, asset_size),
        });
    }

    let mut alt_greetings = Vec::new();
    for i in 0..10 {
        alt_greetings.push(json!(format!(
            "대체 인사말 {i}: [TAG_1:정상] [TAG_2:전투] {{{{getvar::hp}}}} {{{{img::sprite_000}}}}"
        )));
    }

    let archive = CharxArchive {
        card: json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "PerfBenchCharx",
                "description": "성능 벤치마크 대형 캐릭터 카드 설명 {{getvar::hp}}",
                "first_mes": "첫 인사말 [TAG_1:시작] [TAG_2:준비] HP: 100_0 {{getvar::hp}} {{img::sprite_000}}",
                "post_history_instructions": "글로벌 노트 {{getvar::hp}}",
                "creator_notes": "벤치마크",
                "mes_example": "",
                "creator": "uifumi-bench",
                "character_version": "1.0.0",
                "tags": ["bench", "large"],
                "alternate_greetings": alt_greetings,
                "character_book": { "entries": [] },
                "extensions": {
                    "risuai": {
                        "backgroundHTML": "<style>.t1{color:#2563eb}</style>",
                        "defaultVariables": "hp=100\nmp=50\nflag_0=1\nflag_1=1\n"
                    }
                }
            }
        }),
        module_json: Some(json!({
            "type": "risuModule",
            "module": {
                "name": "PerfBench Module",
                "description": "Bench",
                "id": "perf-bench-mod",
                "lorebook": lorebook,
                "regex": regex,
                "trigger": triggers,
                "assets": []
            }
        })),
        risum_assets: vec![],
        assets,
        x_meta: BTreeMap::new(),
        extra_entries: vec![],
    };

    let bytes = build_charx_bytes(&archive).expect("build fixture charx");
    fs::write(path, bytes).expect("write fixture charx");
}

fn build_large_risum(path: &Path, asset_count: usize, asset_size: usize) {
    let mut tuples = Vec::with_capacity(asset_count);
    let mut blobs = Vec::with_capacity(asset_count);
    for i in 0..asset_count {
        tuples.push(json!([format!("mod_sprite_{i:03}"), "", "webp"]));
        blobs.push(make_deterministic_webp_blob(1000 + i as u32, asset_size));
    }
    let module_json = json!({
        "type": "risuModule",
        "module": {
            "name": "PerfBenchRisum",
            "description": "64MB module benchmark",
            "id": "perf-risum-id",
            "lorebook": [],
            "regex": [],
            "trigger": [],
            "assets": tuples
        }
    });
    let bytes = build_risum(&module_json, &blobs).expect("build fixture risum");
    fs::write(path, bytes).expect("write fixture risum");
}

fn main() {
    let stage = tempfile::Builder::new()
        .prefix("uifumi_bench_")
        .tempdir()
        .expect("tempdir");
    let root = stage.path();

    let charx_src = root.join("bench_100mb.charx");
    let charx_ws1 = root.join("ws_charx_1");
    let charx_ws2 = root.join("ws_charx_2");
    let charx_out = root.join("repacked.charx");

    let risum_src = root.join("bench_64mb.risum");
    let risum_ws = root.join("ws_risum");
    let risum_out = root.join("repacked.risum");

    println!("Generating synthetic fixtures...");
    build_large_charx(&charx_src, 200, 512 * 1024);
    build_large_risum(&risum_src, 128, 512 * 1024);
    println!(
        "Fixtures ready: charx={:.1} MB, risum={:.1} MB",
        fs::metadata(&charx_src).unwrap().len() as f64 / (1024.0 * 1024.0),
        fs::metadata(&risum_src).unwrap().len() as f64 / (1024.0 * 1024.0),
    );

    let t = Instant::now();
    let _ = unpack_to_dir(&charx_src, &charx_ws1).expect("charx unpack");
    println!("charx_unpack_to_dir (100MB, 200 assets): {:>8.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let (_, doc, rt) = unpack_and_verify_fast(&charx_src, &charx_ws2).expect("charx unpack+verify");
    assert!(rt.ok, "roundtrip failed: {:?} {:?}", rt.drifts, rt.asset_mismatches);
    println!("charx_unpack_and_verify (100MB, 200 assets): {:>8.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let _ = pack_from_dir(&charx_ws1, &charx_out).expect("charx pack");
    println!("charx_pack_from_dir (100MB, 200 assets): {:>8.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let _ = unpack_to_dir(&risum_src, &risum_ws).expect("risum unpack");
    println!("risum_unpack_to_dir (64MB, 128 assets): {:>8.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    let _ = pack_from_dir(&risum_ws, &risum_out).expect("risum pack");
    println!("risum_pack_from_dir (64MB, 128 assets): {:>8.2} ms", t.elapsed().as_secs_f64() * 1000.0);

    let t = Instant::now();
    for _ in 0..10 {
        let rep = diagnose_document(&doc);
        assert!(rep.ok);
    }
    println!(
        "diagnose_document (300 lore, 50 regex, 5 lua, avg 10x): {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1000.0 / 10.0
    );

    let mut diag_cache = IncrementalDiagnosisCache::default();
    let _ = diagnose_document_incremental(&doc, &mut diag_cache);
    let mut edited_doc = doc.clone();
    let t = Instant::now();
    for i in 0..50 {
        if let Some(first_lore) = edited_doc.lorebook.iter_mut().find(|l| l.mode != "folder") {
            first_lore.content = format!("{{{{#when::var::flag_0}}}}수정 {i}: {{{{getvar::hp}}}}{{{{/}}}}");
        }
        let rep = diagnose_document_incremental(&edited_doc, &mut diag_cache);
        assert!(rep.ok);
    }
    println!(
        "diagnose_incremental_1file (300 lore, 50 regex, 5 lua, avg 50x): {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1000.0 / 50.0
    );

    let sim_req = SimulateRequest {
        message: "keyword_42 alias_15 city_3".into(),
        mode: "editdisplay".into(),
        user_name: "Jaeyeon".into(),
        ..Default::default()
    };
    let t = Instant::now();
    for _ in 0..20 {
        let res = simulate_document(&doc, &sim_req);
        assert!(!res.after_regex.is_empty());
    }
    println!(
        "simulate_document (300 lore, 50 regex, 5 lua, avg 20x): {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1000.0 / 20.0
    );

    std::thread::sleep(std::time::Duration::from_millis(80));
    let (_, initial_stats) = compute_workspace_asset_hashes_with_cache(&charx_ws1, None, false);
    let t = Instant::now();
    let (second, _) =
        compute_workspace_asset_hashes_with_cache(&charx_ws1, Some(&initial_stats), false);
    assert_eq!(second.len(), 200);
    println!(
        "uimori_asset_hashes_warm (100MB, 200 assets): {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );

    let queries: Vec<String> = vec![
        "hair_long",
        "ponytails",
        "blue_eyes_sparkling",
        "school_uniforms",
        "maids_dress",
        "cat_ears_tail",
        "knight_armors",
        "holding_swords",
        "smiling_girls",
        "white_wings",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let _ = search_tags("long_hair", None, 10);
    let t = Instant::now();
    for _ in 0..5 {
        for q in &queries {
            let _ = search_tags(q, None, 10);
        }
        let _ = validate_tags(&queries);
    }
    println!(
        "danbooru_fuzzy_50x_search+validate: {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );

    let png_ws = root.join("ws_png");
    let png_ws_lossless = root.join("ws_png_lossless");
    let _ = uifumi_core::workspace::init_workspace(
        &png_ws,
        uifumi_core::workspace::ArtifactKind::Charx,
        "PngBench",
    )
    .unwrap();
    let _ = uifumi_core::workspace::init_workspace(
        &png_ws_lossless,
        uifumi_core::workspace::ArtifactKind::Charx,
        "PngBenchLossless",
    )
    .unwrap();
    let other = png_ws.join("assets").join("other");
    let other_ll = png_ws_lossless.join("assets").join("other");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&other_ll).unwrap();
    let mut orig_total = 0u64;
    for i in 0..10 {
        let p = make_synthetic_png(i, 512, 512);
        orig_total += p.len() as u64;
        fs::write(other.join(format!("art_{i:02}.png")), &p).unwrap();
        fs::write(other_ll.join(format!("art_{i:02}.png")), &p).unwrap();
    }
    let _ = load_workspace(&png_ws).unwrap();
    let t = Instant::now();
    let webp_rep = optimize_assets_webp(&png_ws).expect("webp opt lossy");
    println!(
        "webp_optimize_10x_512px (lossy q=85): {:>8.2} ms (converted={}/{}, saved={} / {} KB, {:.1}%)",
        t.elapsed().as_secs_f64() * 1000.0,
        webp_rep.converted,
        webp_rep.scanned,
        webp_rep.saved_bytes / 1024,
        orig_total / 1024,
        if orig_total > 0 {
            webp_rep.saved_bytes as f64 * 100.0 / orig_total as f64
        } else {
            0.0
        }
    );
    let t = Instant::now();
    let webp_ll = optimize_assets_webp_with_options(&png_ws_lossless, true).expect("webp opt lossless");
    println!(
        "webp_optimize_10x_512px (lossless):   {:>8.2} ms (converted={}/{}, saved={} / {} KB, {:.1}%)",
        t.elapsed().as_secs_f64() * 1000.0,
        webp_ll.converted,
        webp_ll.scanned,
        webp_ll.saved_bytes / 1024,
        orig_total / 1024,
        if orig_total > 0 {
            webp_ll.saved_bytes as f64 * 100.0 / orig_total as f64
        } else {
            0.0
        }
    );
}
