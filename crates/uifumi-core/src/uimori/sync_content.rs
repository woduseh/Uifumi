use super::{
    client::{parse_json_or_err, UimoriClient},
    sync_assets::AssetSnapshot,
    write_link, LinkedWorkspace, UimoriLinkState, UimoriPushRequest, UimoriPushResult,
};
use crate::{
    codec_charx::{reconcile_card_asset_paths, resolve_local_asset_path},
    sha256_hex,
    workspace::{
        build_charx_doc_values, build_risum_doc_value, risum_asset_entries, ArtifactKind,
        AssetEntry,
    },
    Result, UifumiError,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use uuid::Uuid;

fn mime_to_ext(mime: &str) -> &str {
    if mime == "image/jpeg" {
        "jpg"
    } else {
        mime.strip_prefix("image/").unwrap_or("webp")
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn is_embedded_module_uri(uri: &str) -> bool {
    uri.starts_with("embeded://__risu_module__/") || uri.starts_with("embedded://__risu_module__/")
}

#[derive(Clone, Copy)]
struct ImageBinding<'a> {
    name: &'a str,
    uri: &'a str,
    image_id: Option<&'a str>,
}

struct ImageBindings<'a> {
    ordered: Vec<(&'a AssetEntry, Vec<ImageBinding<'a>>)>,
    embedded: Vec<ImageBinding<'a>>,
    module_icon: Option<&'a str>,
}

fn card_bindings<'a>(
    linked: &'a LinkedWorkspace,
    card: &'a Value,
    native: &[ImageBinding<'a>],
    unmapped: &[&'a Value],
    portrait: Option<&str>,
) -> ImageBindings<'a> {
    let mut by_path: HashMap<String, Vec<ImageBinding<'a>>> = HashMap::new();
    let mut embedded = Vec::new();
    for &binding in native {
        if is_embedded_module_uri(binding.uri) {
            if !linked.doc.assets.is_empty() {
                embedded.push(binding);
            }
        } else if let Some(path) = resolve_local_asset_path(binding.uri) {
            by_path.entry(path).or_default().push(binding);
        }
    }
    // Imported aliases can have separate image IDs and metadata even when they
    // point to one file. A new local alias shares the path's first image.
    let rows = card.pointer("/data/assets").and_then(Value::as_array);
    for row in rows.into_iter().flatten() {
        let (Some(uri), Some(name)) = (row["uri"].as_str(), row["name"].as_str()) else {
            continue;
        };
        if let Some(path) = resolve_local_asset_path(uri) {
            let bindings = by_path.entry(path).or_default();
            if !bindings.iter().any(|b| b.uri == uri && b.name == name) {
                let image_id = bindings.first().and_then(|b| b.image_id);
                bindings.push(ImageBinding {
                    name,
                    uri,
                    image_id,
                });
            }
        }
    }

    // Uimori exports images added outside nativeRisu at these paths. Only reuse
    // the ID when the previous pull actually saw the corresponding blob there.
    for image in unmapped {
        let (Some(id), Some(mime)) = (image["id"].as_str(), image["mime"].as_str()) else {
            continue;
        };
        let ext = mime_to_ext(mime);
        let mut rebind = |path: String| {
            if linked
                .link
                .asset_hashes
                .get(&path)
                .is_some_and(|hash| image["blobHash"] == *hash)
            {
                if let Some(bindings) = by_path.get_mut(&path) {
                    for binding in bindings {
                        binding.image_id.get_or_insert(id);
                    }
                }
            }
        };
        rebind(format!("assets/uimori/{id}.{ext}"));
        if Some(id) == portrait {
            rebind(format!("assets/icon/image/main.{ext}"));
        }
    }
    let ordered = linked
        .doc
        .assets
        .iter()
        .map(|asset| {
            let bindings = by_path.remove(&asset.path).unwrap_or_else(|| {
                vec![ImageBinding {
                    name: &asset.name,
                    uri: "",
                    image_id: None,
                }]
            });
            (asset, bindings)
        })
        .collect();
    ImageBindings {
        ordered,
        embedded,
        module_icon: None,
    }
}

fn module_slot(uri: &str) -> Option<usize> {
    let suffix = uri
        .strip_prefix("embeded://module-assets/")
        .or_else(|| uri.strip_prefix("embeded://__risu_module__/module-assets/"))?;
    suffix.split('.').next()?.parse().ok()
}

fn module_bindings<'a, 'doc: 'a>(
    linked: &LinkedWorkspace,
    pkg: &Value,
    entries: &'a mut [(&'doc AssetEntry, Value)],
    native: &[ImageBinding<'a>],
    images: &HashMap<&'a str, &Value>,
    unmapped: &[&'a Value],
) -> ImageBindings<'a> {
    let module = &pkg["nativeRisu"]["module"];
    let old = module["assets"].as_array().map_or(&[][..], Vec::as_slice);
    let mut by_name: HashMap<&str, Vec<ImageBinding<'a>>> = HashMap::new();
    for &binding in native {
        by_name.entry(binding.name).or_default().push(binding);
    }

    // The separate module icon follows all numbered payloads, even if a normal
    // asset is also named "main". It is not part of the module.assets array.
    let module_icon = by_name.get_mut("main").and_then(|main| {
        let ordinary = old.iter().filter(|tuple| tuple[0] == "main").count();
        if main.len() <= ordinary {
            return None;
        }
        let position = main
            .iter()
            .position(|b| module_slot(b.uri) == Some(old.len()))
            .or_else(|| {
                main.iter()
                    .position(|b| b.image_id == pkg["portraitImageId"].as_str())
            })
            .or_else(|| module.get("icon").map(|_| main.len() - 1))?;
        main.remove(position)
            .image_id
            .filter(|id| !entries.is_empty() && images.contains_key(id))
    });

    // Give previously linked paths first claim on their image. Inserting a new
    // same-name file must not steal a surviving sibling's ID and description.
    let mut ids = vec![None; entries.len()];
    for linked_first in [true, false] {
        for (index, (asset, tuple)) in entries.iter_mut().enumerate() {
            let previous = linked.link.asset_hashes.get(&asset.path);
            if previous.is_some() != linked_first {
                continue;
            }
            let name = tuple[0].as_str().unwrap_or(&asset.name);
            let Some(candidates) = by_name.get_mut(name).filter(|items| !items.is_empty()) else {
                if let Some(hash) = previous {
                    ids[index] = unmapped
                        .iter()
                        .find(|img| img["blobHash"] == *hash && img["title"] == name)
                        .and_then(|img| img["id"].as_str());
                }
                continue;
            };
            let (choice, _) = candidates
                .iter()
                .enumerate()
                .max_by_key(|(_, binding)| {
                    let slot = module_slot(binding.uri);
                    let same_origin = slot
                        .and_then(|i| old.get(i))
                        .is_some_and(|original| original[0] == tuple[0] && original[1] == tuple[1]);
                    let same_bytes = binding
                        .image_id
                        .and_then(|id| images.get(id))
                        .is_some_and(|img| previous.is_some_and(|hash| img["blobHash"] == *hash));
                    (same_origin, same_bytes, slot == Some(index))
                })
                .unwrap();
            let matched = candidates.remove(choice);
            ids[index] = matched.image_id;
            // Older Uifumi workspaces kept only the three standard tuple fields.
            if let Some(original) = module_slot(matched.uri)
                .and_then(|i| old.get(i))
                .and_then(Value::as_array)
            {
                if let Some(fields) = tuple
                    .as_array_mut()
                    .filter(|f| f.len() == 3 && original.starts_with(f))
                {
                    fields.extend_from_slice(&original[3..]);
                }
            }
        }
    }
    let ordered = entries
        .iter()
        .zip(ids)
        .map(|((asset, tuple), image_id)| {
            let name = tuple[0].as_str().unwrap_or(&asset.name);
            (
                *asset,
                vec![ImageBinding {
                    name,
                    uri: "",
                    image_id,
                }],
            )
        })
        .collect();
    ImageBindings {
        ordered,
        embedded: Vec::new(),
        module_icon,
    }
}

