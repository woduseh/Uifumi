use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn slice<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start..self.end]
    }
}

#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self { line_starts }
    }

    pub fn line_col(&self, text: &str, byte_offset: usize) -> (usize, usize) {
        let mut clamped = byte_offset.min(text.len());
        let line_idx = self
            .line_starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        let line_start = self.line_starts[line_idx];
        while clamped > line_start && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        let col = text[line_start..clamped].chars().count() + 1;
        (line_idx + 1, col)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroSegment {
    pub span: Span,
    pub nodes: Vec<CbsNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CbsNode {
    Text {
        span: Span,
    },
    Comment {
        span: Span,
        closed: bool,
    },
    Block {
        kind: String,
        raw_head: String,
        open_span: Span,
        open_inner_span: Span,
        header_segments: Vec<MacroSegment>,
        then_body: Vec<CbsNode>,
        then_span: Span,
        else_span: Option<Span>,
        else_body: Option<Vec<CbsNode>>,
        else_body_span: Option<Span>,
        close_span: Option<Span>,
    },
    Macro {
        span: Span,
        inner_span: Span,
        segments: Vec<MacroSegment>,
        closed: bool,
    },
    StrayCloser {
        span: Span,
        inner_span: Span,
    },
    StrayElse {
        span: Span,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CbsIssue {
    pub code: String,
    pub severity: Severity,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub name: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CbsAssetRef {
    pub byte_offset: usize,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub raw_expr: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VarUsage {
    pub name: String,
    pub scope: String,
    pub access: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

#[derive(Debug, Clone, Default)]
pub struct CbsTextAnalysis {
    pub issues: Vec<CbsIssue>,
    pub usages: Vec<VarUsage>,
    pub asset_refs: Vec<CbsAssetRef>,
}

pub fn is_asset_cbs_macro(norm_func: &str) -> bool {
    matches!(
        norm_func,
        "raw"
            | "img"
            | "image"
            | "asset"
            | "bg"
            | "emotion"
            | "audio"
            | "video"
            | "bgm"
            | "path"
            | "source"
            | "videoimg"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CbsRefKind {
    ChatVar,
    TempVar,
    GlobalVar,
    Toggle,
}

impl CbsRefKind {
    pub(crate) fn scope_str(self) -> &'static str {
        match self {
            CbsRefKind::ChatVar => "chat",
            CbsRefKind::TempVar => "temp",
            CbsRefKind::GlobalVar | CbsRefKind::Toggle => "global",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CbsVarSpan<'a> {
    pub name: &'a str,
    pub span: Span,
    pub kind: CbsRefKind,
    pub access: &'static str,
}

pub fn line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let mut clamped = byte_offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let last_nl = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let col = prefix[last_nl..].chars().count() + 1;
    (line, col)
}

pub fn normalize_fn(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn find_matching_close(text: &str, open_end: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut depth = 1usize;
    let mut j = open_end;
    while j + 1 < len && depth > 0 {
        if bytes[j] == b'{' && bytes[j + 1] == b'{' {
            depth += 1;
            j += 2;
        } else if bytes[j] == b'}' && bytes[j + 1] == b'}' {
            depth -= 1;
            j += 2;
        } else {
            j += 1;
        }
    }
    (depth == 0).then_some(j)
}

fn classify_block_opener(trimmed_inner: &str) -> Option<(String, String)> {
    let after_hash = trimmed_inner
        .strip_prefix('#')
        .or_else(|| trimmed_inner.strip_prefix(":each").map(|_| "each"))?;
    let head = after_hash
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("");
    let norm = normalize_fn(head);
    let canonical = match norm.as_str() {
        "when" => "when",
        "if" | "ifpure" => "if",
        "each" => "each",
        "pure" | "puredisplay" => "puredisplay",
        "escape" => "escape",
        "code" => "code",
        "func" => "func",
        _ => return None,
    };
    Some((canonical.to_string(), head.to_string()))
}

fn is_block_closer_for(trimmed_inner: &str, expected_kind: &str) -> bool {
    let Some(rest) = trimmed_inner.strip_prefix('/') else {
        return false;
    };
    let norm = normalize_fn(rest);
    if norm.is_empty() {
        return true;
    }
    match expected_kind {
        "when" => norm == "when",
        "if" => norm == "if" || norm == "ifpure" || norm == "when",
        "each" => norm == "each",
        "puredisplay" => norm == "puredisplay" || norm == "pure",
        "escape" => norm == "escape",
        "code" => norm == "code",
        "func" => norm == "func",
        _ => false,
    }
}

fn is_else_tag(trimmed_inner: &str) -> bool {
    trimmed_inner.eq_ignore_ascii_case(":else")
        || trimmed_inner
            .get(..6)
            .map(|p| p.eq_ignore_ascii_case(":else "))
            .unwrap_or(false)
}

const MAX_CBS_PARSE_DEPTH: usize = 64;

pub fn split_segments(text: &str, range: Span) -> Vec<MacroSegment> {
    split_segments_depth(text, range, 0)
}

fn split_segments_depth(text: &str, range: Span, depth_level: usize) -> Vec<MacroSegment> {
    let slice = range.slice(text);
    let bytes = slice.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut depth = 0usize;
    let mut seg_start = 0usize;
    let mut i = 0usize;

    while i < len {
        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            depth += 1;
            i += 2;
        } else if i + 1 < len && bytes[i] == b'}' && bytes[i + 1] == b'}' && depth > 0 {
            depth -= 1;
            i += 2;
        } else if depth == 0 && i + 1 < len && bytes[i] == b':' && bytes[i + 1] == b':' {
            spans.push(Span {
                start: range.start + seg_start,
                end: range.start + i,
            });
            i += 2;
            seg_start = i;
        } else {
            i += 1;
        }
    }
    spans.push(Span {
        start: range.start + seg_start,
        end: range.end,
    });

    spans
        .into_iter()
        .map(|sp| MacroSegment {
            span: sp,
            nodes: parse_range(text, sp, depth_level + 1),
        })
        .collect()
}

struct BlockScanResult {
    then_span: Span,
    else_tag_span: Option<Span>,
    else_body_span: Option<Span>,
    close_span: Option<Span>,
    next_pos: usize,
}

fn scan_block_extent(
    text: &str,
    body_start: usize,
    limit: usize,
    kind: &str,
    allow_else: bool,
) -> BlockScanResult {
    let bytes = text.as_bytes();
    let mut i = body_start;
    let mut nested: Vec<String> = Vec::new();
    let mut else_tag: Option<Span> = None;

    while i + 1 < limit {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let Some(close_end) = find_matching_close(&text[..limit], i + 2) else {
                break;
            };
            let inner = text[i + 2..close_end - 2].trim();
            if !inner.starts_with("//") {
                if let Some((sub_kind, _)) = classify_block_opener(inner) {
                    nested.push(sub_kind);
                } else if nested.is_empty() && allow_else && else_tag.is_none() && is_else_tag(inner)
                {
                    else_tag = Some(Span {
                        start: i,
                        end: close_end,
                    });
                } else if inner.starts_with('/') {
                    if nested.is_empty() {
                        if is_block_closer_for(inner, kind) {
                            let close_sp = Span {
                                start: i,
                                end: close_end,
                            };
                            return match else_tag {
                                Some(et) => BlockScanResult {
                                    then_span: Span {
                                        start: body_start,
                                        end: et.start,
                                    },
                                    else_tag_span: Some(et),
                                    else_body_span: Some(Span {
                                        start: et.end,
                                        end: i,
                                    }),
                                    close_span: Some(close_sp),
                                    next_pos: close_end,
                                },
                                None => BlockScanResult {
                                    then_span: Span {
                                        start: body_start,
                                        end: i,
                                    },
                                    else_tag_span: None,
                                    else_body_span: None,
                                    close_span: Some(close_sp),
                                    next_pos: close_end,
                                },
                            };
                        }
                    } else if let Some(top) = nested.last() {
                        if is_block_closer_for(inner, top) {
                            nested.pop();
                        }
                    }
                }
            }
            i = close_end;
        } else {
            i += 1;
        }
    }

    match else_tag {
        Some(et) => BlockScanResult {
            then_span: Span {
                start: body_start,
                end: et.start,
            },
            else_tag_span: Some(et),
            else_body_span: Some(Span {
                start: et.end,
                end: limit,
            }),
            close_span: None,
            next_pos: limit,
        },
        None => BlockScanResult {
            then_span: Span {
                start: body_start,
                end: limit,
            },
            else_tag_span: None,
            else_body_span: None,
            close_span: None,
            next_pos: limit,
        },
    }
}

fn parse_range(text: &str, range: Span, depth_level: usize) -> Vec<CbsNode> {
    if depth_level >= MAX_CBS_PARSE_DEPTH {
        return if range.end > range.start {
            vec![CbsNode::Text { span: range }]
        } else {
            Vec::new()
        };
    }
    let bytes = text.as_bytes();
    let limit = range.end;
    let mut nodes = Vec::new();
    let mut i = range.start;
    let mut text_start = range.start;

    let flush_text = |nodes: &mut Vec<CbsNode>, start: usize, end: usize| {
        if end > start {
            nodes.push(CbsNode::Text {
                span: Span { start, end },
            });
        }
    };

    while i < limit {
        if i + 1 < limit && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            flush_text(&mut nodes, text_start, i);
            let open_pos = i;

            if i + 3 < limit && bytes[i + 2] == b'/' && bytes[i + 3] == b'/' {
                match find_matching_close(&text[..limit], i + 2) {
                    Some(close_end) => {
                        nodes.push(CbsNode::Comment {
                            span: Span {
                                start: open_pos,
                                end: close_end,
                            },
                            closed: true,
                        });
                        i = close_end;
                        text_start = i;
                        continue;
                    }
                    None => {
                        nodes.push(CbsNode::Comment {
                            span: Span {
                                start: open_pos,
                                end: limit,
                            },
                            closed: false,
                        });
                        return nodes;
                    }
                }
            }

            let Some(close_end) = find_matching_close(&text[..limit], i + 2) else {
                let inner_span = Span {
                    start: open_pos + 2,
                    end: limit,
                };
                nodes.push(CbsNode::Macro {
                    span: Span {
                        start: open_pos,
                        end: limit,
                    },
                    inner_span,
                    segments: Vec::new(),
                    closed: false,
                });
                return nodes;
            };

            let open_span = Span {
                start: open_pos,
                end: close_end,
            };
            let inner_span = Span {
                start: open_pos + 2,
                end: close_end - 2,
            };
            let trimmed = inner_span.slice(text).trim();

            if trimmed.starts_with('/') {
                nodes.push(CbsNode::StrayCloser {
                    span: open_span,
                    inner_span,
                });
                i = close_end;
                text_start = i;
                continue;
            }

            if is_else_tag(trimmed) {
                nodes.push(CbsNode::StrayElse { span: open_span });
                i = close_end;
                text_start = i;
                continue;
            }

            if let Some((kind, raw_head)) = classify_block_opener(trimmed) {
                let allow_else = matches!(kind.as_str(), "when" | "if");
                let extent = scan_block_extent(text, close_end, limit, &kind, allow_else);
                let header_segments = split_segments_depth(text, inner_span, depth_level + 1);
                let then_body = parse_range(text, extent.then_span, depth_level + 1);
                let else_body = extent
                    .else_body_span
                    .map(|sp| parse_range(text, sp, depth_level + 1));
                nodes.push(CbsNode::Block {
                    kind,
                    raw_head,
                    open_span,
                    open_inner_span: inner_span,
                    header_segments,
                    then_body,
                    then_span: extent.then_span,
                    else_span: extent.else_tag_span,
                    else_body,
                    else_body_span: extent.else_body_span,
                    close_span: extent.close_span,
                });
                i = extent.next_pos;
                text_start = i;
                continue;
            }

            let segments = split_segments_depth(text, inner_span, depth_level + 1);
            nodes.push(CbsNode::Macro {
                span: open_span,
                inner_span,
                segments,
                closed: true,
            });
            i = close_end;
            text_start = i;
        } else {
            let ch = text[i..limit].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }

    flush_text(&mut nodes, text_start, limit);
    nodes
}

pub fn parse_cbs_cst(text: &str) -> Vec<CbsNode> {
    parse_range(
        text,
        Span {
            start: 0,
            end: text.len(),
        },
        0,
    )
}

pub fn segment_is_plain_ident(seg: &MacroSegment) -> bool {
    seg.nodes.iter().all(|n| matches!(n, CbsNode::Text { .. }))
}

pub fn trimmed_subspan(text: &str, span: Span) -> Span {
    let raw = span.slice(text);
    let lead = raw.len() - raw.trim_start().len();
    let trail = raw.len() - raw.trim_end().len();
    let start = span.start + lead;
    let end = span.end.saturating_sub(trail).max(start);
    Span { start, end }
}

pub fn find_calc_dollar_vars(text: &str, span: Span) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    let slice = span.slice(text);
    let mut i = 0usize;
    while i < slice.len() {
        let ch = slice[i..].chars().next().unwrap();
        if ch == '$' {
            let var_start = i + 1;
            let mut j = var_start;
            while j < slice.len() {
                let c = slice[j..].chars().next().unwrap();
                if c.is_alphanumeric() || c == '_' {
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            if j > var_start {
                let sp = Span {
                    start: span.start + var_start,
                    end: span.start + j,
                };
                out.push((sp.slice(text).to_string(), sp));
                i = j;
                continue;
            }
        }
        i += ch.len_utf8();
    }
    out
}

fn is_when_binary_op(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "is" | "isnot" | "vis" | "visnot" | "tis" | "tisnot" | ">" | "<" | ">=" | "<=" | "==" | "!="
    )
}

pub(crate) fn collect_when_header_refs<'a>(
    text: &'a str,
    segments: &[MacroSegment],
    out: &mut Vec<CbsVarSpan<'a>>,
) {
    if segments.len() < 2 {
        return;
    }
    let cond_segs = &segments[1..];
    let mut idx = 0usize;
    while idx < cond_segs.len() {
        let tok = cond_segs[idx].span.slice(text).trim();
        if tok.eq_ignore_ascii_case("keep")
            || tok.eq_ignore_ascii_case("legacy")
            || tok.eq_ignore_ascii_case("and")
            || tok.eq_ignore_ascii_case("or")
            || tok.eq_ignore_ascii_case("not")
        {
            idx += 1;
            continue;
        }
        if idx + 2 < cond_segs.len() {
            let op = cond_segs[idx + 1].span.slice(text).trim();
            if is_when_binary_op(op) {
                let binary_kind =
                    if op.eq_ignore_ascii_case("vis") || op.eq_ignore_ascii_case("visnot") {
                        Some(CbsRefKind::ChatVar)
                    } else if op.eq_ignore_ascii_case("tis") || op.eq_ignore_ascii_case("tisnot") {
                        Some(CbsRefKind::Toggle)
                    } else {
                        None
                    };
                if let Some(kind) = binary_kind {
                    let lhs_seg = &cond_segs[idx];
                    let lhs_sp = trimmed_subspan(text, lhs_seg.span);
                    let name = lhs_sp.slice(text);
                    if segment_is_plain_ident(lhs_seg) && !name.is_empty() {
                        out.push(CbsVarSpan {
                            name,
                            span: lhs_sp,
                            kind,
                            access: "read",
                        });
                    }
                }
                idx += 3;
                continue;
            }
        }
        let unary_kind = if tok.eq_ignore_ascii_case("var") {
            Some(CbsRefKind::ChatVar)
        } else if tok.eq_ignore_ascii_case("toggle") {
            Some(CbsRefKind::Toggle)
        } else {
            None
        };
        if let Some(kind) = unary_kind {
            if idx + 1 < cond_segs.len() {
                let name_seg = &cond_segs[idx + 1];
                let name_sp = trimmed_subspan(text, name_seg.span);
                let name = name_sp.slice(text);
                if segment_is_plain_ident(name_seg) && !name.is_empty() {
                    out.push(CbsVarSpan {
                        name,
                        span: name_sp,
                        kind,
                        access: "read",
                    });
                }
                idx += 2;
                continue;
            }
        }
        idx += 1;
    }
}

pub(crate) fn collect_macro_var_refs<'a>(
    text: &'a str,
    segments: &[MacroSegment],
    out: &mut Vec<CbsVarSpan<'a>>,
) {
    if segments.len() < 2 {
        return;
    }
    let func = normalize_fn(segments[0].span.slice(text));
    if func == "calc" {
        for seg in &segments[1..] {
            for sub in &seg.nodes {
                if let CbsNode::Text { span: tsp } = sub {
                    for (_, vsp) in find_calc_dollar_vars(text, *tsp) {
                        out.push(CbsVarSpan {
                            name: vsp.slice(text),
                            span: vsp,
                            kind: CbsRefKind::ChatVar,
                            access: "read",
                        });
                    }
                }
            }
        }
        return;
    }
    let meta = match func.as_str() {
        "getvar" | "var" => Some((CbsRefKind::ChatVar, "read")),
        "setvar" | "setdefaultvar" | "declare" => Some((CbsRefKind::ChatVar, "write")),
        "addvar" => Some((CbsRefKind::ChatVar, "update")),
        "gettempvar" | "tempvar" => Some((CbsRefKind::TempVar, "read")),
        "settempvar" => Some((CbsRefKind::TempVar, "write")),
        "getglobalvar" => Some((CbsRefKind::GlobalVar, "read")),
        _ => None,
    };
    if let Some((kind, access)) = meta {
        let arg1 = &segments[1];
        let arg_sp = trimmed_subspan(text, arg1.span);
        let name = arg_sp.slice(text);
        if segment_is_plain_ident(arg1) && !name.is_empty() {
            out.push(CbsVarSpan {
                name,
                span: arg_sp,
                kind,
                access,
            });
        }
    }
}

pub(crate) fn collect_cbs_var_spans<'a>(
    text: &'a str,
    nodes: &[CbsNode],
    out: &mut Vec<CbsVarSpan<'a>>,
) {
    for node in nodes {
        match node {
            CbsNode::Text { .. }
            | CbsNode::Comment { .. }
            | CbsNode::StrayCloser { .. }
            | CbsNode::StrayElse { .. } => {}
            CbsNode::Block {
                kind,
                header_segments,
                then_body,
                else_body,
                ..
            } => {
                if matches!(kind.as_str(), "when" | "if") {
                    collect_when_header_refs(text, header_segments, out);
                }
                for seg in header_segments {
                    collect_cbs_var_spans(text, &seg.nodes, out);
                }
                collect_cbs_var_spans(text, then_body, out);
                if let Some(eb) = else_body {
                    collect_cbs_var_spans(text, eb, out);
                }
            }
            CbsNode::Macro {
                segments, closed, ..
            } => {
                if !closed {
                    continue;
                }
                collect_macro_var_refs(text, segments, out);
                for seg in segments {
                    collect_cbs_var_spans(text, &seg.nodes, out);
                }
            }
        }
    }
}

fn push_var_usages(
    text: &str,
    line_index: &LineIndex,
    refs: &[CbsVarSpan<'_>],
    out: &mut Vec<VarUsage>,
) {
    for r in refs {
        let (line, column) = line_index.line_col(text, r.span.start);
        let (end_line, end_column) = line_index.line_col(text, r.span.end);
        out.push(VarUsage {
            name: r.name.to_string(),
            scope: r.kind.scope_str().into(),
            access: r.access.into(),
            line,
            column,
            end_line,
            end_column,
        });
    }
}

fn analyze_nodes(
    text: &str,
    line_index: &LineIndex,
    nodes: &[CbsNode],
    in_cond_block: bool,
    out: &mut CbsTextAnalysis,
) {
    let mut local_refs = Vec::new();
    for node in nodes {
        match node {
            CbsNode::Text { .. } => {}
            CbsNode::Comment { span, closed } => {
                if !closed {
                    let (line, column) = line_index.line_col(text, span.start);
                    let (end_line, end_column) = line_index.line_col(text, span.end);
                    out.issues.push(CbsIssue {
                        code: "cbs.unclosed-call".into(),
                        severity: Severity::Error,
                        line,
                        column,
                        end_line,
                        end_column,
                        name: Some("//".into()),
                        message: "CBS 주석({{// ...)이 닫히지 않았습니다.".into(),
                    });
                }
            }
            CbsNode::StrayCloser { span, inner_span } => {
                let (line, column) = line_index.line_col(text, span.start);
                let (end_line, end_column) = line_index.line_col(text, span.end);
                out.issues.push(CbsIssue {
                    code: "cbs.stray-closer".into(),
                    severity: Severity::Error,
                    line,
                    column,
                    end_line,
                    end_column,
                    name: Some(inner_span.slice(text).trim().to_string()),
                    message: "대응하는 시작 블록 없이 닫는 태그가 등장했습니다.".into(),
                });
            }
            CbsNode::StrayElse { span } => {
                let (line, column) = line_index.line_col(text, span.start);
                let (end_line, end_column) = line_index.line_col(text, span.end);
                out.issues.push(CbsIssue {
                    code: "cbs.else-outside-when".into(),
                    severity: Severity::Warning,
                    line,
                    column,
                    end_line,
                    end_column,
                    name: Some(":else".into()),
                    message: "{{:else}}는 {{#when}} 블록 안에서만 의미가 있습니다.".into(),
                });
            }
            CbsNode::Block {
                kind,
                open_span,
                header_segments,
                then_body,
                else_span,
                else_body,
                close_span,
                ..
            } => {
                let is_cond = matches!(kind.as_str(), "when" | "if");
                if is_cond {
                    local_refs.clear();
                    collect_when_header_refs(text, header_segments, &mut local_refs);
                    push_var_usages(text, line_index, &local_refs, &mut out.usages);
                    if let (Some(et), Some(cs)) = (else_span, close_span) {
                        let (open_line, _) = line_index.line_col(text, open_span.start);
                        let (close_line, _) = line_index.line_col(text, cs.start);
                        if open_line != close_line {
                            let line_start =
                                text[..et.start].rfind('\n').map(|p| p + 1).unwrap_or(0);
                            let line_end = text[et.end..]
                                .find('\n')
                                .map(|p| et.end + p)
                                .unwrap_or(text.len());
                            let before = text[line_start..et.start]
                                .trim_matches(|c| c == ' ' || c == '\t' || c == '\r');
                            let after = text[et.end..line_end]
                                .trim_matches(|c| c == ' ' || c == '\t' || c == '\r');
                            let structural_chain = (!before.is_empty()
                                && before.ends_with("}}")
                                && before.contains("{{/"))
                                || (!after.is_empty() && after.starts_with("{{#"));
                            if (!before.is_empty() || !after.is_empty()) && !structural_chain {
                                let (else_line, else_col) = line_index.line_col(text, et.start);
                                let (end_line, end_column) = line_index.line_col(text, et.end);
                                out.issues.push(CbsIssue {
                                    code: "cbs.multiline-inline-else".into(),
                                    severity: Severity::Warning,
                                    line: else_line,
                                    column: else_col,
                                    end_line,
                                    end_column,
                                    name: Some(":else".into()),
                                    message: "여러 줄 {{#when}} 블록 내부의 {{:else}}가 일반 텍스트와 같은 줄에 있으면 RisuAI 파서에서 분기가 깨질 수 있습니다. {{:else}}를 단독 줄로 분리하세요.".into(),
                                });
                            }
                        }
                    }
                }
                for seg in header_segments {
                    analyze_nodes(text, line_index, &seg.nodes, in_cond_block, out);
                }
                analyze_nodes(text, line_index, then_body, is_cond || in_cond_block, out);
                if let Some(eb) = else_body {
                    analyze_nodes(text, line_index, eb, is_cond || in_cond_block, out);
                }
                if close_span.is_none() {
                    let (line, column) = line_index.line_col(text, open_span.start);
                    let (end_line, end_column) = line_index.line_col(text, open_span.end);
                    out.issues.push(CbsIssue {
                        code: "cbs.unclosed-block".into(),
                        severity: Severity::Error,
                        line,
                        column,
                        end_line,
                        end_column,
                        name: Some(format!("#{kind}")),
                        message: format!("{{{{#{kind}}}}} 블록이 {{{{/}}}}로 닫히지 않았습니다."),
                    });
                }
            }
            CbsNode::Macro {
                span,
                segments,
                closed,
                ..
            } => {
                if !closed {
                    let (line, column) = line_index.line_col(text, span.start);
                    let (end_line, end_column) = line_index.line_col(text, span.end);
                    out.issues.push(CbsIssue {
                        code: "cbs.unclosed-call".into(),
                        severity: Severity::Error,
                        line,
                        column,
                        end_line,
                        end_column,
                        name: None,
                        message: "열린 {{ 표현식이 }}로 닫히지 않았습니다.".into(),
                    });
                    continue;
                }
                if in_cond_block && segments.len() == 1 && segment_is_plain_ident(&segments[0]) {
                    let tok = segments[0].span.slice(text).trim();
                    if tok.eq_ignore_ascii_case("else") {
                        let (line, column) = line_index.line_col(text, span.start);
                        let (end_line, end_column) = line_index.line_col(text, span.end);
                        out.issues.push(CbsIssue {
                            code: "cbs.bare-else-without-colon".into(),
                            severity: Severity::Warning,
                            line,
                            column,
                            end_line,
                            end_column,
                            name: Some("else".into()),
                            message: "CBS 조건 블록의 else 분기는 선행 콜론('{{:else}}')이 필요합니다(콜론 없는 '{{else}}'는 무시됩니다).".into(),
                        });
                    }
                }
                if segments.len() >= 2 && segment_is_plain_ident(&segments[0]) {
                    let norm_fn = normalize_fn(segments[0].span.slice(text));
                    if is_asset_cbs_macro(&norm_fn) && segment_is_plain_ident(&segments[1]) {
                        let target = segments[1].span.slice(text).trim();
                        if !target.is_empty() {
                            let (line, column) = line_index.line_col(text, span.start);
                            let (end_line, end_column) = line_index.line_col(text, span.end);
                            out.asset_refs.push(CbsAssetRef {
                                byte_offset: span.start,
                                line,
                                column,
                                end_line,
                                end_column,
                                raw_expr: span.slice(text).to_string(),
                                target: target.to_string(),
                            });
                        }
                    }
                }
                local_refs.clear();
                collect_macro_var_refs(text, segments, &mut local_refs);
                push_var_usages(text, line_index, &local_refs, &mut out.usages);
                for seg in segments {
                    analyze_nodes(text, line_index, &seg.nodes, in_cond_block, out);
                }
            }
        }
    }
}

pub(crate) fn analyze_cbs_with_cst(text: &str) -> (CbsTextAnalysis, Vec<CbsNode>, LineIndex) {
    let nodes = parse_cbs_cst(text);
    let line_index = LineIndex::new(text);
    let mut out = CbsTextAnalysis::default();
    analyze_nodes(text, &line_index, &nodes, false, &mut out);
    (out, nodes, line_index)
}

pub fn analyze_cbs(text: &str) -> CbsTextAnalysis {
    analyze_cbs_with_cst(text).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unclosed_block_and_vars() {
        let src = "{{// {{getvar::ignored_comment_var}} }}\n{{setvar::hp::100}}\n{{#when::{{getvar::hp}}}}\n{{calc::$mp + 1}}";
        let res = analyze_cbs(src);
        assert!(res.issues.iter().any(|i| i.code == "cbs.unclosed-block"));
        assert!(!res
            .usages
            .iter()
            .any(|u| u.name == "ignored_comment_var"));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "hp" && u.access == "write"));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "hp" && u.access == "read"));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "mp" && u.access == "read"));
    }

    #[test]
    fn line_index_matches_linear_line_col_on_multibyte_text() {
        let text = "첫줄\n둘째 줄 {{getvar::hp}}\n셋째\n";
        let idx = LineIndex::new(text);
        for (offset, _) in text.char_indices() {
            assert_eq!(idx.line_col(text, offset), line_col(text, offset));
        }
        assert_eq!(idx.line_col(text, text.len()), line_col(text, text.len()));
    }

    #[test]
    fn collects_toggle_and_stray_error_diagnostics() {
        let src = "{{:else}}\n{{/when}}\n{{#when::hud::tis::1}}{{#when::toggle::bgm}}ok{{/when}}{{/when}}\n{{unclosed";
        let res = analyze_cbs(src);
        assert!(res
            .issues
            .iter()
            .any(|i| i.code == "cbs.else-outside-when" && i.line == 1));
        assert!(res
            .issues
            .iter()
            .any(|i| i.code == "cbs.stray-closer" && i.line == 2));
        assert!(res
            .issues
            .iter()
            .any(|i| i.code == "cbs.unclosed-call" && i.line == 4));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "hud" && u.scope == "global"));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "bgm" && u.scope == "global"));
    }

    #[test]
    fn warns_on_multiline_inline_else_but_allows_single_line_and_standalone() {
        let ok_single = "{{#when::a::vis::1}}yes{{:else}}no{{/when}}";
        let ok_multi = "{{#when::a::vis::1}}\nyes\n{{:else}}\nno\n{{/when}}";
        let bad_multi = "{{#when::a::vis::1}}\nyes{{:else}}no\n{{/when}}";
        assert!(!analyze_cbs(ok_single)
            .issues
            .iter()
            .any(|i| i.code == "cbs.multiline-inline-else"));
        assert!(!analyze_cbs(ok_multi)
            .issues
            .iter()
            .any(|i| i.code == "cbs.multiline-inline-else"));
        assert!(analyze_cbs(bad_multi)
            .issues
            .iter()
            .any(|i| i.code == "cbs.multiline-inline-else" && i.line == 2));
    }

    #[test]
    fn detects_bare_else_and_avoids_rhs_var_keyword_false_positive() {
        let src = "{{#when::{{getvar::mode}}::is::toggle::and::flag::vis::1}}yes{{else}}no{{/when}}";
        let res = analyze_cbs(src);
        assert!(res
            .issues
            .iter()
            .any(|i| i.code == "cbs.bare-else-without-colon"));
        let names: Vec<&str> = res.usages.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, vec!["flag", "mode"]);
    }
}
