//! The AI models the user chose inside the harness (decision `0042`): one
//! for everything, and one of its own for each kind of agent that should
//! differ.
//!
//! `<data dir>/models.json` holds the choices, and the models each agent
//! said it has when it started last. No sandbox sees the file.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::private_fs::private_options;
use serde::{Deserialize, Serialize};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

/// The file, under the data directory.
const MODELS_FILE: &str = "models.json";
/// A new one, before it takes the place of the old one.
const NEW_MODELS_FILE: &str = "models.json.new";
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
    dir: PathBuf,
    saved: Arc<Mutex<Saved>>,
    /// Held while a driver is asked for its models: they share a directory.
    probing: Arc<Mutex<()>>,
}

impl Models {
    /// The choices under `data_dir`. A damaged file counts as none.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        let saved = read(&data_dir.join(MODELS_FILE)).unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: the chosen models are lost: {err}");
            Saved::default()
        });
        Self {
            dir: data_dir.to_path_buf(),
            saved: Arc::new(Mutex::new(saved)),
            probing: Arc::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Saved> {
        // Only whole values are put in it, so a panic leaves it usable.
        self.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the user chose for `for_what` itself.
    #[must_use]
    pub fn own(&self, for_what: ModelUse) -> Option<ModelChoice> {
        self.lock().of(for_what).clone()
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
        self.lock().seen.get(agent).cloned().unwrap_or_default()
    }

    /// Whether `agent` ever said which models it has, also none.
    #[must_use]
    pub fn has_seen(&self, agent: &str) -> bool {
        self.lock().seen.contains_key(agent)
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
        self.change(|saved| *saved.of(for_what) = choice)
    }

    /// Keeps the models that `agent`, which just started, says it has.
    ///
    /// # Errors
    ///
    /// When they can't be written.
    pub fn learn<'a>(
        &self,
        agent: &str,
        models: impl IntoIterator<Item = &'a str>,
    ) -> io::Result<()> {
        let names = models.into_iter().filter(|name| is_model_name(name));
        let names: Vec<String> = names.take(MAX_MODELS).map(str::to_owned).collect();
        self.change(|saved| {
            saved.seen.insert(agent.to_owned(), names);
        })
    }

    fn change(&self, change: impl FnOnce(&mut Saved)) -> io::Result<()> {
        let mut saved = self.lock();
        let mut new = saved.clone();
        change(&mut new);
        if new != *saved {
            write(&self.dir, &new)?;
            *saved = new;
        }
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Saved> {
    match fs::read(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        bytes => Ok(serde_json::from_slice(&bytes?)?),
    }
}

/// Writes the file whole or not at all.
fn write(dir: &Path, saved: &Saved) -> io::Result<()> {
    ensure_private_dir(dir)?;
    let new = dir.join(NEW_MODELS_FILE);
    let mut options = private_options();
    let mut file = options.create(true).write(true).truncate(true).open(&new)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    fs::rename(new, dir.join(MODELS_FILE))
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
