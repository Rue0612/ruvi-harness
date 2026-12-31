//! The lines of the agents that the project's chat opened (harness decision
//! `0117`): one under the answer that opened each, which says how it is
//! doing, and one at the end once it ended.

use std::collections::{BTreeMap, BTreeSet};

use ruvi_plugin_sdk::protocol::{ChatBlockKind, ChatTask, ChatUpdateParams, TabRef, methods};

use super::{Feed, Opens, State};
use crate::chat_opened::OpenedHere;

/// Starts the name of the line that says how an agent ended, so that every
/// Ruvi that adds it names the same one.
const ENDED: &str = "ended-";
/// The number of that line: an agent has one.
const ENDED_LINE: u64 = 1;

impl Feed {
    /// The same chat, whose lines say what `agents` knows.
    #[must_use]
    pub fn knowing(mut self, agents: OpenedHere) -> Self {
        self.agents = agents;
        self
    }

    /// No turn has the end of the chat any more.
    pub fn is_free(&self) {
        self.news.tell();
    }

    /// What the line of a block of `kind` that `opens` an agent's chat says.
    pub(super) fn task(&self, kind: ChatBlockKind, opens: Option<&Opens>) -> Option<ChatTask> {
        let agent = opens.and_then(Opens::names).unwrap_or_default();
        match kind {
            ChatBlockKind::Subtask => Some(self.agents.task(agent)),
            ChatBlockKind::Task => Some(self.agents.end(agent)),
            _ => None,
        }
    }

    /// The agent whose line `block` is.
    #[must_use]
    pub fn agent_of(&self, block: u64) -> Option<String> {
        match self.opens(block)? {
            Opens::Agent(agent) => Some(agent),
            _ => None,
        }
    }

    /// Says how the agents are doing now. With `may_add`, those that ended
    /// get a line for it at the end. The user has to look at the work of one
    /// that `waits`.
    pub fn show_agents(&self, may_add: bool, waits: impl Fn(&str) -> bool) {
        let mut state = self.lock();
        // Its last line, by agent: the one about its end comes later.
        let mut lines: BTreeMap<String, (u64, ChatBlockKind)> = BTreeMap::new();
        let mut changed = Vec::new();
        for (id, opens) in &state.opens {
            let (Opens::Agent(agent), Some((kind, text))) = (opens, state.shown.get(id)) else {
                continue;
            };
            lines.insert(agent.clone(), (*id, *kind));
            let task = self.task(*kind, Some(opens));
            if state.tasks.get(id) != task.as_ref() {
                changed.extend(task.map(|task| (*id, text.clone(), task)));
            }
        }
        for (block, text, task) in changed {
            state.tasks.insert(block, task.clone());
            let params = ChatUpdateParams {
                tab: TabRef(self.tab),
                block,
                text,
                task: Some(task),
            };
            self.call(methods::CHAT_UPDATE, &params);
        }
        if may_add {
            let opening = lines
                .iter_mut()
                .filter(|(_, line)| line.1 == ChatBlockKind::Subtask);
            for (agent, line) in opening {
                if self.agents.has_ended(agent) {
                    *line = (self.add_end(&mut state, agent, line.0), ChatBlockKind::Task);
                }
            }
        }
        let ended = lines
            .iter()
            .filter(|(_, line)| line.1 == ChatBlockKind::Task);
        let (wait, rest): (Vec<_>, Vec<_>) = ended.partition(|(agent, _)| waits(agent));
        let ids = |lines: Vec<(&String, &(u64, _))>| -> BTreeSet<u64> {
            lines.iter().map(|(_, line)| line.0).collect()
        };
        self.wait_for(&mut state, &ids(wait), &ids(rest));
    }

    /// Adds the line about the end of `agent`, with the words of the block
    /// `opening`.
    fn add_end(&self, state: &mut State, agent: &str, opening: u64) -> u64 {
        let text = state.shown.get(&opening).map(|(_, text)| text.clone());
        let name = (format!("{ENDED}{agent}"), ENDED_LINE);
        let shows = (ChatBlockKind::Task, &*text.unwrap_or_default());
        let opens = Some(Opens::Agent(agent.to_owned()));
        self.named(state, Some(name), shows, opens, false)
    }

    /// The blocks `wait` wait for the user, and the blocks `rest` don't.
    fn wait_for(&self, state: &mut State, wait: &BTreeSet<u64>, rest: &BTreeSet<u64>) {
        let kept = state.waiting.difference(rest);
        let waiting: BTreeSet<u64> = kept.chain(wait).copied().collect();
        if waiting != state.waiting {
            state.waiting = waiting;
            self.send_waiting(state);
        }
    }
}
