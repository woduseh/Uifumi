use crate::{
    workspace::{
        load_workspace, read_raw_sidecar, save_workspace, scan_assets, write_raw_sidecar,
        AssetEntry, LorebookItem,
    },
    Result, UifumiError,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
};

pub const ASSET_OUTPUT_START: &str = "<!-- uifumi:asset-output:start -->";
pub const ASSET_OUTPUT_END: &str = "<!-- uifumi:asset-output:end -->";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebpOptimizeReport {
    pub scanned: usize,
    pub converted: usize,
    pub saved_bytes: u64,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetDimension {
    pub index: usize,
    pub suggested_label: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetWizardAnalysis {
    pub delimiter: String,
    pub segment_count: usize,
    pub matched_files: Vec<String>,
    pub excluded_files: Vec<String>,
    pub dimensions: Vec<AssetDimension>,
    pub generated_block: String,
}

pub fn list_workspace_assets(workspace_dir: &Path) -> Result<Vec<AssetEntry>> {
    scan_assets(workspace_dir)
}

pub fn optimize_assets_webp(workspace_dir: &Path) -> Result<WebpOptimizeReport> {
    let assets = scan_assets(workspace_dir)?;
    let mut raw = read_raw_sidecar(workspace_dir);
    let mut converted = 0usize;
    let mut saved_bytes = 0u64;
    let mut details = Vec::new();
    let mut path_renames: HashMap<String, String> = HashMap::new();

    for asset in &assets {
        if !matches!(asset.ext.as_str(), "png" | "jpg" | "jpeg" | "bmp") {
            continue;
        }
        let full_path = workspace_dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let Ok(orig_bytes) = fs::read(&full_path) else {
            continue;
        };
        let Ok(img) = image::load_from_memory(&orig_bytes) else {
            continue;
        };
        let mut webp_buf = std::io::Cursor::new(Vec::new());
        if img
            .write_to(&mut webp_buf, image::ImageFormat::WebP)
            .is_err()
        {
            continue;
        }
        let new_bytes = webp_buf.into_inner();
        if new_bytes.len() < orig_bytes.len() {
            let new_path = full_path.with_extension("webp");
            fs::write(&new_path, &new_bytes)?;
            let _ = fs::remove_file(&full_path);
            let new_rel = asset
                .path
                .rsplit_once('.')
                .map(|(stem, _)| format!("{stem}.webp"))
                .unwrap_or_else(|| format!("{}.webp", asset.path));
            let diff = (orig_bytes.len() - new_bytes.len()) as u64;
            saved_bytes += diff;
            converted += 1;
            details.push(format!("{} -> {} (-{} bytes)", asset.path, new_rel, diff));
            path_renames.insert(asset.path.clone(), new_rel);
        }
    }

    if !path_renames.is_empty() {
        for rec in &mut raw.risum_asset_map {
            if let Some(next_path) = path_renames.get(&rec.file_path) {
                rec.file_path = next_path.clone();
                rec.ext = "webp".into();
            }
        }
        write_raw_sidecar(workspace_dir, &raw)?;
    }

    Ok(WebpOptimizeReport {
        scanned: assets.len(),
        converted,
        saved_bytes,
        details,
    })
}

pub fn analyze_asset_wizard(workspace_dir: &Path) -> Result<AssetWizardAnalysis> {
    let assets = scan_assets(workspace_dir)?;
    let candidates: Vec<&AssetEntry> = assets
        .iter()
        .filter(|a| {
            a.path.starts_with("assets/other/")
                && matches!(
                    a.ext.as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp"
                )
        })
        .collect();

    if candidates.is_empty() {
        return Ok(AssetWizardAnalysis {
            delimiter: String::new(),
            segment_count: 0,
            matched_files: Vec::new(),
            excluded_files: Vec::new(),
            dimensions: Vec::new(),
            generated_block: String::new(),
        });
    }

    let delimiters = ['_', '-', '.', ' '];
    let mut best_delim = None;
    let mut best_count = 1usize;
    let mut best_size = 0usize;

    for d in delimiters {
        let mut groups: BTreeMap<usize, usize> = BTreeMap::new();
        for c in &candidates {
            let count = c.name.split(d).count();
            if count >= 2 {
                *groups.entry(count).or_insert(0) += 1;
            }
        }
        for (count, size) in groups {
            if size > best_size || (size == best_size && count > best_count) {
                best_delim = Some(d);
                best_count = count;
                best_size = size;
            }
        }
    }

    let mut matched = Vec::new();
    let mut excluded = Vec::new();
    let mut dim_sets: Vec<BTreeSet<String>> = vec![BTreeSet::new(); best_count];

    for c in &candidates {
        let parts: Vec<&str> = match best_delim {
            Some(d) => c.name.split(d).collect(),
            None => vec![c.name.as_str()],
        };
        if parts.len() == best_count {
            matched.push(c.name.clone());
            for (i, p) in parts.iter().enumerate() {
                if !p.is_empty() {
                    dim_sets[i].insert((*p).to_string());
                }
            }
        } else {
            excluded.push(c.path.clone());
        }
    }

    let labels = ["이름", "복장", "감정"];
    let dimensions: Vec<AssetDimension> = dim_sets
        .into_iter()
        .enumerate()
        .map(|(i, set)| AssetDimension {
            index: i,
            suggested_label: labels
                .get(i)
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| format!("차원 {}", i + 1)),
            values: set.into_iter().collect(),
        })
        .collect();

    let delim_str = best_delim.map(|c| c.to_string()).unwrap_or_default();
    let pattern = dimensions
        .iter()
        .map(|d| format!("{{{}}}", d.suggested_label))
        .collect::<Vec<_>>()
        .join(&delim_str);
    let mut lines = vec![
        ASSET_OUTPUT_START.to_string(),
        "[Image Output Rules]".to_string(),
        format!("- Use `<img src=\"{pattern}\">` using only valid filenames below."),
    ];
    for d in &dimensions {
        lines.push(format!("- {}: {}", d.suggested_label, d.values.join(", ")));
    }
    lines.push(format!("- Available ({}): {}", matched.len(), matched.join(", ")));
    lines.push(ASSET_OUTPUT_END.to_string());

    Ok(AssetWizardAnalysis {
        delimiter: delim_str,
        segment_count: best_count,
        matched_files: matched,
        excluded_files: excluded,
        dimensions,
        generated_block: lines.join("\n"),
    })
}

fn upsert_wizard_block(existing: &str, block: &str) -> String {
    if let (Some(start), Some(end)) = (
        existing.find(ASSET_OUTPUT_START),
        existing.find(ASSET_OUTPUT_END),
    ) {
        let before = existing[..start].trim_end();
        let after = existing[end + ASSET_OUTPUT_END.len()..].trim_start();
        let mut out = String::new();
        if !before.is_empty() {
            out.push_str(before);
            out.push_str("\n\n");
        }
        out.push_str(block);
        if !after.is_empty() {
            out.push_str("\n\n");
            out.push_str(after);
        }
        out
    } else if existing.trim().is_empty() {
        block.to_string()
    } else {
        format!("{}\n\n{}", existing.trim_end(), block)
    }
}

pub fn apply_asset_wizard(
    workspace_dir: &Path,
    target: &str,
    custom_block: Option<&str>,
) -> Result<String> {
    let mut doc = load_workspace(workspace_dir)?;
    let block = match custom_block {
        Some(b) if !b.trim().is_empty() => b.to_string(),
        _ => analyze_asset_wizard(workspace_dir)?.generated_block,
    };
    if block.trim().is_empty() {
        return Err(UifumiError::Format(
            "assets/other/ 아래에 분석할 이미지 에셋이 없습니다.".into(),
        ));
    }

    match target {
        "global_note" => {
            doc.global_note = upsert_wizard_block(&doc.global_note, &block);
        }
        "lorebook" => {
            if let Some(entry) = doc
                .lorebook
                .iter_mut()
                .find(|l| l.comment == "에셋 출력 규칙" || l.content.contains(ASSET_OUTPUT_START))
            {
                entry.content = upsert_wizard_block(&entry.content, &block);
            } else {
                doc.lorebook.push(LorebookItem {
                    id: "asset_output_rules".into(),
                    comment: "에셋 출력 규칙".into(),
                    always_active: true,
                    insert_order: 90,
                    mode: "normal".into(),
                    position: "before_char".into(),
                    probability: 100,
                    content: block.clone(),
                    ..Default::default()
                });
            }
        }
        _ => {
            return Err(UifumiError::Format(format!(
                "지원하지 않는 삽입 대상입니다: {target} (global_note 또는 lorebook)"
            )))
        }
    }

    save_workspace(workspace_dir, &doc)?;
    Ok(block)
}
