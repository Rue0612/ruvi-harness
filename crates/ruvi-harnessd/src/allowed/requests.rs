//! What agents asked access for, and the commands that the user allowed one
//! of them once (decision `0102`).
//!
//! It lives in memory: a request of a chat ends with the daemon, and so does
//! a command allowed once. Requests of a team wait in the team itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use collective::team::{AccessLimits, Call};

use super::store::Allowed;

/// How the id of a request of a chat starts. Those of a team are hashes.
const ID_PREFIX: &str = "request-";

/// One agent: its project and its id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Who {
    /// The project's root.
    pub root: PathBuf,
    /// The agent's id.
    pub agent: String,
}

impl Who {
    /// The agent `agent` of the project at `root`.
    #[must_use]
    pub fn new(root: &Path, agent: &str) -> Self {
        Self {
            root: root.to_path_buf(),
            agent: agent.to_owned(),
        }
    }
}

/// A request that waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// Never used again for another one.
    pub id: String,
    /// What it is about.
    pub call: Call,
}

/// A command the user allowed once.
#[derive(Debug)]
struct Once {
    allowed: Allowed,
    /// A turn started since, which knows of it. It ends with that turn.
    told: bool,
}

#[derive(Debug, Default)]
struct Access {
    waiting: Vec<Request>,
    /// Requests of this turn that reached the user.
    asked: usize,
    once: Vec<Once>,
    /// What the agent hears when its next turn starts.
    news: Vec<String>,
}

impl Access {
    fn allow_once(&mut self, allowed: Allowed) {
        let text = allowed.command().text();
        self.once.retain(|old| old.allowed.command().text() != text);
        self.once.push(Once {
            allowed,
            told: false,
        });
    }
}

/// What an answer gives the agent.
#[derive(Debug, Default)]
pub struct Given {
    /// What it hears when its next turn starts.
    pub news: Option<String>,
    /// A command that it may run once.
    pub once: Option<Allowed>,
}

#[derive(Debug, Default)]
struct State {
    agents: BTreeMap<Who, Access>,
    /// How many requests had an id.
    ids: u64,
}

/// The requests and the commands allowed once, of every agent.
#[derive(Clone, Debug, Default)]
pub struct AccessRequests(Arc<Mutex<State>>);

impl AccessRequests {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Each change is whole, so a panic leaves it usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `who` needs the user for a command, as `call` says. Whether it reaches
    /// the user, which the agent must not know.
    #[must_use]
    pub fn ask(&self, who: &Who, call: Call, limits: AccessLimits) -> bool {
        let mut state = self.lock();
        let id = format!("{ID_PREFIX}{}", state.ids + 1);
        let access = state.agents.entry(who.clone()).or_default();
        let known = access.waiting.iter().any(|request| request.call == call);
        if known || access.waiting.len() >= limits.waiting || access.asked >= limits.each_task {
            return false;
        }
        access.asked += 1;
        access.waiting.push(Request { id, call });
        state.ids += 1;
        true
    }

    /// Every request that waits.
    #[must_use]
    pub fn waiting(&self) -> Vec<(Who, Request)> {
        let state = self.lock();
        let of_agent = |(who, access): (&Who, &Access)| {
            let its = access.waiting.iter().cloned();
            its.map(|request| (who.clone(), request))
                .collect::<Vec<_>>()
        };
        state.agents.iter().flat_map(of_agent).collect()
    }

    /// What the request `id` of `who` is about, while it waits.
    #[must_use]
    pub fn waits(&self, who: &Who, id: &str) -> Option<Call> {
        let state = self.lock();
        let mut waiting = state.agents.get(who)?.waiting.iter();
        let request = waiting.find(|request| request.id == id)?;
        Some(request.call.clone())
    }

    /// The request `id` of `who` has its answer, which gives the agent
    /// `given`. `keep` runs before, only while the request waits. `false`
    /// when it did not wait any more: nothing is given then.
    ///
    /// # Errors
    /// That of `keep`. The request waits on then.
    pub fn answered<E>(
        &self,
        who: &Who,
        id: &str,
        given: Given,
        keep: impl FnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut state = self.lock();
        let Some(access) = state.agents.get_mut(who) else {
            return Ok(false);
        };
        let Some(at) = access.waiting.iter().position(|request| request.id == id) else {
            return Ok(false);
        };
        keep()?;
        access.waiting.remove(at);
        access.news.extend(given.news);
        if let Some(once) = given.once {
            access.allow_once(once);
        }
        Ok(true)
    }

    /// `who` may run `allowed` once, until the end of its next turn.
    pub fn allow_once(&self, who: &Who, allowed: Allowed) {
        let mut state = self.lock();
        let access = state.agents.entry(who.clone()).or_default();
        access.allow_once(allowed);
    }

    /// The commands `who` may run once.
    #[must_use]
    pub fn once(&self, who: &Who) -> Vec<Allowed> {
        let state = self.lock();
        let once = state.agents.get(who).map(|access| &access.once);
        let once = once.into_iter().flatten();
        once.map(|once| once.allowed.clone()).collect()
    }

    /// Uses up the command `text` that `who` may run once.
    #[must_use]
    pub fn use_once(&self, who: &Who, text: &str) -> Option<Allowed> {
        let mut state = self.lock();
        let once = &mut state.agents.get_mut(who)?.once;
        let is_it = |once: &Once| once.allowed.command().text() == text;
        let at = once.iter().position(is_it)?;
        Some(once.remove(at).allowed)
    }

    /// A turn of `who` starts. What it was allowed once and knew of is over.
    /// Returns what it has to hear.
    #[must_use]
    pub fn turn_starts(&self, who: &Who) -> Option<String> {
        let mut state = self.lock();
        let access = state.agents.get_mut(who)?;
        access.asked = 0;
        access.once.retain(|once| !once.told);
        for once in &mut access.once {
            once.told = true;
        }
        let news = std::mem::take(&mut access.news);
        (!news.is_empty()).then(|| news.join("\n"))
    }

    /// The agent `agent` of the project at `root` is gone, or a new one takes
    /// its id. Whether a request of it waited.
    #[must_use]
    pub fn forget(&self, root: &Path, agent: &str) -> bool {
        let who = Who::new(root, agent);
        let gone = self.lock().agents.remove(&who);
        gone.is_some_and(|access| !access.waiting.is_empty())
    }
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
