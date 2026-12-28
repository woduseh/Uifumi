use crate::{
    assets::{AssetImportReport, UploadedAssetBytes, WebpOptimizeReport},
    cbs::Severity,
    diagnose::{DiagnosisReport, DiagnosticFinding, VarLocation},
    diff::{DiffFileEntry, DiffReport, DiffStatus},
    doctor::{RoundtripDrift, RoundtripReport},
    lua_eval::TriggerTrace,
    refactor::{AssetRenameReport, RenameScope, VarRenameReport},
    session::{
        DiagnoseParams, DiffParams, DoctorParams, FindLinkedWorkspaceParams, InitParams,
        InspectPathParams, ManageAssetsParams, OpenInOsParams, PackParams, PatchWorkspaceParams,
        PatchWorkspaceResponse, ReloadPathsParams, RenameVarParams, ResolvedFilePath, RpcRequest,
        RunTestsParams, SaveParams, SimSingleRegexParams, SimulateParams, UimoriListParams,
        UimoriPullParams, UimoriPushParams, UnpackParams, WorkspaceDirParams,
    },
    simulate::{
        ActivatedLore, CompiledPromptMessage, SimChatMessage, SimulateRequest, SimulateResult,
        SimulatedPromptBlock,
    },
    test_runner::{ScenarioRunReport, TestSuiteReport, TurnRunReport},
    uimori::{
        PersonaSync, UimoriDeepLink, UimoriLibraryItem, UimoriLinkState, UimoriPullRequest,
        UimoriPullResult, UimoriPushRequest, UimoriPushResult, UnsupportedFinding,
    },
    workspace::{
        ArtifactKind, AssetEntry, CharacterOnboarding, GreetingItem, LorebookItem, LuaTriggerItem,
        OnboardingOption, OnboardingQuestion, PackReport, PromptBlockItem, RegexItem,
        RootTextField, SaveConflict, WorkspaceDocument, WorkspaceManifest, WorkspacePatch,
        WorkspaceSummary,
    },
};
use std::{env, fs, path::PathBuf};
use ts_rs::TS;

