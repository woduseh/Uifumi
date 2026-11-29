use crate::{
    assets::{
        AssetDimension, AssetImportReport, AssetWizardAnalysis, UploadedAssetBytes,
        WebpOptimizeReport,
    },
    cbs::Severity,
    danbooru::{DanbooruTag, TagValidation},
    diagnose::{DiagnosisReport, DiagnosticFinding, VarLocation},
    diff::{DiffFileEntry, DiffReport, DiffStatus},
    doctor::{RoundtripDrift, RoundtripReport},
    lua_eval::TriggerTrace,
    refactor::{AssetRenameReport, VarRenameReport},
    simulate::{ActivatedLore, SimulateRequest, SimulateResult, SimulatedPromptBlock},
    uimori::{
        UimoriDeepLink, UimoriLibraryItem, UimoriLinkState, UimoriPullRequest, UimoriPullResult,
        UimoriPushRequest, UimoriPushResult,
    },
    workspace::{
        ArtifactKind, AssetEntry, GreetingItem, LorebookItem, LuaTriggerItem, PackReport,
        PromptBlockItem, RegexItem, WorkspaceDocument, WorkspaceManifest, WorkspaceSummary,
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

fn format_biome_friendly(decl: &str) -> String {
    let single_quoted = decl.trim().replace('"', "'");
    if let Some(rest) = single_quoted.strip_prefix("export type ") {
        if let Some((name, rhs)) = rest.split_once(" = ") {
            let rhs_trim = rhs.trim();
            if let Some(inner) = rhs_trim
                .strip_prefix('{')
                .and_then(|s| s.strip_suffix("};").or_else(|| s.strip_suffix('}')))
            {
                let fields = split_top_level_fields(inner);
                let mut out = format!("export interface {} {{\n", name.trim());
                for field in fields {
                    let clean = field.trim_end_matches(';');
                    out.push_str("  ");
                    out.push_str(clean);
                    out.push_str(";\n");
                }
                out.push('}');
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
    push_decl::<AssetDimension>(&mut entries);
    push_decl::<AssetEntry>(&mut entries);
    push_decl::<AssetImportReport>(&mut entries);
    push_decl::<AssetRenameReport>(&mut entries);
    push_decl::<AssetWizardAnalysis>(&mut entries);
    push_decl::<DanbooruTag>(&mut entries);
    push_decl::<DiagnosisReport>(&mut entries);
    push_decl::<DiagnosticFinding>(&mut entries);
    push_decl::<DiffFileEntry>(&mut entries);
    push_decl::<DiffReport>(&mut entries);
    push_decl::<DiffStatus>(&mut entries);
    push_decl::<GreetingItem>(&mut entries);
    push_decl::<LorebookItem>(&mut entries);
    push_decl::<LuaTriggerItem>(&mut entries);
    push_decl::<PackReport>(&mut entries);
    push_decl::<PromptBlockItem>(&mut entries);
    push_decl::<RegexItem>(&mut entries);
    push_decl::<RoundtripDrift>(&mut entries);
    push_decl::<RoundtripReport>(&mut entries);
    push_decl::<Severity>(&mut entries);
    push_decl::<SimulateRequest>(&mut entries);
    push_decl::<SimulateResult>(&mut entries);
    push_decl::<SimulatedPromptBlock>(&mut entries);
    push_decl::<TagValidation>(&mut entries);
    push_decl::<TriggerTrace>(&mut entries);
    push_decl::<UimoriDeepLink>(&mut entries);
    push_decl::<UimoriLibraryItem>(&mut entries);
    push_decl::<UimoriLinkState>(&mut entries);
    push_decl::<UimoriPullRequest>(&mut entries);
    push_decl::<UimoriPullResult>(&mut entries);
    push_decl::<UimoriPushRequest>(&mut entries);
    push_decl::<UimoriPushResult>(&mut entries);
    push_decl::<UploadedAssetBytes>(&mut entries);
    push_decl::<VarLocation>(&mut entries);
    push_decl::<VarRenameReport>(&mut entries);
    push_decl::<WebpOptimizeReport>(&mut entries);
    push_decl::<WorkspaceDocument>(&mut entries);
    push_decl::<WorkspaceManifest>(&mut entries);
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
                "Missing {} ({e}). Run `UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract` to generate it.",
                target.display()
            )
        })
        .replace("\r\n", "\n");

    assert_eq!(
        actual, expected,
        "Rust↔TS DTO drift detected in {}. Run `UPDATE_TS_TYPES=1 cargo test -p uifumi-core ts_contract` to regenerate.",
        target.display()
    );
}
