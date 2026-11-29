use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::OnceLock};

const DANBOORU_CSV: &str = include_str!("../data/danbooru_tags.csv");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DanbooruTag {
    pub id: u64,
    pub name: String,
    pub category: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagValidation {
    pub tag: String,
    pub status: String,
    pub count: Option<u64>,
    pub category: Option<String>,
    pub suggestions: Vec<String>,
}

struct TagIndex {
    list: Vec<DanbooruTag>,
    by_name: HashMap<String, usize>,
}

fn category_name(id: u8) -> &'static str {
    match id {
        0 => "general",
        1 => "artist",
        3 => "copyright",
        4 => "character",
        5 => "meta",
        9 => "rating",
        _ => "other",
    }
}

fn index() -> &'static TagIndex {
    static INDEX: OnceLock<TagIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut list = Vec::with_capacity(6600);
        let mut by_name = HashMap::with_capacity(6600);
        for (i, line) in DANBOORU_CSV.lines().enumerate() {
            if i == 0 || line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split(',').collect();
            if parts.len() < 4 {
                continue;
            }
            let Ok(id) = parts[0].trim().parse::<u64>() else {
                continue;
            };
            let name = parts[1].trim().to_string();
            let cat_id = parts[2].trim().parse::<u8>().unwrap_or(0);
            let count = parts[3].trim().parse::<u64>().unwrap_or(0);
            let idx = list.len();
            by_name.insert(name.to_ascii_lowercase(), idx);
            list.push(DanbooruTag {
                id,
                name,
                category: category_name(cat_id).to_string(),
                count,
            });
        }
        list.sort_by_key(|a| std::cmp::Reverse(a.count));
        by_name.clear();
        for (idx, tag) in list.iter().enumerate() {
            by_name.insert(tag.name.to_ascii_lowercase(), idx);
        }
        TagIndex { list, by_name }
    })
}

pub fn search_tags(query: &str, category: Option<&str>, limit: usize) -> Vec<DanbooruTag> {
    let q = query.trim().to_ascii_lowercase().replace(' ', "_");
    let cap = limit.clamp(1, 100);
    let idx = index();

    let mut prefix_hits = Vec::new();
    let mut contains_hits = Vec::new();

    for tag in &idx.list {
        if let Some(cat) = category {
            if !cat.is_empty() && !tag.category.eq_ignore_ascii_case(cat) {
                continue;
            }
        }
        let lower = tag.name.to_ascii_lowercase();
        if q.is_empty() || lower.starts_with(&q) {
            prefix_hits.push(tag.clone());
        } else if lower.contains(&q) {
            contains_hits.push(tag.clone());
        }
        if prefix_hits.len() >= cap {
            break;
        }
    }

    prefix_hits.extend(contains_hits.into_iter().take(cap.saturating_sub(prefix_hits.len())));
    prefix_hits.truncate(cap);
    prefix_hits
}

pub fn validate_tags(tags: &[String]) -> Vec<TagValidation> {
    let idx = index();
    tags.iter()
        .map(|raw| {
            let norm = raw.trim().to_ascii_lowercase().replace(' ', "_");
            if let Some(&pos) = idx.by_name.get(&norm) {
                let found = &idx.list[pos];
                TagValidation {
                    tag: raw.clone(),
                    status: "valid".into(),
                    count: Some(found.count),
                    category: Some(found.category.clone()),
                    suggestions: Vec::new(),
                }
            } else {
                let suggestions = search_tags(&norm, None, 5)
                    .into_iter()
                    .map(|t| t.name)
                    .collect();
                TagValidation {
                    tag: raw.clone(),
                    status: "unknown".into(),
                    count: None,
                    category: None,
                    suggestions,
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_common_tags() {
        let hits = search_tags("long_hair", None, 5);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].name, "long_hair");
    }
}
