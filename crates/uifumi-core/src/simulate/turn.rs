use super::{
    cbs_eval::{eval_cbs_text_with_env, CbsEnv},
    prompt, SimulateRequest, SimulationState,
};
use crate::{
    diagnose_rules::{parse_risu_default_toggles, parse_risu_variables},
    lua_eval::{run_lua_turn, LuaRunOutput, LuaTurn},
    workspace::{ArtifactKind, PromptBlockItem, WorkspaceDocument},
};
use std::collections::BTreeMap;

pub(super) struct TurnInput<'a> {
    pub doc: &'a WorkspaceDocument,
    pub req: &'a SimulateRequest,
    pub defaults: BTreeMap<String, String>,
    pub fm_index: i64,
    pub blocks: Option<Vec<&'a PromptBlockItem>>,
    greeting: &'a str,
    toggles: BTreeMap<String, String>,
    asset_names: Vec<String>,
    jailbreak_toggle: bool,
}

fn greeting<'a>(doc: &'a WorkspaceDocument, req: &SimulateRequest) -> (i64, &'a str) {
    match doc.kind {
        ArtifactKind::Risup => return (-1, ""),
        ArtifactKind::Risum => return (-1, &doc.first_message),
        ArtifactKind::Charx => {}
    }
    let index = req.greeting_index.or_else(|| {
        let explicit = req
            .input_text
            .as_deref()
            .filter(|s| *s != doc.first_message)?;
        doc.greetings
            .iter()
            .position(|g| g.content == explicit)
            .map(|i| i as i64)
    });
    match index {
        Some(i) if i >= 0 => (i, doc.greetings.get(i as usize).map_or("", |g| &g.content)),
        _ => (-1, &doc.first_message),
    }
}

impl<'a> TurnInput<'a> {
    pub fn new(doc: &'a WorkspaceDocument, req: &'a SimulateRequest) -> Self {
        let mut toggles = parse_risu_default_toggles(&doc.toggles);
        for (key, value) in &req.toggles {
            toggles.insert(key.clone(), value.clone());
        }
        let (fm_index, greeting) = greeting(doc, req);
        let jailbreak_toggle = doc.kind == ArtifactKind::Risup
            && (!doc.first_message.is_empty()
                || doc.prompts.iter().any(|p| {
                    p.block_type.eq_ignore_ascii_case("jailbreak") && !p.text.trim().is_empty()
                }));
        Self {
            doc,
            req,
            defaults: parse_risu_variables(&doc.variables),
            fm_index,
            greeting,
            blocks: prompt::selected_blocks(doc, req.prompt_id.as_deref()),
            toggles,
            asset_names: doc.assets.iter().map(|a| a.name.clone()).collect(),
            jailbreak_toggle,
        }
    }

    pub fn before_text(&self) -> String {
        let doc = self.doc;
        if let Some(explicit) = &self.req.input_text {
            explicit.clone()
        } else if let Some(blocks) = &self.blocks {
            blocks
                .iter()
                .filter_map(|p| prompt::block_source(p))
                .collect::<Vec<_>>()
                .join("\n\n")
        } else if doc.kind == ArtifactKind::Risup {
            [&doc.description, &doc.global_note, &doc.first_message]
                .into_iter()
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        } else if !self.greeting.is_empty() {
            self.greeting.to_owned()
        } else if doc.kind == ArtifactKind::Risum && self.req.message.is_empty() {
            doc.background_html.clone()
        } else {
            self.req.message.clone()
        }
    }

    pub fn run_lua(&self, before: &str, state: &mut SimulationState) -> LuaRunOutput {
        let req = self.req;
        let vars = req.variables.clone();
        if !req.run_lua || (self.doc.lua_triggers.is_empty() && self.doc.trigger_scripts.is_empty())
        {
            return LuaRunOutput {
                text: before.to_owned(),
                vars,
                logs: Vec::new(),
                traces: Vec::new(),
                error: None,
            };
        }
        run_lua_turn(
            self.doc,
            LuaTurn {
                event: req.lua_event.as_deref().unwrap_or(&req.mode),
                user_message: &req.message,
                input_text: before,
                user_name: &req.user_name,
                persona: req.persona_prompt.as_deref().unwrap_or(""),
                chat_history: &req.chat_history,
                llm_mock: req.llm_mock.as_deref(),
                active_greeting: (self.doc.kind == ArtifactKind::Charx).then_some(self.greeting),
                fm_index: self.fm_index,
                default_vars: &self.defaults,
            },
            vars,
            &self.toggles,
            state,
        )
    }
}

// All CBS expansions in one turn share the same variables, temporary values
// and draw counter. The test runner carries only overrides and the clock/RNG.
pub(super) struct TurnCbs<'a> {
    pub input: &'a TurnInput<'a>,
    pub state: &'a mut SimulationState,
    pub overrides: BTreeMap<String, String>,
    temp: BTreeMap<String, String>,
}

impl<'a> TurnCbs<'a> {
    pub fn new(
        input: &'a TurnInput<'a>,
        state: &'a mut SimulationState,
        overrides: BTreeMap<String, String>,
    ) -> Self {
        Self {
            input,
            state,
            overrides,
            temp: BTreeMap::new(),
        }
    }

    pub fn lookup(&self, key: &str) -> Option<&str> {
        self.overrides
            .get(key)
            .or_else(|| self.input.defaults.get(key))
            .map(String::as_str)
    }

    pub fn eval(&mut self, text: &str) -> String {
        self.eval_with_slot(text, "")
    }

    pub fn eval_with_slot(&mut self, text: &str, slot: &str) -> String {
        let input = self.input;
        let doc = input.doc;
        let req = input.req;
        let preset = doc.kind == ArtifactKind::Risup;
        eval_cbs_text_with_env(
            text,
            CbsEnv {
                char_desc: &doc.description,
                personality: &doc.personality,
                scenario: &doc.scenario,
                persona: req.persona_prompt.as_deref().unwrap_or(""),
                first_message: input.greeting,
                example_message: &doc.example_message,
                main_prompt: if preset { &doc.description } else { "" },
                global_note: &doc.global_note,
                jailbreak: if preset { &doc.first_message } else { "" },
                jailbreak_toggle: input.jailbreak_toggle,
                author_note: req.author_note.as_deref().unwrap_or(""),
                chat_role: "char",
                ai_model: doc.manifest.ai_model.as_deref().unwrap_or(""),
                max_context: doc.manifest.max_context.unwrap_or(0),
                fm_index: input.fm_index,
                asset_names: &input.asset_names,
                default_vars: &input.defaults,
                chat_history: &req.chat_history,
                current_message: &req.message,
                default_slot: slot,
                ..CbsEnv::new(&doc.manifest.name, &req.user_name, self.state)
            },
            &mut self.overrides,
            &mut self.temp,
            &input.toggles,
        )
    }
}
