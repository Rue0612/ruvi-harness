//! A chat with an agent in a tab (harness decision `0005`, Ruvi ADR 0022).
//!
//! The tab is rooted at the agent's worktree and shows a chat Ruvi draws
//! (Ruvi ADR 0032), with an input box docked at its bottom. Each line sent
//! from the box becomes one `agent/prompt`; the turn's `agent/output`
//! notifications become typed blocks and the agent's text streams into its
//! block as they arrive (`chat_feed` module).
//!
//! What needs the user waits in the chat until it is done with: a tool's
//! question, a review, reject reasons not sent yet (`outcome` module) and a
//! turn that failed.
//!
//! Closing the tab while a turn runs **cancels** the turn (`agent/cancel`): an
//! agent must not keep working where nobody can see it. One that the project's
//! chat opened goes on: its line there shows it. The agent itself keeps running;
//! opening a chat starts one that ended again (harness decision `0024`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::daemon::{Daemon, DaemonClient};
use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{
    ChatBlockKind, ChatOpenParams, Level, METHOD_NOT_FOUND, TabOpenParams, TabOpenResult, TabRef,
    UiInputKeyParams, UiInputOpenParams, UiInputOpenResult, UiInputRefParams, UiInputSubmitParams,
    methods,
};
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};

use crate::access_view::AccessView;
use crate::chat_feed::{Feed, Opens};
use crate::chat_history::Saver;
use crate::chat_opened::OpenedAgents;
use crate::chat_output::{self, ChatOut, TurnEnd};
use crate::chat_questions::Questions;
use crate::chat_queue::{Message, Outbox};
use crate::chat_turn::Turn;
use crate::help::HelpAccess;
use crate::mode::{Mode, SWITCH_MODE};
use crate::models_rows::Choice;
use crate::models_view::ModelsView;
use crate::news::News;
use crate::notes::Notes;
use crate::outcome::{Agent, Outcomes};
use crate::review::Reviews;
use crate::sign_in_view::SignInView;

/// Title prefix of a chat tab.
const TAB_TITLE_PREFIX: &str = "Chat";
/// Drawn before the text in the input box.
const INPUT_PROMPT: &str = "> ";
/// Shown, dimmed, while the input box is empty.
const INPUT_PLACEHOLDER: &str = "Message the agent; Enter sends, Ctrl-j adds a line";
/// Told when the user opens reasons that were not sent yet.
const REASONS_HINT: &str = "these reasons go to the agent with your next message";
/// Told when the user opens a review that is over.
const REVIEW_OVER: &str = "this review is over";
/// What the user owes an agent whose turn failed.
const SEE_FAILURE: &str = "a turn failed";
/// Why no chat opens in a Ruvi without the chat view.
const OLD_RUVI: &str = "this Ruvi has no chat view (Ruvi decision 0032); update it";

/// Where a chat's daemon calls go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The running agent's id.
    pub id: String,
    /// The project the agent works on.
    pub project_root: PathBuf,
    /// `daemon.sock`.
    pub socket: Daemon,
}

/// One open chat tab.
struct Chat {
    target: Target,
    /// Where the agent works, and the tab's root.
    worktree: PathBuf,
    feed: Feed,
    /// One turn at a time per chat; the rest wait here.
    outbox: Outbox,
    /// What the next message is sent in.
    mode: Mode,
    /// How many daemons had gone away when it opened.
    daemons_gone: u64,
    /// The agent and model it talks to, when the daemon said.
    ai: Option<Choice>,
    /// The keys that its warnings and windows name.
    keys: KeysConfig,
    /// What it shows of the team its agent is in.
    team: InTeam,
    /// Signals an active plan-wait loop on block open and tab close.
    plan_wait: ai_plan::PlanWait,
}

/// The open chats, by input box.
#[derive(Clone, Default)]
pub struct Chats {
    open: Arc<Mutex<HashMap<u64, Chat>>>,
    /// Set when a turn's end opens its review (`review` module).
    reviews: Option<Reviews>,
    /// The reviews that wait for the user, and the reasons owed to agents.
    outcomes: Outcomes,
    /// The notes of agents that wait for the user.
    pub(crate) notes: Notes,
    /// Told when what waits for the user changes.
    news: News,
    /// Set when the chats are saved.
    saver: Option<Saver>,
    /// Signs an agent in again when its sign-in ends.
    sign_ins: SignInView,
    /// Whether prompts carry Ruvi's help.
    help: HelpAccess,
    /// Where the user chooses another AI when a plan ran out.
    models: ModelsView,
    /// Where the user writes a command for an agent.
    pub access: AccessView,
    /// The agents that the chats of projects opened.
    pub opened: OpenedAgents,
    pub questions: Questions,
}

