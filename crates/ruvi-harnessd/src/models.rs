//! The AI models the user chose inside the harness (decision `0042`): one
//! for everything, and one of its own for each kind of agent that should
//! differ.
//!
//! `<shared dir>/models.json` holds the choices for all projects, and the models each agent
//! said it has when it started last. No sandbox sees the file.

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::backend::ModelDescriptor;
use crate::shared::{SharedDir, SharedValue};

/// The file, in the shared folder.
const MODELS_FILE: &str = "models.json";
/// Longest name of a model, in bytes.
const MAX_MODEL_BYTES: usize = 128;
/// Characters of a model's name besides letters and digits.
const MODEL_CHARS: &[u8] = b"-_.:/";
/// Most models kept for one agent.
const MAX_MODELS: usize = 64;

/// What a choice is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelUse {
    /// All that has none of its own.
    Default,
    /// The agents the user talks to.
    Chats,
    /// The one that splits the work of a team. Nothing starts it yet: its
    /// choice waits for it.
    Orchestrator,
    /// The agents that each do a task of a plan.
    Team,
}

/// An agent of the config, and the model it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    /// The agent's name in the config.
    pub agent: String,
    /// One of its models, or `None` for the one it uses by itself.
    #[serde(default)]
    pub model: Option<String>,
}

/// What the file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    default: Option<ModelChoice>,
    chats: Option<ModelChoice>,
    orchestrator: Option<ModelChoice>,
    team: Option<ModelChoice>,
    /// The models of each agent.
    seen: BTreeMap<String, Vec<String>>,
    /// The exact model behind each name of `seen`, for each agent. Apart, so
    /// that an older service sharing the file still reads it.
    resolved: BTreeMap<String, BTreeMap<String, String>>,
}

impl Saved {
    const fn of(&mut self, for_what: ModelUse) -> &mut Option<ModelChoice> {
        match for_what {
            ModelUse::Default => &mut self.default,
            ModelUse::Chats => &mut self.chats,
            ModelUse::Orchestrator => &mut self.orchestrator,
            ModelUse::Team => &mut self.team,
        }
    }
}

/// Whether `name` can name a model. It gets into the agent's command line,
/// and an agent that lists it is not trusted.
#[must_use]
pub fn is_model_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_MODEL_BYTES
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || MODEL_CHARS.contains(&b))
}

/// The choices, kept on disk.
#[derive(Clone, Debug)]
pub struct Models {
    saved: SharedValue<Saved>,
    /// Held while a driver is asked for its models: they share a directory.
    probing: Arc<Mutex<()>>,
}

impl Models {
    /// The choices in `dir`. A damaged file counts as none.
    #[must_use]
    pub fn new(dir: &SharedDir) -> Self {
        Self {
            saved: SharedValue::new(dir, MODELS_FILE),
            probing: Arc::default(),
        }
    }

    /// What the user chose for `for_what` itself.
    #[must_use]
    pub fn own(&self, for_what: ModelUse) -> Option<ModelChoice> {
        let choice = self.saved.get().of(for_what).take();
        // Another service wrote it, and it gets into a command line.
        choice.filter(|choice| choice.model.as_deref().is_none_or(is_model_name))
    }

    /// What an agent started for `for_what` runs: its own choice, or else
    /// the default. One whose agent is not `known` any more doesn't count.
    #[must_use]
    pub fn chosen(&self, for_what: ModelUse, known: impl Fn(&str) -> bool) -> Option<ModelChoice> {
        let known = |choice: &ModelChoice| known(&choice.agent);
        let own = self.own(for_what).filter(known);
        own.or_else(|| self.own(ModelUse::Default).filter(known))
    }

    /// The models `agent` said it has.
    #[must_use]
    pub fn seen(&self, agent: &str) -> Vec<String> {
        let mut models = self.saved.get().seen.remove(agent).unwrap_or_default();
        models.retain(|name| is_model_name(name));
        models.truncate(MAX_MODELS);
        models
    }

    /// The exact model behind each name that `agent` told one for.
    #[must_use]
    pub fn resolved(&self, agent: &str) -> BTreeMap<String, String> {
        let mut resolved = self.saved.get().resolved.remove(agent).unwrap_or_default();
        resolved.retain(|name, exact| is_model_name(name) && is_model_name(exact));
        resolved.into_iter().take(MAX_MODELS).collect()
    }

    /// Whether `agent` ever said which models it has, also none, and what is
    /// behind them. A file from before the second counts as not.
    #[must_use]
    pub fn has_seen(&self, agent: &str) -> bool {
        let saved = self.saved.get();
        saved.seen.contains_key(agent) && saved.resolved.contains_key(agent)
    }

    /// Held by who asks a driver for its models, one at a time.
    pub(crate) fn probing(&self) -> MutexGuard<'_, ()> {
        self.probing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Chooses for `for_what`; `None` goes back to the default.
    ///
    /// # Errors
    ///
    /// When it can't be written, and then nothing changes.
    pub fn choose(&self, for_what: ModelUse, choice: Option<ModelChoice>) -> io::Result<()> {
        self.saved.change(|saved| *saved.of(for_what) = choice)
    }

    /// Keeps the models that `agent`, which just started, says it has.
    ///
    /// # Errors
    ///
    /// When they can't be written.
    pub fn learn(&self, agent: &str, models: &[ModelDescriptor]) -> io::Result<()> {
        let known = models.iter().filter(|model| is_model_name(&model.id));
        let known: Vec<&ModelDescriptor> = known.take(MAX_MODELS).collect();
        let names: Vec<String> = known.iter().map(|model| model.id.clone()).collect();
        let resolved = known.iter().filter_map(|model| {
            let exact = model.resolved_model.as_ref()?;
            is_model_name(exact).then(|| (model.id.clone(), exact.clone()))
        });
        let resolved: BTreeMap<String, String> = resolved.collect();
        self.saved.change(|saved| {
            saved.seen.insert(agent.to_owned(), names);
            saved.resolved.insert(agent.to_owned(), resolved);
        })
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
