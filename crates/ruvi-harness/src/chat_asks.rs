//! What a chat shows of its agent's team: where the agent is on the map, and
//! the calls that wait for the user's yes (harness decision `0049`). Each is
//! a question in its own block, for as long as the call waits.

use std::collections::HashMap;
use std::path::Path;

use crate::daemon::DaemonClient;
use ruvi_plugin_sdk::protocol::{ChatBlockRef, ChatPlaceParams, TabRef, UiConfirmResult, methods};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Chat, Chats, Target};
use crate::agents_map_cards::project_name;
use crate::chat_feed::Feed;
use crate::confirm::allowed;
use crate::outcome::Agent;
use crate::team_asks::{OPEN_CHAT, card, card_of, is_new_name, words};
use crate::team_list::{Ask, Goal, Task, Teams};
use crate::team_minimap::minimap;
use ruvi_plugin_sdk::tokio::host::Host;

/// Separates a team from its agent.
pub const STEP: &str = " › ";

/// Takes the answer to a call of a team's agent.
pub const TEAM_ALLOW: &str = "team/allow";
const ALLOWED: &str = "You allowed it once.";
const DENIED: &str = "You denied it.";
const YES: &str = "You said yes.";
const NO: &str = "You said no.";
/// The goal was stopped, or another Ruvi answered.
pub(super) const OVER: &str = "It doesn't wait for you any more.";
pub(super) const NO_ANSWER: &str = "Not answered. Open this chat again to answer.";
const TOO_LONG: &str = "It is too long to show whole, so it can't be allowed.";

/// What a chat shows of its agent's team.
#[derive(Default)]
pub(super) struct InTeam {
    /// Its agent closed, and starts again only with a message of the user.
    pub(super) asleep: bool,
    place: Option<ChatPlaceParams>,
    /// By [`Waiting::key`].
    asks: HashMap<String, Asked>,
    /// What it asked access for, by the id of the request.
    pub(super) access: HashMap<String, Asked>,
    /// The daemon is asked for a turn that this chat didn't start.
    pub(super) looks: bool,
}

pub(super) struct Asked {
    pub(super) block: u64,
    /// Ends the question once the call doesn't wait. Dropped with the chat.
    pub(super) over: oneshot::Sender<()>,
}

impl InTeam {
    pub(super) fn new(asleep: bool) -> Self {
        Self {
            asleep,
            ..Self::default()
        }
    }
}

/// `Team › agent`, or the agent alone.
pub fn team_place(team: Option<&str>, agent: &str) -> String {
    team.map_or_else(|| agent.to_owned(), |team| format!("{team}{STEP}{agent}"))
}

/// One call that waits for the user.
pub(super) struct Waiting {
    pub(super) ask: Ask,
    /// How the daemon takes the answer: its method, and what names the agent.
    pub(super) answer: (&'static str, Value),
    /// The agent that asks, in the project's chat. An agent's own chat says
    /// it by itself.
    pub(super) of: Option<Target>,
}

impl Waiting {
    /// Names it among those of one chat.
    fn key(&self) -> String {
        match &self.of {
            Some(agent) => format!("{} {}", agent.id, self.ask.hash),
            None => self.ask.hash.clone(),
        }
    }

    /// What its block says before the answer.
    fn words(&self) -> String {
        match &self.of {
            Some(agent) => format!("{}: {}", agent.id, words(&self.ask)),
            None => words(&self.ask),
        }
    }
}

/// One call that waits, in a chat.
struct Question {
    chats: Chats,
    host: Host,
    target: Target,
    feed: Feed,
    waiting: Waiting,
    block: u64,
}

impl Question {
    /// Asks, and tells the daemon the answer. `gone` says when the call is
    /// over, or that the chat is.
    async fn run(self, mut gone: oneshot::Receiver<()>) {
        let at = ChatBlockRef {
            tab: TabRef(self.feed.tab()),
            block: self.block,
        };
        let ask = &self.waiting.ask;
        let card = match &self.waiting.of {
            Some(agent) => card_of(&agent.id, ask, at),
            None => card(ask, at),
        };
        let Some(card) = card else {
            return self.end(TOO_LONG);
        };
        // Ruvi must have the block before the question names it.
        let feed = self.feed.clone();
        let _ = tokio::task::spawn_blocking(move || feed.wait_shown()).await;
        loop {
            let Ok((id, answer)) = self.host.start_request(methods::UI_CONFIRM, &card) else {
                return;
            };
            let answer = tokio::select! {
                answer = answer => answer,
                gone = &mut gone => {
                    self.host.cancel(id);
                    // A chat that closed leaves its block as it is.
                    if gone.is_ok() {
                        self.end(OVER);
                    }
                    return;
                }
            };
            let result = match answer {
                Ok(Ok(result)) => serde_json::from_value::<UiConfirmResult>(result)
                    .unwrap_or(UiConfirmResult { choice: None }),
                Ok(Err(problem)) => return self.end(&format!("Not asked: {}", problem.message)),
                Err(_) => return,
            };
            match (result.choice.as_deref(), &self.waiting.of) {
                // Its chat closed, unless the block is still there.
                (None, _) => return self.end(NO_ANSWER),
                // It still waits here.
                (Some(OPEN_CHAT), Some(agent)) => {
                    self.chats
                        .go_to_opened(&self.host, agent, Some(&self.waiting.ask.hash))
                        .await;
                }
                _ => return self.answer(allowed(&result)).await,
            }
        }
    }