fn new_image_id() -> String {
    format!("img-{}", &Uuid::new_v4().simple().to_string()[..16])
}

fn sync_content_assets_in_place(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    linked: &LinkedWorkspace,
    snapshot: &mut AssetSnapshot,
    pkg: &mut Value,
    card: Option<&Value>,
    next_mod_inner: &mut Value,
) -> Result<()> {
    let LinkedWorkspace { doc, link, .. } = linked;
    let existing_images: HashMap<&str, &Value> = pkg["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|img| Some((img["id"].as_str()?, img)))
        .collect();
    let existing_portrait = pkg["portraitImageId"].as_str();
    let native: Vec<_> = pkg["nativeRisu"]["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some(ImageBinding {
                name: row["name"].as_str()?,
                uri: row["uri"].as_str()?,
                image_id: Some(row["imageId"].as_str()?),
            })
        })
        .collect();
    let bound: HashSet<_> = native.iter().filter_map(|b| b.image_id).collect();
    let unmapped: Vec<_> = pkg["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|img| img["id"].as_str().is_some_and(|id| !bound.contains(id)))
        .collect();
    let mut module_entries = Vec::new();
    let ImageBindings {
        ordered,
        embedded,
        module_icon,
    } = if let Some(card) = card {
        card_bindings(linked, card, &native, &unmapped, existing_portrait)
    } else {
        module_entries = risum_asset_entries(doc, &linked.raw)?;
        module_bindings(
            linked,
            pkg,
            &mut module_entries,
            &native,
            &existing_images,
            &unmapped,
        )
    };

    // Resolve each binding once and validate the whole batch before the first POST.
    let mut uploads = snapshot.uploads(workspace_dir);
    let mut sources = Vec::with_capacity(doc.assets.len());
    let mut unchanged_ids = HashSet::new();
    for (asset, bindings) in ordered {
        let stat = snapshot
            .stats
            .get(&asset.path)
            .ok_or_else(|| UifumiError::Format(format!("에셋 정보 누락: {}", asset.path)))?;
        let changed = link.asset_hashes.get(&asset.path) != Some(&stat.sha256);
        for binding in &bindings {
            if let Some(id) = binding
                .image_id
                .filter(|id| !changed && existing_images.contains_key(id))
            {
                unchanged_ids.insert(id);
            } else {
                uploads.prepare(&asset.path, stat.size, &stat.sha256)?;
            }
        }
        sources.push((asset, &stat.sha256, changed, bindings));
    }
    let uploaded_blobs = uploads.send(client)?;

    let mut next_images = Vec::new();
    let mut native_assets = Vec::new();
    let mut used_image_ids = HashSet::new();
    unchanged_ids.extend(module_icon);
    let mut portrait_candidates = Vec::new();
    for binding in embedded {
        if let Some(id) = binding
            .image_id
            .filter(|id| existing_images.contains_key(id))
        {
            if used_image_ids.insert(id.to_string()) {
                next_images.push(existing_images[id].clone());
            }
            native_assets.push(json!({"name": binding.name, "uri": binding.uri, "imageId": id}));
        }
    }

    let mut replaced_ids = HashMap::new();
    for (asset, digest, changed, bindings) in sources {
        let mut new_id = None;
        for binding in bindings {
            let previous = binding
                .image_id
                .and_then(|id| existing_images.get(id))
                .copied();
            let uploaded = if changed || previous.is_none() {
                Some(uploaded_blobs.get(digest.as_str()).ok_or_else(|| {
                    UifumiError::Format(format!("에셋 업로드 결과 누락: {}", asset.path))
                })?)
            } else {
                None
            };
            let image_id = match binding.image_id {
                Some(id) if uploaded.is_none() => id.to_string(),
                // If two paths shared an image ID, changing one must not replace
                // the other's image. Aliases for the same blob stay together.
                Some(id) => replaced_ids
                    .entry((id, digest))
                    .or_insert_with(|| {
                        if unchanged_ids.contains(id) || used_image_ids.contains(id) {
                            new_image_id()
                        } else {
                            id.to_string()
                        }
                    })
                    .clone(),
                None => new_id.get_or_insert_with(new_image_id).clone(),
            };

            if used_image_ids.insert(image_id.clone()) {
                let mut image = previous.cloned().unwrap_or_else(|| {
                    let title = if binding.name.trim().is_empty() {
                        "image"
                    } else {
                        binding.name.trim()
                    };
                    json!({
                        "id": image_id,
                        "title": truncate_chars(title, 200),
                        "description": "",
                        "allowedUse": "both",
                    })
                });
                if let Some(blob) = uploaded {
                    image["id"] = json!(image_id);
                    image["blobHash"] = json!(blob.hash);
                    image["mime"] = json!(blob.mime);
                }
                next_images.push(image);
            }
            let profile_allowed = previous.is_none_or(|img| img["allowedUse"] != "inline");
            // Standalone modules keep their icon outside the regular asset list.
            if doc.kind == ArtifactKind::Charx
                && profile_allowed
                && (asset.is_icon || binding.name == "main")
            {
                portrait_candidates
                    .push((asset.is_icon && binding.name == "main", image_id.clone()));
            }

            let uri = if doc.kind == ArtifactKind::Risum {
                // risu-export matches these positions before trying a name.
                format!("embeded://module-assets/{}", native_assets.len())
            } else if binding.uri.is_empty() {
                format!("embeded://{}", asset.path)
            } else {
                binding.uri.to_string()
            };
            native_assets.push(json!({"name": binding.name, "uri": uri, "imageId": image_id}));
        }
    }
    if doc.kind == ArtifactKind::Risum {
        if let Some(id) = module_icon {
            if used_image_ids.insert(id.to_string()) {
                next_images.push(existing_images[id].clone());
            }
            native_assets.push(json!({
                "name": "main", "imageId": id,
                "uri": format!("embeded://module-assets/{}", native_assets.len()),
            }));
        }
        if let Some(obj) = next_mod_inner.as_object_mut() {
            // These are authored tuples, including their original URIs and extra fields.
            let tuples = module_entries.into_iter().map(|(_, tuple)| tuple).collect();
            obj.insert("assets".into(), Value::Array(tuples));
        }
    }
    // Deleting a local binding removes its image. An image that was never
    // managed by Risu survives unless the explicit empty-assets guard passed.
    if !doc.assets.is_empty() {
        for image in unmapped {
            if let Some(id) = image["id"].as_str() {
                if used_image_ids.insert(id.to_string()) {
                    next_images.push(image.clone());
                }
            }
        }
    }

    let portrait = existing_portrait
        .filter(|id| {
            next_images
                .iter()
                .any(|img| img["id"] == *id && img["allowedUse"] != "inline")
        })
        .map(String::from)
        .or_else(|| {
            portrait_candidates
                .iter()
                .find(|(primary, _)| *primary)
                .or_else(|| portrait_candidates.first())
                .map(|(_, id)| id.clone())
        });
    pkg["images"] = Value::Array(next_images);
    if let Some(id) = portrait {
        pkg["portraitImageId"] = Value::String(id);
    } else if let Some(obj) = pkg.as_object_mut() {
        obj.remove("portraitImageId");
    }
    pkg["nativeRisu"]["assets"] = Value::Array(native_assets);
    Ok(())
}