fn split_top_level_fields(inner: &str) -> Vec<&str> {
    let mut fields = Vec::new();
    let mut angle = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut paren = 0usize;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '<' => angle += 1,
            '>' => angle = angle.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            ',' if angle == 0 && bracket == 0 && brace == 0 && paren == 0 => {
                let seg = inner[start..idx].trim();
                if !seg.is_empty() {
                    fields.push(seg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        fields.push(tail);
    }
    fields
}

fn is_single_object_type(rhs_body: &str) -> bool {
    if !rhs_body.starts_with('{') || !rhs_body.ends_with('}') {
        return false;
    }
    let mut depth = 0usize;
    for (idx, ch) in rhs_body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + ch.len_utf8() < rhs_body.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn split_top_level_union(rhs_body: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut angle = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut paren = 0usize;
    let mut start = 0usize;
    for (idx, ch) in rhs_body.char_indices() {
        match ch {
            '<' => angle += 1,
            '>' => angle = angle.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '|' if angle == 0 && bracket == 0 && brace == 0 && paren == 0 => {
                let seg = rhs_body[start..idx].trim();
                if !seg.is_empty() {
                    parts.push(seg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = rhs_body[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn unquote_ident_key(field: &str) -> String {
    let trimmed = field.trim().trim_end_matches(';').trim_end_matches(',');
    if let Some((raw_k, raw_v)) = trimmed.split_once(':') {
        let k = raw_k.trim();
        if let Some(inner) = k.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            if !inner.is_empty()
                && inner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return format!("{inner}:{}", raw_v);
            }
        }
    }
    trimmed.to_string()
}

fn format_union_member(member: &str) -> String {
    let trimmed = member.trim();
    if is_single_object_type(trimmed) {
        let inner = &trimmed[1..trimmed.len() - 1];
        let fields: Vec<String> = split_top_level_fields(inner)
            .into_iter()
            .map(unquote_ident_key)
            .collect();
        let single_line = format!("{{ {} }}", fields.join("; "));
        if single_line.len() + 4 <= 100 {
            return single_line;
        }
        let mut out = String::from("{\n");
        for f in fields {
            out.push_str("      ");
            out.push_str(&f);
            out.push_str(";\n");
        }
        out.push_str("    }");
        return out;
    }
    trimmed.to_string()
}

fn format_biome_friendly(decl: &str) -> String {
    let single_quoted = decl.trim().replace('"', "'");
    if let Some(rest) = single_quoted.strip_prefix("export type ") {
        if let Some((name, rhs)) = rest.split_once(" = ") {
            let rhs_body = rhs.trim().trim_end_matches(';').trim();
            if is_single_object_type(rhs_body) {
                let inner = &rhs_body[1..rhs_body.len() - 1];
                let fields = split_top_level_fields(inner);
                let mut out = format!("export interface {} {{\n", name.trim());
                for field in fields {
                    let clean = unquote_ident_key(field);
                    out.push_str("  ");
                    out.push_str(&clean);
                    out.push_str(";\n");
                }
                out.push('}');
                return out;
            }
            let union_parts = split_top_level_union(rhs_body);
            if union_parts.len() > 1 {
                let formatted_parts: Vec<String> =
                    union_parts.iter().map(|m| format_union_member(m)).collect();
                let one_line = format!("export type {} = {};", name.trim(), formatted_parts.join(" | "));
                if one_line.len() <= 100 && !one_line.contains('\n') {
                    return one_line;
                }
                let mut out = format!("export type {} =\n", name.trim());
                for (i, part) in formatted_parts.iter().enumerate() {
                    out.push_str("  | ");
                    out.push_str(part);
                    if i + 1 == formatted_parts.len() {
                        out.push(';');
                    } else {
                        out.push('\n');
                    }
                }
                return out;
            }
        }
    }
    if single_quoted.ends_with(';') {
        single_quoted
    } else {
        format!("{single_quoted};")
    }
}

fn push_decl<T: TS>(entries: &mut Vec<(String, String)>) {
    let cfg = ts_rs::Config::default();
    let name = T::name(&cfg);
    let raw = format!("export {}", T::decl(&cfg));
    entries.push((name, format_biome_friendly(&raw)));
}

fn render_generated_types() -> String {
    let mut entries = Vec::new();
    push_decl::<ActivatedLore>(&mut entries);
    push_decl::<ArtifactKind>(&mut entries);
    push_decl::<AssetEntry>(&mut entries);
    push_decl::<AssetImportReport>(&mut entries);
    push_decl::<AssetRenameReport>(&mut entries);
    push_decl::<CharacterOnboarding>(&mut entries);
    push_decl::<CompiledPromptMessage>(&mut entries);
    push_decl::<DiagnoseParams>(&mut entries);
    push_decl::<DiagnosisReport>(&mut entries);
    push_decl::<DiagnosticFinding>(&mut entries);
    push_decl::<DiffFileEntry>(&mut entries);
    push_decl::<DiffParams>(&mut entries);
    push_decl::<DiffReport>(&mut entries);
    push_decl::<DiffStatus>(&mut entries);
    push_decl::<DoctorParams>(&mut entries);
    push_decl::<FindLinkedWorkspaceParams>(&mut entries);
    push_decl::<GreetingItem>(&mut entries);
    push_decl::<InitParams>(&mut entries);
    push_decl::<InspectPathParams>(&mut entries);
    push_decl::<LorebookItem>(&mut entries);
    push_decl::<LuaTriggerItem>(&mut entries);
    push_decl::<ManageAssetsParams>(&mut entries);
    push_decl::<OnboardingOption>(&mut entries);
    push_decl::<OnboardingQuestion>(&mut entries);
    push_decl::<OpenInOsParams>(&mut entries);
    push_decl::<PackParams>(&mut entries);
    push_decl::<PackReport>(&mut entries);
    push_decl::<PatchWorkspaceParams>(&mut entries);
    push_decl::<PatchWorkspaceResponse>(&mut entries);
    push_decl::<PromptBlockItem>(&mut entries);
    push_decl::<RegexItem>(&mut entries);
    push_decl::<ReloadPathsParams>(&mut entries);
    push_decl::<RenameScope>(&mut entries);
    push_decl::<RenameVarParams>(&mut entries);
    push_decl::<ResolvedFilePath>(&mut entries);
    push_decl::<RootTextField>(&mut entries);
    push_decl::<RoundtripDrift>(&mut entries);
    push_decl::<RoundtripReport>(&mut entries);
    push_decl::<RpcRequest>(&mut entries);
    push_decl::<RunTestsParams>(&mut entries);
    push_decl::<SaveConflict>(&mut entries);
    push_decl::<SaveParams>(&mut entries);
    push_decl::<ScenarioRunReport>(&mut entries);
    push_decl::<Severity>(&mut entries);
    push_decl::<SimChatMessage>(&mut entries);
    push_decl::<SimSingleRegexParams>(&mut entries);
    push_decl::<SimulateParams>(&mut entries);
    push_decl::<SimulateRequest>(&mut entries);
    push_decl::<SimulateResult>(&mut entries);
    push_decl::<SimulatedPromptBlock>(&mut entries);
    push_decl::<TestSuiteReport>(&mut entries);
    push_decl::<TriggerTrace>(&mut entries);
    push_decl::<TurnRunReport>(&mut entries);
    push_decl::<UimoriDeepLink>(&mut entries);
    push_decl::<UimoriLibraryItem>(&mut entries);
    push_decl::<PersonaSync>(&mut entries);
    push_decl::<UnsupportedFinding>(&mut entries);
    push_decl::<UimoriLinkState>(&mut entries);
    push_decl::<UimoriListParams>(&mut entries);
    push_decl::<UimoriPullParams>(&mut entries);
    push_decl::<UimoriPullRequest>(&mut entries);
    push_decl::<UimoriPullResult>(&mut entries);
    push_decl::<UimoriPushParams>(&mut entries);
    push_decl::<UimoriPushRequest>(&mut entries);
    push_decl::<UimoriPushResult>(&mut entries);
    push_decl::<UnpackParams>(&mut entries);
    push_decl::<UploadedAssetBytes>(&mut entries);
    push_decl::<VarLocation>(&mut entries);
    push_decl::<VarRenameReport>(&mut entries);
    push_decl::<WebpOptimizeReport>(&mut entries);
    push_decl::<WorkspaceDirParams>(&mut entries);
    push_decl::<WorkspaceDocument>(&mut entries);
    push_decl::<WorkspaceManifest>(&mut entries);
    push_decl::<WorkspacePatch>(&mut entries);
    push_decl::<WorkspaceSummary>(&mut entries);

    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::from(
        "// Auto-generated from Rust DTOs via ts-rs. Run UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract to update.\n\n",
    );
    for (idx, (_, decl)) in entries.into_iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n");
        }
        out.push_str(&decl);
    }
    out.push('\n');
    out
}

fn target_ts_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("web")
        .join("lib")
        .join("generated-types.ts")
}

#[test]
fn ts_contract_matches_generated_types() {
    let expected = render_generated_types();
    let target = target_ts_path();

    if env::var("UPDATE_TS_TYPES").ok().as_deref() == Some("1") {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create web/lib dir");
        }
        fs::write(&target, &expected).expect("write web/lib/generated-types.ts");
        return;
    }

    let actual = fs::read_to_string(&target)
        .unwrap_or_else(|e| {
            panic!(
                "Missing {} ({e}). Run `UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract` (PowerShell: `$env:UPDATE_TS_TYPES='1'; cargo test -p uifumi-core ts_contract`) to generate it.",
                target.display()
            )
        })
        .replace("\r\n", "\n");

    assert_eq!(
        actual, expected,
        "Rust↔TS DTO drift detected in {}. Run `UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract` (PowerShell: `$env:UPDATE_TS_TYPES='1'; cargo test -p uifumi-core ts_contract`) to regenerate.",
        target.display()
    );
}