    async fn answer(self, allow: bool) {
        let client = DaemonClient::new(&self.target.socket);
        let (method, mut params) = self.waiting.answer.clone();
        params["hash"] = json!(self.waiting.ask.hash);
        params["allow"] = json!(allow);
        let told = tokio::task::spawn_blocking(move || client.call(method, &params)).await;
        match told {
            Ok(Ok(_)) => self.end(match (is_new_name(&self.waiting.ask), allow) {
                (true, true) => YES,
                (true, false) => NO,
                (false, true) => ALLOWED,
                (false, false) => DENIED,
            }),
            Ok(Err(problem)) => {
                self.end(&format!("Your answer did not arrive: {problem}"));
                // It is asked again if it still waits.
                self.chats.forget(&self.feed, &self.waiting.key());
            }
            Err(_) => {}
        }
    }

    /// The question ended: its block says how.
    fn end(&self, how: &str) {
        if self.chats.is_open(&self.feed) {
            let text = format!("{}\n{how}", self.waiting.words());
            self.feed.update(self.block, &text);
            self.feed.settle(self.block);
        }
    }
}

impl Chats {
    pub(super) fn is_open(&self, feed: &Feed) -> bool {
        let chats = self.lock();
        chats.values().any(|chat| chat.feed.tab() == feed.tab())
    }

    fn forget(&self, feed: &Feed, key: &str) {
        let its = |chat: &&mut Chat| chat.feed.tab() == feed.tab();
        if let Some(chat) = self.lock().values_mut().find(its) {
            chat.team.asks.remove(key);
        }
        self.news.tell();
    }

    /// The agents whose chats are open.
    pub fn agents(&self) -> Vec<Agent> {
        let chats = self.lock();
        chats.values().map(|chat| agent_of(&chat.target)).collect()
    }

    /// Who the chat in `tab` is with.
    pub fn in_tab(&self, tab: u64) -> Option<Agent> {
        let chats = self.lock();
        let chat = chats.values().find(|chat| chat.feed.tab() == tab)?;
        Some(agent_of(&chat.target))
    }

    /// The open chat with `target`, and its block that asks about the call
    /// or the request with `hash`.
    pub fn asking(&self, target: &Target, hash: &str) -> Option<(Feed, Option<u64>)> {
        let input = self.input_of(target)?;
        let chats = self.lock();
        let chat = chats.get(&input)?;
        let InTeam { asks, access, .. } = &chat.team;
        let asked = asks.get(hash).or_else(|| access.get(hash));
        let block = asked.map(|asked| asked.block);
        Some((chat.feed.clone(), block))
    }

    /// Opens the review of what the agent of an open chat did in its team,
    /// if the user has not seen one.
    pub fn review_again(&self, host: &Host, target: &Target) {
        if let Some(input) = self.input_of(target) {
            self.review_unfinished(host, input);
        }
    }

    /// Shows in every open chat what `teams` says of its agent.
    pub fn show_team(&self, host: &Host, teams: &Teams) {
        for chat in self.lock().values_mut() {
            let agent = agent_of(&chat.target);
            let Some((goal, task)) = teams.task_of(&agent) else {
                continue;
            };
            let place = place(chat.feed.tab(), teams, goal, task, &agent);
            if chat.team.place.as_ref() != Some(&place) {
                chat.feed.place(&place);
                chat.team.place = Some(place);
            }
            let asks = task.asks().iter().filter(|ask| !ask.is_access());
            let waiting = |ask: &Ask| Waiting {
                ask: ask.clone(),
                answer: (TEAM_ALLOW, json!({ "goal": goal.id, "task": task.id })),
                of: None,
            };
            self.ask_each(host, chat, asks.map(waiting).collect(), true);
        }
    }

    /// Asks in `chat` each call of `all` that it doesn't ask yet, if it
    /// `may_add` something, and ends the questions about any other.
    pub(super) fn ask_each(&self, host: &Host, chat: &mut Chat, all: Vec<Waiting>, may_add: bool) {
        let waits = |key: &String| all.iter().any(|waiting| waiting.key() == *key);
        let over = chat.team.asks.extract_if(|key, _| !waits(key));
        for (_, asked) in over {
            // One that was answered doesn't listen any more.
            let _ = asked.over.send(());
        }
        if !may_add {
            return;
        }
        for waiting in all {
            let key = waiting.key();
            if chat.team.asks.contains_key(&key) {
                continue;
            }
            let block = chat.feed.ask(&waiting.words());
            let (over, gone) = oneshot::channel();
            chat.team.asks.insert(key, Asked { block, over });
            let question = Question {
                chats: self.clone(),
                host: host.clone(),
                target: chat.target.clone(),
                feed: chat.feed.clone(),
                waiting,
                block,
            };
            tokio::spawn(question.run(gone));
        }
    }
}

/// The agent of `target`, as the daemon names its project.
pub(super) fn agent_of(target: &Target) -> Agent {
    let root = &target.project_root;
    let root = root.canonicalize().unwrap_or_else(|_| root.clone());
    (root, target.id.clone())
}

fn place(tab: u64, teams: &Teams, goal: &Goal, task: &Task, agent: &Agent) -> ChatPlaceParams {
    let team = teams.team_of(goal, Some(task));
    let project = project_name(Path::new(&agent.0));
    let steps = [Some(&*project), team, Some(&goal.name), Some(&task.id)];
    ChatPlaceParams {
        tab: TabRef(tab),
        trail: steps.into_iter().flatten().map(one_line).collect(),
        name: one_line(&team_place(team, &agent.1)),
        map: minimap(teams, goal, task).and_then(|v| serde_json::from_value(v).ok()),
    }
}

/// `text` as Ruvi takes it in a list: one line, and not too long.
pub fn one_line(text: &str) -> String {
    /// Most characters Ruvi takes.
    const LINE: usize = 256;
    let text = text.replace(char::is_control, " ");
    ruvi_harnessd::backend::permission::cut_chars(&text, LINE)
}

#[cfg(test)]
#[path = "chat_asks_tests.rs"]
pub(super) mod tests;