fn preserve_server_uimori_extensions(existing: Option<&Value>, next: &mut Value) {
    let Some(remote) = existing
        .and_then(|c| c.pointer("/extensions/uimori"))
        .and_then(Value::as_object)
    else {
        return;
    };
    let Some(object) = next.as_object_mut() else {
        return;
    };
    let extensions = object.entry("extensions").or_insert_with(|| json!({}));
    if !extensions.is_object() {
        *extensions = json!({});
    }
    // A hand-authored translation guide only owns its own key. Other server
    // fields (including image references) must survive a partial local overlay.
    let local = extensions
        .as_object_mut()
        .unwrap()
        .entry("uimori")
        .or_insert_with(|| json!({}));
    if let Some(fields) = local.as_object_mut() {
        for (key, value) in remote {
            fields.entry(key).or_insert_with(|| value.clone());
        }
    }
}

fn preserve_remote_onboarding(linked: &LinkedWorkspace, pkg: &mut Value, next: &mut Value) {
    // A text-only workspace can link to an existing card. Absence means
    // deletion only after this workspace has supplied an onboarding.
    if linked.doc.onboarding.is_some() || linked.had_local_onboarding {
        return;
    }
    let Some(remote) = pkg.pointer_mut("/nativeRisu/card/extensions/risuai/onboarding") else {
        return;
    };
    let mut parent = next;
    for key in ["extensions", "risuai"] {
        let Some(fields) = parent.as_object_mut() else {
            return;
        };
        parent = fields.entry(key).or_insert_with(|| json!({}));
    }
    if let Some(risu) = parent.as_object_mut() {
        risu.entry("onboarding").or_insert_with(|| remote.take());
    }
}

