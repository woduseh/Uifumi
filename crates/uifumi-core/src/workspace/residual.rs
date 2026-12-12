use serde_json::Value;
use std::collections::BTreeSet;

fn strip_promoted_uimori_extensions(
    container: &mut serde_json::Map<String, Value>,
    prefix: &str,
    present_keys: &mut BTreeSet<String>,
) {
    let remove_extensions = if let Some(exts) =
        container.get_mut("extensions").and_then(|v| v.as_object_mut())
    {
        let remove_uimori = if let Some(uimori) =
            exts.get_mut("uimori").and_then(|v| v.as_object_mut())
        {
            if uimori
                .get("illustrationProfiles")
                .is_some_and(Value::is_array)
            {
                uimori.remove("illustrationProfiles");
                present_keys.insert(format!("{prefix}.uimori.illustrationProfiles"));
            }
            if uimori
                .get("translationGuide")
                .is_some_and(Value::is_object)
            {
                uimori.remove("translationGuide");
                present_keys.insert(format!("{prefix}.uimori.translationGuide"));
            }
            uimori.is_empty()
        } else {
            false
        };
        if remove_uimori {
            exts.remove("uimori");
        }
        exts.is_empty()
    } else {
        false
    };
    if remove_extensions {
        container.remove("extensions");
    }
}

pub(crate) fn strip_promoted_charx(
    card: &mut Value,
    module_json: &mut Option<Value>,
    present_keys: &mut BTreeSet<String>,
) {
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
            "post_history_instructions",
            "creator_notes",
            "mes_example",
            "creator",
            "character_version",
            "tags",
            "alternate_greetings",
            "character_book",
            "assets",
        ] {
            if data.remove(key).is_some() {
                present_keys.insert(format!("card.{key}"));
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
        }
        strip_promoted_uimori_extensions(data, "card", present_keys);
    }

    if let Some(mod_val) = module_json.as_mut() {
        present_keys.insert("charx.has_module".into());
        let target = if mod_val.get("module").is_some() {
            mod_val.get_mut("module")
        } else {
            Some(mod_val)
        };
        if let Some(m) = target.and_then(|v| v.as_object_mut()) {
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
        strip_promoted_uimori_extensions(m, "risum", present_keys);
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
