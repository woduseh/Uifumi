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
    parts: Vec<&'static str>,
    stems: Vec<String>,
    alnum: String,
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
    by_alnum: HashMap<String, Vec<usize>>,
    by_stem: HashMap<String, Vec<usize>>,
    sorted_parts: Vec<(&'static str, Vec<usize>)>,
}

fn alnum_key(s: &str) -> String {
    s.bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(|b| b.to_ascii_lowercase() as char)
        .collect()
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
            let mut parts_iter = line.split(',');
            let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
                parts_iter.next(),
                parts_iter.next(),
                parts_iter.next(),
                parts_iter.next(),
            ) else {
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
            let parts: Vec<&'static str> = name.split('_').filter(|s| !s.is_empty()).collect();
            let stems: Vec<String> = parts.iter().map(|p| stem_token(p)).collect();
            let alnum = alnum_key(name);
            list.push(TagEntry {
                id,
                name,
                category: category_name(cat_id),
                count,
                parts,
                stems,
                alnum,
            });
        }
        list.sort_by_key(|a| std::cmp::Reverse(a.count));
        let mut by_name = HashMap::with_capacity(list.len());
        let mut by_alnum: HashMap<String, Vec<usize>> = HashMap::with_capacity(list.len());
        let mut by_stem: HashMap<String, Vec<usize>> = HashMap::with_capacity(list.len());
        let mut by_part: HashMap<&'static str, Vec<usize>> = HashMap::with_capacity(list.len());
        for (idx, tag) in list.iter().enumerate() {
            by_name.insert(tag.name, idx);
            if !tag.alnum.is_empty() {
                by_alnum.entry(tag.alnum.clone()).or_default().push(idx);
            }
            for s in &tag.stems {
                let entry = by_stem.entry(s.clone()).or_default();
                if entry.last() != Some(&idx) {
                    entry.push(idx);
                }
            }
            for &p in &tag.parts {
                let entry = by_part.entry(p).or_default();
                if entry.last() != Some(&idx) {
                    entry.push(idx);
                }
            }
        }
        let mut sorted_parts: Vec<(&'static str, Vec<usize>)> = by_part.into_iter().collect();
        sorted_parts.sort_unstable_by_key(|(part, _)| *part);
        TagIndex {
            list,
            by_name,
            by_alnum,
            by_stem,
            sorted_parts,
        }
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

    let mut candidate_ids: Vec<usize> = Vec::new();
    for qs in &q_stems {
        if let Some(ids) = idx.by_stem.get(qs.as_str()) {
            candidate_ids.extend_from_slice(ids);
        }
        let start = idx.sorted_parts.partition_point(|(part, _)| *part < qs.as_str());
        for (part, ids) in &idx.sorted_parts[start..] {
            if !part.starts_with(qs.as_str()) {
                break;
            }
            candidate_ids.extend_from_slice(ids);
        }
    }
    candidate_ids.sort_unstable();
    candidate_ids.dedup();

    let min_req = if q_stems.len() >= 2 { 2 } else { 1 };
    let mut scored: Vec<((usize, bool, u64), &'a TagEntry)> = Vec::new();
    let mut used = vec![false; q_stems.len()];

    for tag_idx in candidate_ids {
        let tag = &idx.list[tag_idx];
        if exclude.contains(tag.name) {
            continue;
        }
        if let Some(cat) = category {
            if !cat.is_empty() && !tag.category.eq_ignore_ascii_case(cat) {
                continue;
            }
        }
        used.fill(false);
        let mut matched = 0usize;
        for (raw_part, t_stem) in tag.parts.iter().zip(tag.stems.iter()) {
            if let Some((qi, _)) = q_stems.iter().enumerate().find(|(i, qs)| {
                !used[*i] && (qs.as_str() == t_stem.as_str() || raw_part.starts_with(qs.as_str()))
            }) {
                used[qi] = true;
                matched += 1;
            }
        }
        if matched >= min_req {
            let exact_len = matched == q_stems.len() && tag.parts.len() == q_stems.len();
            scored.push(((matched, exact_len, tag.count), tag));
        }
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().take(limit).map(|(_, t)| t).collect()
}

pub fn search_tags(query: &str, category: Option<&str>, limit: usize) -> Vec<DanbooruTag> {
    let raw_lower = query.trim().to_ascii_lowercase().replace(' ', "_");
    let q = raw_lower.replace('-', "_");
    let cap = limit.clamp(1, 1000);
    let idx = index();

    let matches_cat = |tag: &TagEntry| -> bool {
        match category {
            Some(cat) if !cat.is_empty() => tag.category.eq_ignore_ascii_case(cat),
            _ => true,
        }
    };

    let mut prefix_hits: Vec<(usize, &TagEntry)> = Vec::with_capacity(cap);
    let mut contains_hits: Vec<(usize, &TagEntry)> = Vec::new();

    for (tag_idx, tag) in idx.list.iter().enumerate() {
        if !matches_cat(tag) {
            continue;
        }
        if q.is_empty() || tag.name.starts_with(&raw_lower) || tag.name.starts_with(&q) {
            prefix_hits.push((tag_idx, tag));
            if prefix_hits.len() >= cap {
                break;
            }
        } else if contains_hits.len() < cap
            && (tag.name.contains(&raw_lower) || tag.name.contains(&q))
        {
            contains_hits.push((tag_idx, tag));
        }
    }

    let rem = cap.saturating_sub(prefix_hits.len());
    let mut seen_indices: HashSet<usize> = HashSet::with_capacity(cap);
    let mut results: Vec<&TagEntry> = Vec::with_capacity(cap);
    for (tag_idx, tag) in prefix_hits
        .into_iter()
        .chain(contains_hits.into_iter().take(rem))
    {
        if seen_indices.insert(tag_idx) {
            results.push(tag);
        }
    }

    if results.len() < cap && !q.is_empty() {
        let q_alnum = alnum_key(query);
        if !q_alnum.is_empty() {
            if let Some(exact_ids) = idx.by_alnum.get(&q_alnum) {
                for &tag_idx in exact_ids {
                    if results.len() >= cap {
                        break;
                    }
                    let tag = &idx.list[tag_idx];
                    if matches_cat(tag) && seen_indices.insert(tag_idx) {
                        results.push(tag);
                    }
                }
            }
            if results.len() < cap {
                let mut alnum_prefix: Vec<(usize, &TagEntry)> = Vec::new();
                let mut alnum_contains: Vec<(usize, &TagEntry)> = Vec::new();
                let needed = cap - results.len();
                for (tag_idx, tag) in idx.list.iter().enumerate() {
                    if seen_indices.contains(&tag_idx) || !matches_cat(tag) || tag.alnum.is_empty()
                    {
                        continue;
                    }
                    if tag.alnum.starts_with(&q_alnum) {
                        alnum_prefix.push((tag_idx, tag));
                        if alnum_prefix.len() >= needed {
                            break;
                        }
                    } else if alnum_contains.len() < needed && tag.alnum.contains(&q_alnum) {
                        alnum_contains.push((tag_idx, tag));
                    }
                }
                for (tag_idx, tag) in alnum_prefix.into_iter().chain(alnum_contains) {
                    if results.len() >= cap {
                        break;
                    }
                    if seen_indices.insert(tag_idx) {
                        results.push(tag);
                    }
                }
            }
        }
    }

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
            let space_norm = raw.trim().to_ascii_lowercase().replace(' ', "_");
            let norm = space_norm.replace('-', "_");
            if let Some(&pos) = idx
                .by_name
                .get(space_norm.as_str())
                .or_else(|| idx.by_name.get(norm.as_str()))
            {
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
                let q_alnum = alnum_key(raw);
                if !q_alnum.is_empty() {
                    if let Some(exact_ids) = idx.by_alnum.get(&q_alnum) {
                        for &pos in exact_ids {
                            if suggestions.len() >= 5 {
                                break;
                            }
                            let cand = idx.list[pos].name.to_string();
                            if !suggestions.contains(&cand) {
                                suggestions.push(cand);
                            }
                        }
                    }
                }
                if suggestions.len() < 5 {
                    let seen = HashSet::new();
                    for hit in fuzzy_token_hits(idx, &norm, None, &seen, 5) {
                        if suggestions.len() >= 5 {
                            break;
                        }
                        if !suggestions.iter().any(|s| s == hit.name) {
                            suggestions.push(hit.name.to_string());
                        }
                    }
                }
                if suggestions.len() < 5 {
                    for hit in search_tags(raw, None, 5) {
                        if suggestions.len() >= 5 {
                            break;
                        }
                        if !suggestions.contains(&hit.name) {
                            suggestions.push(hit.name);
                        }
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

    #[test]
    fn matches_stripped_punctuation_anima_style_and_hyphenated_tags() {
        let riyo_hits = search_tags("riyo_lyomsnpmp_style", None, 5);
        assert!(!riyo_hits.is_empty());
        assert_eq!(riyo_hits[0].name, "riyo_(lyomsnpmp)_(style)");

        let alphes_hits = search_tags("alphes_style", None, 5);
        assert!(!alphes_hits.is_empty());
        assert_eq!(alphes_hits[0].name, "alphes_(style)");

        let hyphen_hits = search_tags("see_through", None, 5);
        assert!(!hyphen_hits.is_empty());
        assert_eq!(hyphen_hits[0].name, "see-through");

        let ar_hits = search_tags("ar_15", None, 5);
        assert!(!ar_hits.is_empty());
        assert_eq!(ar_hits[0].name, "ar-15");

        let checked = validate_tags(&[
            "riyo_lyomsnpmp_style".to_string(),
            "alphes_style".to_string(),
            "see_through".to_string(),
            "two_tone_hair".to_string(),
            "see-through".to_string(),
        ]);
        assert_eq!(checked[0].status, "unknown");
        assert_eq!(
            checked[0].suggestions.first().map(String::as_str),
            Some("riyo_(lyomsnpmp)_(style)")
        );
        assert_eq!(checked[1].status, "unknown");
        assert_eq!(
            checked[1].suggestions.first().map(String::as_str),
            Some("alphes_(style)")
        );
        assert_eq!(checked[2].status, "unknown");
        assert_eq!(
            checked[2].suggestions.first().map(String::as_str),
            Some("see-through")
        );
        assert_eq!(checked[3].status, "unknown");
        assert_eq!(
            checked[3].suggestions.first().map(String::as_str),
            Some("two-tone_hair")
        );
        assert_eq!(checked[4].status, "valid");
    }
}