// Uimori resolves a card entry by URI and alias. Preserve server metadata for
// existing names while allowing another name to point at the same local file.
fn merge_card_bindings(card: &mut Value, mut remote: Vec<Value>) {
    let key = |row: &Value| {
        let path = resolve_local_asset_path(row["uri"].as_str()?)?;
        Some((path, row["name"].as_str().unwrap_or_default().to_owned()))
    };
    let known: HashSet<_> = remote.iter().filter_map(key).collect();
    if let Some(rows) = card
        .pointer_mut("/data/assets")
        .and_then(Value::as_array_mut)
    {
        remote.extend(
            rows.drain(..)
                .filter(|row| key(row).is_some_and(|k| !known.contains(&k))),
        );
    }
    card["data"]["assets"] = Value::Array(remote);
}

pub(super) fn checked_remote_asset_count(
    pkg: &Value,
    linked: &LinkedWorkspace,
    req: &UimoriPushRequest,
) -> Result<usize> {
    let count = pkg["images"]
        .as_array()
        .map_or(0, Vec::len)
        .max(pkg["nativeRisu"]["assets"].as_array().map_or(0, Vec::len));
    if !req.keep_remote_assets
        && !req.allow_empty_assets
        && linked.doc.assets.is_empty()
        && count > 0
    {
        return Err(UifumiError::Format(format!(
            "로컬 assets/ 폴더가 비어 있는데 원격 서재 항목({})에 에셋 {}개가 있습니다. 원격 에셋을 유지하려면 --keep-remote-assets(keep_remote_assets: true), 원격 에셋을 모두 비우려면 --allow-empty-assets(allow_empty_assets: true)를 사용하세요.",
            linked.link.target_id, count
        )));
    }
    Ok(count)
}