impl Chats {
    /// Chats that are saved, and whose turns end in a review when the
    /// daemon's write policy is `review`.
    pub fn new(host: Host, sign_ins: &SignInView, models: &ModelsView, help: &HelpAccess) -> Self {
        let outcomes = Outcomes::default();
        Self {
            reviews: Some(Reviews::new(outcomes.clone())),
            outcomes,
            saver: Some(Saver::new(host)),
            sign_ins: sign_ins.clone(),
            models: models.clone(),
            help: help.clone(),
            ..Self::default()
        }
    }

    /// Saves what the open chats show, before the plugin ends.
    pub async fn finish(&self) {
        for chat in self.lock().values() {
            chat.feed.flush();
        }
        if let Some(saver) = &self.saver {
            saver.finish().await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Chat>> {
        // A panic while holding the lock leaves the map usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Told when [`Self::needs`] may have changed.
    pub const fn news(&self) -> &News {
        &self.news
    }

    /// What each agent needs from the user in this Ruvi, a review before
    /// anything else.
    pub fn needs(&self) -> HashMap<Agent, String> {
        let failed: Vec<Agent> = self
            .lock()
            .values()
            .filter(|chat| chat.feed.has_failed_turn())
            .map(|chat| (chat.target.project_root.clone(), chat.target.id.clone()))
            .collect();
        let failed = failed.into_iter().map(|a| (a, SEE_FAILURE.to_owned()));
        failed
            .chain(self.notes.needs())
            .chain(self.outcomes.needs())
            .map(|((root, id), what)| ((root.canonicalize().unwrap_or(root), id), what))
            .collect()
    }

    /// The agents with an open review in this Ruvi.
    pub fn in_review(&self) -> Vec<Agent> {
        self.outcomes.in_review()
    }

    /// `ui/input/submit`: a new turn, after those the chat still waits for.
    pub fn submit(&self, host: &Host, params: Value) {
        let Ok(p) = serde_json::from_value::<UiInputSubmitParams>(params) else {
            return;
        };
        self.send_with(host, p.input.0, (&p.text, p.images), &p.marked);
    }

    /// Sends `text` from the box `input`, as a reply to the `marked` blocks.
    pub fn send(&self, host: &Host, input: u64, text: &str, marked: &[u64]) {
        self.send_with(host, input, (text, Vec::new()), marked);
    }

    /// [`Self::send`], with the image files that go with the text.
    fn send_with(&self, host: &Host, input: u64, said: (&str, Vec<String>), marked: &[u64]) {
        let (text, images) = (said.0.trim(), said.1);
        let chats = self.lock();
        let Some(chat) = chats.get(&input) else {
            return;
        };
        if text.is_empty() && images.is_empty() {
            return;
        }
        let message = Message {
            text: text.to_owned(),
            images,
            mode: chat.mode,
            marked: marked.len(),
            marks: chat.feed.marked(marked),
        };
        if let Some(message) = chat.outbox.take(message, &chat.feed) {
            self.run(host, input, chat, message);
        }
    }

    /// Runs `message`'s turn, and then those of the messages sent meanwhile.
    fn run(&self, host: &Host, input: u64, chat: &Chat, message: Message) {
        let (host, chats, outbox) = (host.clone(), self.clone(), chat.outbox.clone());
        let (target, worktree) = (chat.target.clone(), chat.worktree.clone());
        let feed = chat.feed.clone();
        let closed = chat.team.asleep || target.socket.generation() != chat.daemons_gone;
        let wakes = closed && !target.is_project();
        let limit_key = chat.keys.change_limit.clone();
        // Shown here, so it comes before anything else the chat is sent.
        show_sent(&feed, &message);
        tokio::spawn(async move {
            let mut message = message;
            loop {
                let sent = message.clone();
                if let Some(why) = target.socket.unavailable().await {
                    feed.wait(ChatBlockKind::Notice, &why, Some(Opens::FailedTurn));
                    outbox.take_back(sent);
                    outbox.next(TurnEnd::Failed, &host, input, &feed);
                    break;
                }
                let turn = Turn {
                    host: host.clone(),
                    help: chats.help.clone(),
                    target: target.clone(),
                    worktree: worktree.clone(),
                    feed: feed.clone(),
                    feedback: chats.outcomes.feedback(&target),
                    text: message.text,
                    images: message.images,
                    mode: message.mode,
                    marked: message.marked,
                    marks: message.marks,
                    wakes,
                    limit_key: limit_key.clone(),
                    questions: chats.questions.clone(),
                };
                let ended = turn.run(chats.reviews.as_ref(), &chats.outcomes).await;
                chats.notes.look_aside(&target, &feed);
                if let Some(held) = ended.held {
                    let place = (&target, &feed, input);
                    if let Some(again) = Box::pin(chats.after_held(&host, place, sent, held)).await
                    {
                        message = again;
                        continue;
                    }
                }
                let alone = ended.alone && matches!(ended.end, TurnEnd::Finished);
                let alone = alone.then(|| chats.work_alone(&host, input)).flatten();
                // Before those that wait: it goes on with the turn's goal.
                let next = alone.or_else(|| outbox.next(ended.end, &host, input, &feed));
                let Some(next) = next else {
                    break;
                };
                show_sent(&feed, &next);
                message = next;
            }
        });
    }

    /// `ui/input/key`: switches the mode of the next message, not the turn's.
    pub fn key(&self, host: &Host, params: Value) {
        let Ok(p) = serde_json::from_value::<UiInputKeyParams>(params) else {
            return;
        };
        let mut chats = self.lock();
        let Some(chat) = chats
            .get_mut(&p.input.0)
            .filter(|_| p.action == SWITCH_MODE)
        else {
            return;
        };
        chat.mode = chat.mode.switched();
        ai::show_status(host, p.input.0, &chat.target, chat.mode, chat.ai.as_ref());
    }

    /// Takes a `chat/open`: shows what the block stands for.
    pub fn opened(&self, host: &Host, params: Value) {
        let Ok(p) = serde_json::from_value::<ChatOpenParams>(params) else {
            return;
        };
        let chats = self.lock();
        let Some(chat) = chats.values().find(|chat| chat.feed.tab() == p.tab.0) else {
            return;
        };
        let Some(opens) = chat.feed.opens(p.block) else {
            return;
        };
        let (host, worktree) = (host.clone(), chat.target.files(&chat.worktree));
        match opens {
            Opens::FailedTurn => chat.feed.settle(p.block),
            Opens::PlanWait => chat.plan_wait.open(p.block),
            Opens::Agent(agent) => self.open_opened(&host, chat, &agent),
            Opens::Reasons => drop(tokio::spawn(async move { tell(&host, REASONS_HINT).await })),
            Opens::Notes => self.open_notes(&host, chat),
            Opens::Review(review) => {
                tokio::spawn(async move { reviews::focus(&host, review).await });
            }
            Opens::File(words) => drop(tokio::spawn(async move {
                open_file(&host, &worktree, &words).await;
            })),
        }
    }

    /// Takes a `ui/input/closed`: the tab is gone, and so is a running turn,
    /// but for that of an agent that the project's chat opened.
    pub fn closed(&self, params: Value) {
        let Ok(p) = serde_json::from_value::<UiInputRefParams>(params) else {
            return;
        };
        let Some(chat) = self.lock().remove(&p.input.0) else {
            return;
        };
        chat.plan_wait.close();
        self.news.tell();
        if chat.outbox.close() && !self.is_opened(&chat.target) {
            let target = chat.target;
            tokio::task::spawn_blocking(move || {
                if let Err(err) = DaemonClient::new(&target.socket).quiet().call(
                    "agent/cancel",
                    &json!({ "repoPath": target.project_root, "id": target.id }),
                ) {
                    eprintln!("ruvi-harness: cannot cancel {}'s turn: {err}", target.id);
                }
            });
        }
    }
}

/// Shows a message as its turn starts.
fn show_sent(feed: &Feed, message: &Message) {
    feed.settle_failed_turns();
    if !message.text.is_empty() {
        feed.show(chat_output::user_text(&message.text));
    }
    for path in &message.images {
        feed.show(ChatOut::Block(ChatBlockKind::Image, path.clone()));
    }
}

/// How a chat starts.
#[derive(Clone, Debug, Default)]
pub struct Start {
    /// The mode of its first message.
    pub mode: Mode,
    /// The keys of its text box and of the windows it opens.
    pub keys: KeysConfig,
    /// Whether its agent worked before. A team's agent did, in no chat.
    pub goes_on: bool,
    /// Its agent closed, and starts again only with the first message.
    pub asleep: bool,
}

/// Opens the chat tab on `worktree`, with what the chat showed before and
/// its docked input. Returns the input's id.
pub async fn open(
    host: &Host,
    chats: &Chats,
    target: Target,
    worktree: PathBuf,
    start: Start,
) -> Result<u64, HostError> {
    // Before the saved chat is read: a turn that ends in between is in both.
    let missed = chats.missed(&target).await;
    // Read first: a box that is open must send.
    let history = match &chats.saver {
        Some(saver) => saver.read(&target).await,
        None => Ok(Vec::new()),
    };
    // Only an agent that worked before can have work not yet reviewed.
    let earlier = start.goes_on || history.as_ref().is_ok_and(|blocks| !blocks.is_empty());
    let tab_params = TabOpenParams {
        root: target.files(&worktree).to_string_lossy().into_owned(),
        title: Some(target.title()),
        focus: true,
        transcript: false,
        chat: true,
        home: false,
        at_start: false,
    };
    let tab = host
        .request::<_, TabOpenResult>(methods::TAB_OPEN, &tab_params)
        .await?
        .tab
        .0;
    let (ai, images) = ai::open_info(&target, &start).await;
    let input_params = UiInputOpenParams {
        tab: TabRef(tab),
        prompt: Some(INPUT_PROMPT.to_owned()),
        placeholder: Some(target.placeholder().to_owned()),
        keys: ai::box_keys(&target, &start),
        images,
    };
    let input = host
        .request::<_, UiInputOpenResult>(methods::UI_INPUT_OPEN, &input_params)
        .await?
        .input
        .0;
    // An older Ruvi ignores `chat: true` and opens a plain tab.
    let nothing = json!({ "tab": tab, "blocks": [] });
    host.request::<_, Value>(methods::CHAT_PENDING, &nothing)
        .await
        .map_err(|err| match err.code {
            METHOD_NOT_FOUND => HostError {
                message: OLD_RUVI.to_owned(),
                ..err
            },
            _ => err,
        })?;
    let mut feed = Feed::new(host.clone(), tab, chats.news.clone())
        .knowing(chats.opened.of(&target.project_root));
    if let Err(err) = &history {
        let problem = format!("{}: cannot show the earlier messages: {err}", target.id);
        crate::plugin::show(host, true, Level::Warn, problem).await;
    }
    if let Some(saver) = &chats.saver {
        feed = feed.saved(saver.clone(), target.clone(), history.unwrap_or_default());
    }
    chats.outcomes.reopened(&target, &feed);
    // The daemon lets it only read, whatever this says.
    let mode = if target.is_project() {
        Mode::Plan
    } else {
        start.mode
    };
    ai::show_status(host, input, &target, mode, ai.as_ref());
    let chat = Chat {
        daemons_gone: target.socket.generation(),
        target,
        worktree,
        feed,
        outbox: Outbox::default(),
        mode,
        ai,
        keys: start.keys,
        team: InTeam::new(start.asleep),
        plan_wait: ai_plan::PlanWait::default(),
    };
    chats.lock().insert(input, chat);
    chats.news.tell();
    chats.look_at_notes(input);
    chats.catch_up(host, input, missed, earlier);
    Ok(input)
}

#[path = "chat_access.rs"]
mod access;
#[path = "chat_ai.rs"]
mod ai;
pub(crate) use ai::runs as running_ai;
#[path = "chat_ai_plan.rs"]
mod ai_plan;
#[path = "chat_asks.rs"]
mod asks;
#[path = "chat_held.rs"]
mod held;
#[path = "chat_locate.rs"]
mod locate;
#[path = "chat_open_agents.rs"]
mod open_agents;
#[path = "chat_project.rs"]
pub(crate) mod project;
#[path = "chat_reviews.rs"]
mod reviews;
#[path = "chat_sign_in.rs"]
mod sign_in;
#[path = "chat_start_over.rs"]
mod start_over;
#[path = "chat_team.rs"]
mod team;
#[path = "chat_unfinished.rs"]
mod unfinished;
#[path = "chat_watch.rs"]
mod watch;

use asks::InTeam;
pub use asks::{STEP, TEAM_ALLOW, agent_of, one_line, team_place};
pub use locate::{is_running, locate};
use locate::{open_file, tell};
pub use open_agents::{AGENT_ALLOW, PlanLine};

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
