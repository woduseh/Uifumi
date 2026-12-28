use super::{ArtifactKind, RawSidecar, WorkspaceDocument};
use serde_json::{json, Value};
use std::collections::BTreeSet;

impl RawSidecar {
    pub(crate) fn diff_metadata(&self, doc: &WorkspaceDocument) -> Value {
        let mut present_keys = BTreeSet::new();
        match doc.kind {
            ArtifactKind::Charx => {
                let (mut card, module) = super::build_charx_doc_values(doc, self);
                crate::codec_charx::reconcile_card_asset_paths(
                    &mut card, doc.assets.iter().map(|a| a.path.as_str()),
                );
                let mut module = Some(module);
                strip_promoted_charx(&mut card, &mut module, &mut present_keys);
                json!({"card": card, "module_json": module, "x_meta": self.x_meta})
            }
            ArtifactKind::Risum => {
                let mut module = super::build_risum_doc_value(doc, self);
                strip_promoted_risum(&mut module, &mut present_keys);
                json!({"module_json": module, "risum_asset_map": self.risum_asset_map})
            }
            ArtifactKind::Risup => {
                let mut preset = super::build_risup_doc_value(doc, self);
                strip_promoted_risup(&mut preset, &mut present_keys);
                crate::codec_risup::strip_sensitive_keys(&mut preset);
                json!({
                    "preset": preset,
                    "risup_envelope": self.risup_envelope,
                    "risup_compression": self.risup_compression,
                })
            }
        }
    }
}

pub(crate) fn strip_promoted_charx(
    card: &mut Value,
    module_json: &mut Option<Value>,
    present_keys: &mut BTreeSet<String>,
) {
    let card_name = card
        .get("data")
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(data) = card.get_mut("data").and_then(|v| v.as_object_mut()) {
        if data
            .get("character_version")
            .is_some_and(Value::is_number)
        {
            present_keys.insert("card.character_version.number".into());
        }
        for key in [
            "name",
            "description",
            "first_mes",
            "scenario",
            "personality",
            "post_history_instructions",
            "creator_notes",
            "mes_example",
            "creator",
            "character_version",
            "tags",
            "alternate_greetings",
        ] {
            if data.remove(key).is_some() {
                present_keys.insert(format!("card.{key}"));
            }
        }
        if let Some(book) = data.get_mut("character_book").and_then(Value::as_object_mut) {
            book.remove("entries");
            if book.is_empty() {
                data.remove("character_book");
            }
        }
        if let Some(risu) = data
            .get_mut("extensions")
            .and_then(|v| v.get_mut("risuai"))
            .and_then(|v| v.as_object_mut())
        {
            for key in [
                "backgroundHTML",
                "defaultVariables",
                "customScripts",
                "triggerscript",
                "virtualscript",
                "lowLevelAccess",
                "hideChatIcon",
            ] {
                if risu.remove(key).is_some() {
                    present_keys.insert(format!("card.risuai.{key}"));
                }
            }
            if risu.get("toggles").is_some_and(Value::is_string) {
                risu.remove("toggles");
                present_keys.insert("card.risuai.toggles".into());
            }
            if let Some(ns_val) = risu.remove("moduleNamespace") {
                present_keys.insert("card.risuai.moduleNamespace".into());
                if ns_val.as_str() == Some("") {
                    present_keys.insert("card.risuai.empty_moduleNamespace".into());
                }
            }
            if risu.get("onboarding").is_some_and(Value::is_object) {
                if let Some(Value::Object(ob)) = risu.remove("onboarding") {
                    present_keys.insert("card.risuai.onboarding".into());
                    for sub in [
                        "enabled",
                        "mode",
                        "title",
                        "description",
                        "questions",
                        "html",
                        "fullCustomHTML",
                        "floatingButton",
                        "floatingButtonHTML",
                    ] {
                        if ob.contains_key(sub) {
                            present_keys.insert(format!("card.risuai.onboarding.{sub}"));
                        }
                    }
                }
            }
        }
    }

    if let Some(mod_val) = module_json.as_mut() {
        present_keys.insert("charx.has_module".into());
        let target = if mod_val.get("module").is_some() {
            mod_val.get_mut("module")
        } else {
            Some(mod_val)
        };
        if let Some(m) = target.and_then(|v| v.as_object_mut()) {
            if let Some(ref cn) = card_name {
                let default_name = format!("{cn} Module");
                if m.get("name").and_then(Value::as_str) == Some(default_name.as_str()) {
                    m.remove("name");
                    present_keys.insert("charx.module.default_name".into());
                }
                let default_desc = format!("Module for {cn}");
                if m.get("description").and_then(Value::as_str) == Some(default_desc.as_str()) {
                    m.remove("description");
                    present_keys.insert("charx.module.default_description".into());
                }
            }
            if let Some(id_val) = m.remove("id") {
                present_keys.insert("charx.module.id".into());
                if id_val.as_str() == Some("") {
                    present_keys.insert("charx.module.empty_id".into());
                }
            }
            if let Some(ns_val) = m.remove("namespace") {
                present_keys.insert("charx.module.namespace".into());
                if ns_val.as_str() == Some("") {
                    present_keys.insert("charx.module.empty_namespace".into());
                }
            }
            m.remove("lowLevelAccess");
            for key in [
                "lorebook",
                "regex",
                "trigger",
                "hideIcon",
                "customModuleToggle",
            ] {
                if m.remove(key).is_some() {
                    present_keys.insert(format!("charx.module.{key}"));
                }
            }
        }
    }
}

pub(crate) fn strip_promoted_risum(module_json: &mut Value, present_keys: &mut BTreeSet<String>) {
    let target = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(module_json)
    };
    if let Some(m) = target.and_then(|v| v.as_object_mut()) {
        for key in [
            "name",
            "description",
            "id",
            "namespace",
            "lorebook",
            "regex",
            "trigger",
            "lowLevelAccess",
            "hideIcon",
            "defaultVariables",
            "customModuleToggle",
            "backgroundEmbedding",
            "assets",
        ] {
            if m.remove(key).is_some() {
                present_keys.insert(format!("risum.{key}"));
            }
        }
    }
}

pub(crate) fn strip_promoted_risup(preset: &mut Value, present_keys: &mut BTreeSet<String>) {
    if let Some(obj) = preset.as_object_mut() {
        for key in [
            "name",
            "mainPrompt",
            "jailbreak",
            "globalNote",
            "temperature",
            "maxContext",
            "maxResponse",
            "frequencyPenalty",
            "PresensePenalty",
            "aiModel",
            "formatingOrder",
            "customPromptTemplateToggle",
            "templateDefaultVariables",
            "promptTemplate",
            "regex",
        ] {
            if obj.remove(key).is_some() {
                present_keys.insert(format!("risup.{key}"));
            }
        }
    }
}