pub(super) fn check_content_target(
    linked: &LinkedWorkspace,
    existing: &Value,
    req: &UimoriPushRequest,
) -> Result<(i64, String)> {
    let LinkedWorkspace { doc, link, .. } = linked;
    if let Some(fmt) = super::native_content_format(existing) {
        return Err(super::native_content_unsupported_error(
            &link.target_id,
            fmt,
        ));
    }
    let revision = super::resolve_sync_revision(&link.target_id, req.expected_revision, existing)?;
    let content_kind = existing
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or_else(|| UifumiError::Format("서재 콘텐츠 종류를 확인할 수 없습니다.".into()))?
        .to_string();
    if !matches!(
        (doc.kind, content_kind.as_str()),
        (ArtifactKind::Risum, "module") | (ArtifactKind::Charx, "bot" | "persona")
    ) || link
        .content_kind
        .as_ref()
        .is_some_and(|k| k != &content_kind)
    {
        return Err(UifumiError::Format(
            "공방 종류와 연결된 서재 콘텐츠 종류가 다릅니다.".into(),
        ));
    }
    if !existing
        .pointer("/package/nativeRisu")
        .is_some_and(Value::is_object)
    {
        return Err(UifumiError::Format(format!(
            "서재 항목({})에 Risu 패키지(package.nativeRisu)가 없어 인플레이스 동기화할 수 없습니다. 네이티브 콘텐츠는 Uimori MCP(resource_read / resource_patch / resource_save)를 사용해 주세요.",
            link.target_id
        )));
    }

    Ok((revision, content_kind))
}

