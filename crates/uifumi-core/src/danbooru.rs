use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::OnceLock,
};

const DANBOORU_CSV: &str = include_str!("../data/danbooru_tags.csv");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DanbooruTag {
    #[cfg_attr(test, ts(type = "number"))]
    pub id: u64,
    pub name: String,
    pub category: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct TagValidation {
    pub tag: String,
    pub status: String,
    #[cfg_attr(test, ts(type = "number | null"))]
    pub count: Option<u64>,
    pub category: Option<String>,
    pub suggestions: Vec<String>,
}

struct TagEntry {
    id: u64,
    name: &'static str,
    category: &'static str,
    count: u64,
}

impl TagEntry {
    fn to_dto(&self) -> DanbooruTag {
        DanbooruTag {
            id: self.id,
            name: self.name.to_string(),
            category: self.category.to_string(),
            count: self.count,
        }
    }
}

struct TagIndex {
    list: Vec<TagEntry>,
    by_name: HashMap<&'static str, usize>,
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
        for (i, line) in DANBOORU_CSV.lines().enumerate() {
            if i == 0 || line.trim().is_empty() {
                continue;
            }
            let mut parts = line.split(',');
            let (Some(p0), Some(p1), Some(p2), Some(p3)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Ok(id) = p0.trim().parse::<u64>() else {
                continue;
            };
            let name = p1.trim();
            debug_assert!(
                !name.bytes().any(|b| b.is_ascii_uppercase()),
                "danbooru_tags.csv tag must be lowercase: {name}"
            );
            let cat_id = p2.trim().parse::<u8>().unwrap_or(0);
            let count = p3.trim().parse::<u64>().unwrap_or(0);
            list.push(TagEntry {
                id,
                name,
                category: category_name(cat_id),
                count,
            });
        }
        list.sort_by_key(|a| std::cmp::Reverse(a.count));
        let mut by_name = HashMap::with_capacity(list.len());
        for (idx, tag) in list.iter().enumerate() {
            by_name.insert(tag.name, idx);
        }
        TagIndex { list, by_name }
    })
}

fn stem_token(tok: &str) -> String {
    if tok.len() > 4 && tok.ends_with("ies") {
        format!("{}y", &tok[..tok.len() - 3])
    } else if tok.len() > 4
        && (tok.ends_with("ches")
            || tok.ends_with("shes")
            || tok.ends_with("sses")
            || tok.ends_with("xes"))
    {
        tok[..tok.len() - 2].to_string()
    } else if tok.len() > 3 && tok.ends_with('s') && !tok.ends_with("ss") {
        tok[..tok.len() - 1].to_string()
    } else {
        tok.to_string()
    }
}

fn fuzzy_token_hits<'a>(
    idx: &'a TagIndex,
    q: &str,
    category: Option<&str>,
    exclude: &HashSet<&'a str>,
    limit: usize,
) -> Vec<&'a TagEntry> {
    if limit == 0 || q.is_empty() {
        return Vec::new();
    }
    let q_stems: Vec<String> = q
        .split('_')
        .filter(|s| !s.is_empty())
        .map(stem_token)
        .collect();
    if q_stems.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<((usize, bool, u64), &'a TagEntry)> = Vec::new();
    for tag in &idx.list {
        if exclude.contains(tag.name) {
            continue;
        }
        if let Some(cat) = category {
            if !cat.is_empty() && !tag.category.eq_ignore_ascii_case(cat) {
                continue;
            }
        }
        let mut t_count = 0usize;
        let mut matched = 0usize;
        let mut used = vec![false; q_stems.len()];
        for raw_part in tag.name.split('_').filter(|s| !s.is_empty()) {
            t_count += 1;
            let t_stem = stem_token(raw_part);
            if let Some((qi, _)) = q_stems
                .iter()
                .enumerate()
                .find(|(i, qs)| !used[*i] && (**qs == t_stem || raw_part.starts_with(qs.as_str())))
            {
                used[qi] = true;
                matched += 1;
            }
        }
        let min_req = if q_stems.len() >= 2 { 2 } else { 1 };
        if matched >= min_req {
            let exact_len = matched == q_stems.len() && t_count == q_stems.len();
            scored.push(((matched, exact_len, tag.count), tag));
        }
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().take(limit).map(|(_, t)| t).collect()
}

pub fn search_tags(query: &str, category: Option<&str>, limit: usize) -> Vec<DanbooruTag> {
    let q = query
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-'], "_");
    let cap = limit.clamp(1, 100);
    let idx = index();

    let mut prefix_hits: Vec<&TagEntry> = Vec::with_capacity(cap);
    let mut contains_hits: Vec<&TagEntry> = Vec::new();

    for tag in &idx.list {
        if let Some(cat) = category {
            if !cat.is_empty() && !tag.category.eq_ignore_ascii_case(cat) {
                continue;
            }
        }
        if q.is_empty() || tag.name.starts_with(&q) {
            prefix_hits.push(tag);
            if prefix_hits.len() >= cap {
                break;
            }
        } else if contains_hits.len() < cap && tag.name.contains(&q) {
            contains_hits.push(tag);
        }
    }

    let rem = cap.saturating_sub(prefix_hits.len());
    let mut results: Vec<&TagEntry> = prefix_hits
        .into_iter()
        .chain(contains_hits.into_iter().take(rem))
        .collect();

    if results.len() < cap && !q.is_empty() {
        let seen: HashSet<&str> = results.iter().map(|t| t.name).collect();
        let extra = fuzzy_token_hits(idx, &q, category, &seen, cap - results.len());
        results.extend(extra);
    }

    results.into_iter().map(TagEntry::to_dto).collect()
}

pub fn search_tags_batch(
    queries: &[String],
    category: Option<&str>,
    limit: usize,
) -> BTreeMap<String, Vec<DanbooruTag>> {
    let mut out = BTreeMap::new();
    for q in queries {
        let trimmed = q.trim();
        if !trimmed.is_empty() && !out.contains_key(trimmed) {
            out.insert(trimmed.to_string(), search_tags(trimmed, category, limit));
        }
    }
    out
}

pub fn validate_tags(tags: &[String]) -> Vec<TagValidation> {
    let idx = index();
    tags.iter()
        .map(|raw| {
            let norm = raw
                .trim()
                .to_ascii_lowercase()
                .replace([' ', '-'], "_");
            if let Some(&pos) = idx.by_name.get(norm.as_str()) {
                let found = &idx.list[pos];
                TagValidation {
                    tag: raw.clone(),
                    status: "valid".into(),
                    count: Some(found.count),
                    category: Some(found.category.to_string()),
                    suggestions: Vec::new(),
                }
            } else {
                let mut suggestions: Vec<String> = Vec::new();
                let seen = HashSet::new();
                for hit in fuzzy_token_hits(idx, &norm, None, &seen, 5) {
                    suggestions.push(hit.name.to_string());
                }
                for hit in search_tags(&norm, None, 5) {
                    if suggestions.len() >= 5 {
                        break;
                    }
                    if !suggestions.contains(&hit.name) {
                        suggestions.push(hit.name);
                    }
                }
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
    fn finds_common_tags_and_suggests_reversed_or_plural_variants() {
        let hits = search_tags("long_hair", None, 5);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].name, "long_hair");

        let checked = validate_tags(&[
            "hair_long".to_string(),
            "ponytails".to_string(),
        ]);
        assert_eq!(checked[0].status, "unknown");
        assert!(checked[0].suggestions.contains(&"long_hair".to_string()));
        assert_eq!(checked[1].status, "unknown");
        assert!(checked[1].suggestions.contains(&"ponytail".to_string()));
    }
}