pub(super) fn sync_content_in_place(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    linked: &LinkedWorkspace,
    mut snapshot: AssetSnapshot,
    req: &UimoriPushRequest,
) -> Result<Option<UimoriPushResult>> {
    let LinkedWorkspace { doc, raw, link, .. } = linked;
    let keep_remote_assets = req.keep_remote_assets;
    let allow_empty_assets = req.allow_empty_assets;
    if link.resource_kind != "content" {
        return Ok(None);
    }
    let mut existing = parse_json_or_err(
        &client.get_bytes(&format!("/api/resources/content/{}", link.target_id))?,
        "콘텐츠 조회",
    )?;
    // After an inconclusive registration probe, a manual retry can confirm
    // native conversion even though the in-place write must still be rejected.
    if link.persona_sync == Some(super::PersonaSync::Unknown)
        && super::import_report::stored_persona(&link.target_id, &existing)
            == Some(super::PersonaSync::Native)
    {
        super::import_report::resolve_pending_link(
            workspace_dir, &client.base, &link.target_id, super::PersonaSync::Native,
        )?;
    }
    let (revision, content_kind) = check_content_target(linked, &existing, req)?;
    let loading = existing
        .get("loading")
        .and_then(|v| v.as_str())
        .unwrap_or("discoverable")
        .to_string();
    let related_ids = existing
        .get("relatedIds")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let mut pkg = existing["package"].take();

    checked_remote_asset_count(&pkg, linked, req)?;

    let assets_changed =
        !keep_remote_assets && (allow_empty_assets || snapshot.hashes != link.asset_hashes);

    if doc.kind == ArtifactKind::Charx {
        let (mut card_full, mut mod_full) = build_charx_doc_values(doc, raw);
        let existing_card_assets = pkg.pointer_mut("/nativeRisu/card/assets").map(Value::take);
        let existing_mod_assets = pkg
            .pointer_mut("/nativeRisu/module/assets")
            .map(Value::take);

        let mut next_mod_inner = mod_full
            .get_mut("module")
            .map(Value::take)
            .unwrap_or(mod_full);
        if let Some(obj) = next_mod_inner.as_object_mut() {
            if allow_empty_assets && doc.assets.is_empty() {
                obj.insert("assets".into(), json!([]));
            } else if let Some(assets_val) = existing_mod_assets {
                obj.insert("assets".into(), assets_val);
            } else if keep_remote_assets {
                obj.insert("assets".into(), json!([]));
            }
        }

        if assets_changed {
            if let Some(Value::Array(bindings)) = existing_card_assets {
                merge_card_bindings(&mut card_full, bindings);
            }
            reconcile_card_asset_paths(
                &mut card_full,
                doc.assets.iter().map(|asset| asset.path.as_str()),
            );
            sync_content_assets_in_place(
                client,
                workspace_dir,
                linked,
                &mut snapshot,
                &mut pkg,
                Some(&card_full),
                &mut next_mod_inner,
            )?;
        } else if let Some(data_obj) = card_full.get_mut("data").and_then(|v| v.as_object_mut()) {
            if let Some(assets_val) = existing_card_assets {
                data_obj.insert("assets".into(), assets_val);
            } else if keep_remote_assets {
                data_obj.remove("assets");
            }
        }

        let mut next_card_data = card_full
            .get_mut("data")
            .map(Value::take)
            .unwrap_or_else(|| json!({}));
        preserve_remote_onboarding(linked, &mut pkg, &mut next_card_data);
        preserve_server_uimori_extensions(pkg.pointer("/nativeRisu/card"), &mut next_card_data);
        preserve_server_uimori_extensions(pkg.pointer("/nativeRisu/module"), &mut next_mod_inner);
        let keep_module = pkg
            .pointer("/nativeRisu/module")
            .is_some_and(Value::is_object)
            || raw.module_json.is_some()
            || !doc.lua_triggers.is_empty()
            || !doc.regex_scripts.is_empty()
            || !doc.trigger_scripts.is_empty()
            || !doc.toggles.is_empty();
        if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
            native.insert("card".into(), next_card_data);
            if keep_module {
                native.insert("module".into(), next_mod_inner);
            }
        }
    } else {
        let mut mod_full = build_risum_doc_value(doc, raw);
        let mut next_mod_inner = mod_full
            .get_mut("module")
            .map(Value::take)
            .unwrap_or(mod_full);
        if assets_changed {
            sync_content_assets_in_place(
                client,
                workspace_dir,
                linked,
                &mut snapshot,
                &mut pkg,
                None,
                &mut next_mod_inner,
            )?;
        } else if let Some(obj) = next_mod_inner.as_object_mut() {
            if let Some(assets_val) = pkg.pointer_mut("/nativeRisu/module/assets") {
                obj.insert("assets".into(), assets_val.take());
            } else if keep_remote_assets {
                obj.insert("assets".into(), json!([]));
            }
        }
        if !(allow_empty_assets && doc.assets.is_empty()) {
            if let (Some(module), Some(icon)) = (
                next_mod_inner.as_object_mut(),
                pkg.pointer_mut("/nativeRisu/module/icon"),
            ) {
                module.entry("icon").or_insert_with(|| icon.take());
            }
        }
        preserve_server_uimori_extensions(pkg.pointer("/nativeRisu/module"), &mut next_mod_inner);
        if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
            native.insert("module".into(), next_mod_inner);
        }
    }

    if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
        let source_bytes = serde_json::to_vec(native)?;
        native.insert(
            "sourceHash".into(),
            Value::String(sha256_hex(&source_bytes)),
        );
    }

    let description_summary = if doc.kind == ArtifactKind::Charx {
        truncate_chars(&doc.creator_notes, 4000)
    } else {
        truncate_chars(&doc.description, 4000)
    };

    let mut save_payload = json!({
        "kind": "content",
        "id": link.target_id,
        "expectedRevision": revision,
        "model": {
            "kind": content_kind,
            "title": doc.manifest.name,
            "description": description_summary,
            "text": doc.description,
            "loading": loading,
            "relatedIds": related_ids
        }
    });
    save_payload["model"]["package"] = pkg;
    let payload_bytes = serde_json::to_vec(&save_payload)?;
    let save_resp = client.post_bytes("/api/resources/save", "application/json", &payload_bytes)?;
    let saved = parse_json_or_err(&save_resp, "콘텐츠 인플레이스 반영")?;
    let next_rev = saved
        .pointer("/saved/revision")
        .and_then(|v| v.as_i64())
        .or(Some(revision + 1));

    let persona_sync = (content_kind == "persona").then_some(super::PersonaSync::Risu);
    write_link(
        workspace_dir,
        &UimoriLinkState {
            base_url: client.base.clone(),
            resource_kind: "content".into(),
            content_kind: Some(content_kind),
            persona_sync,
            target_id: link.target_id.clone(),
            title: doc.manifest.name.clone(),
            last_revision: next_rev,
            asset_hashes: snapshot.hashes,
            asset_stats: snapshot.stats,
        },
        (doc.kind == ArtifactKind::Charx).then_some(doc.onboarding.is_some()),
    )?;

    Ok(Some(UimoriPushResult {
        artifact_kind: doc.kind,
        title: doc.manifest.name.clone(),
        target_id: link.target_id.clone(),
        created: false,
        synced_in_place: true,
        persona_sync,
        warnings: Vec::new(),
        unsupported_findings: Vec::new(),
        revision: next_rev,
        chat_id: None,
        byte_size: payload_bytes.len() as u64,
    }))
}
