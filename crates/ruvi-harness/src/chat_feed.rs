//! One chat tab's blocks on their way to Ruvi (Ruvi ADR 0032): their ids,
//! what opening each one shows, and which of them wait for the user.
//!
//! Every call goes out through one task, in order. A refused call (the tab
//! is gone) is dropped: nothing is left to show it on.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::chats::messages::Block;
use ruvi_plugin_sdk::protocol::{
    ChatAppendParams, ChatBlock, ChatBlockKind, ChatPendingParams, ChatPlaceParams, ChatTask,
    ChatUpdateParams, TabRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::chat::Target;
use crate::chat_history::{Saver, TOGETHER, writer};
use crate::chat_opened::OpenedHere;
use crate::chat_output::{ChatOut, clean};
use crate::news::News;

#[path = "chat_feed_find.rs"]
mod find;
#[path = "chat_feed_stream.rs"]
mod stream;
#[path = "chat_feed_tasks.rs"]
mod tasks;
#[path = "chat_feed_turn.rs"]
mod turn;

use stream::Stream;
use turn::{Place, TurnBlocks};

/// Blocks Ruvi keeps in a chat; the oldest go first (`:help plugin-api`).
const KEPT_BLOCKS: u64 = 2000;
/// Longest text put in one block, in characters. Ruvi takes twice as much; a
/// longer reply goes on in a new block.
const BLOCK_CHARS: usize = 32 * 1024;
/// Stands for a block that the chat no longer has. Theirs start at 1.
const NO_BLOCK: u64 = 0;

/// What opening a block shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opens {
    /// A review, by Ruvi's id.
    Review(u64),
    /// The file a tool call names, if it names one: the agent's words.
    File(String),
    /// A turn that failed. Seeing it is all there is to do.
    FailedTurn,
    /// The notes of the chat's agent that wait.
    Notes,
    /// The reasons that go with the user's next message.
    Reasons,
    /// A settled plan wait notice; opening it offers to change the choice.
    PlanWait,
    /// The chat of an agent that this chat opened, by its id.
    Agent(String),
}

impl Opens {
    /// What the saved chat keeps of it: the words of a block that names a
    /// file or an agent.
    fn names(&self) -> Option<&str> {
        match self {
            Self::File(names) | Self::Agent(names) => Some(names),
            _ => None,
        }
    }
}

/// Where a saved block came from: the tab that showed it first and its
/// number there.
pub type Origin = (String, u64);

/// Where a tab's blocks are saved.
struct Keep {
    saver: Saver,
    target: Target,
    writer: String,
}

/// What the feed's task does next.
enum Call {
    /// Calls Ruvi, and waits for its answer.
    Host(&'static str, Value),
    /// Appends streamed text to one open block; consecutive writes for the
    /// same tab and block merge while an earlier call is in flight.
    Write { tab: u64, block: u64, text: String },
    /// Says that every call before it was answered.
    Reached(std::sync::mpsc::Sender<()>),
}

/// A handle on one chat tab's blocks.
#[derive(Clone)]
pub struct Feed {
    tab: u64,
    calls: mpsc::UnboundedSender<Call>,
    /// Told when what waits for the user changes.
    news: News,
    keep: Option<Arc<Keep>>,
    /// What is known of the agents that the chat opened.
    agents: OpenedHere,
    /// The turn whose blocks this handle shows, if the daemon named it.
    turn: Option<Arc<TurnBlocks>>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    last_id: u64,
    streaming: Option<Stream>,
    /// What each block shows.
    shown: BTreeMap<u64, (ChatBlockKind, String)>,
    opens: BTreeMap<u64, Opens>,
    waiting: BTreeSet<u64>,
    /// The blocks read from the saved chat, and those of kept turns.
    origins: BTreeMap<u64, Origin>,
    /// What the lines of agents say.
    tasks: BTreeMap<u64, ChatTask>,
}

impl Feed {
    /// A feed for the chat in `tab`, which tells `news` when what waits for
    /// the user changes.
    pub fn new(host: Host, tab: u64, news: News) -> Self {
        let (calls, rx) = mpsc::unbounded_channel::<Call>();
        tokio::spawn(stream::drain(host, rx));
        Self {
            tab,
            calls,
            news,
            keep: None,
            agents: OpenedHere::default(),
            turn: None,
            state: Arc::default(),
        }
    }

    /// Shows `history`, what `target`'s chat showed before, and saves what
    /// comes after it.
    #[must_use]
    pub fn saved(mut self, saver: Saver, target: Target, history: Vec<Block>) -> Self {
        self.keep = Some(Arc::new(Keep {
            saver,
            target,
            writer: writer(),
        }));
        let mut state = self.lock();
        let mut shown = Vec::new();
        for block in history {
            // Another version may know more kinds.
            let Ok(kind) = serde_json::from_value::<ChatBlockKind>(json!(block.kind)) else {
                continue;
            };
            let text = cut_chars(&clean(&block.text), BLOCK_CHARS);
            state.last_id += 1;
            let id = state.last_id;
            state.shown.insert(id, (kind, text.clone()));
            state.origins.insert(id, (block.writer, block.block));
            let opens = block.names.map(|names| match kind {
                ChatBlockKind::Task | ChatBlockKind::Subtask => Opens::Agent(names),
                _ => Opens::File(names),
            });
            let task = self.task(kind, opens.as_ref());
            state.tasks.extend(task.clone().map(|task| (id, task)));
            state.opens.extend(opens.map(|opens| (id, opens)));
            shown.push(plain(id, kind, text, task));
        }
        drop(state);
        let tab = TabRef(self.tab);
        for blocks in shown.chunks(TOGETHER) {
            let blocks = blocks.to_vec();
            self.call(methods::CHAT_APPEND, &ChatAppendParams { tab, blocks });
        }
        self
    }

    /// Saves block `id` as it is now.
    fn keep(&self, state: &State, id: u64) {
        let (Some(keep), Some((kind, text))) = (&self.keep, state.shown.get(&id)) else {
            return;
        };
        let origin = state.origins.get(&id).cloned();
        let (writer, block) = origin.unwrap_or_else(|| (keep.writer.clone(), id));
        let block = Block {
            writer,
            block,
            kind: json!(kind).as_str().unwrap_or_default().to_owned(),
            text: text.clone(),
            names: state
                .opens
                .get(&id)
                .and_then(Opens::names)
                .map(str::to_owned),
            // The daemon says when.
            at: None,
        };
        keep.saver.save(&keep.target, block);
    }

    /// Saves the text that still streams.
    pub fn flush(&self) {
        let state = self.lock();
        if let Some(stream) = &state.streaming {
            self.keep(&state, stream.id);
        }
    }

    /// What names `block` in the saved chat.
    #[must_use]
    pub fn origin(&self, block: u64) -> Option<Origin> {
        let writer = || Some((self.keep.as_ref()?.writer.clone(), block));
        self.lock().origins.get(&block).cloned().or_else(writer)
    }

    /// The block read from `origin` waits for the user again. Returns its id
    /// in this tab, if the tab has it.
    pub fn wait_again(&self, origin: &Origin, opens: Opens) -> Option<u64> {
        let mut state = self.lock();
        let id = *state.origins.iter().find(|(_, from)| *from == origin)?.0;
        state.opens.insert(id, opens);
        state.waiting.insert(id);
        self.send_waiting(&state);
        Some(id)
    }

    /// The tab the chat is in.
    #[must_use]
    pub const fn tab(&self) -> u64 {
        self.tab
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn call(&self, method: &'static str, params: &impl Serialize) {
        let _ = self.calls.send(Call::Host(method, json!(params)));
    }

    /// Shows what the turn wrote. A tool's block opens the file it names.
    pub fn show(&self, out: ChatOut) {
        match out {
            ChatOut::Stream(text) => self.stream(&text),
            ChatOut::Block(kind, text) => {
                self.block(kind, &text, None, false);
            }
            ChatOut::Tool { text, names } => {
                self.block(ChatBlockKind::Tool, &text, Some(Opens::File(names)), false);
            }
            ChatOut::Opened { agent, task } => {
                self.block(
                    ChatBlockKind::Subtask,
                    &task,
                    Some(Opens::Agent(agent)),
                    false,
                );
            }
        }
    }

    /// Adds a block and returns its id.
    pub fn put(&self, kind: ChatBlockKind, text: &str) -> u64 {
        self.block(kind, text, None, false)
    }

    /// Adds a block that waits for the user and returns its id.
    pub fn wait(&self, kind: ChatBlockKind, text: &str, opens: Option<Opens>) -> u64 {
        self.block(kind, text, opens, true)
    }

    /// Adds a block that asks the user for a yes, and returns its id. The one
    /// of an earlier tab that asks the same and got no answer waits again.
    pub fn ask(&self, text: &str) -> u64 {
        let mut state = self.lock();
        let same = |(id, (kind, shown)): &(&u64, &(ChatBlockKind, String))| {
            *kind == ChatBlockKind::Permission && shown == text && !state.waiting.contains(id)
        };
        let Some(id) = state.shown.iter().rev().find(same).map(|(id, _)| *id) else {
            drop(state);
            return self.wait(ChatBlockKind::Permission, text, None);
        };
        state.waiting.insert(id);
        self.send_waiting(&state);
        id
    }

    /// Says over the chat where it is on the map. An older Ruvi has no such
    /// line.
    pub fn place(&self, place: &ChatPlaceParams) {
        self.call(methods::CHAT_PLACE, place);
    }

    /// Blocks until Ruvi has every block shown so far, so a question can
    /// name one.
    pub fn wait_shown(&self) {
        let (told, reached) = std::sync::mpsc::channel();
        if self.calls.send(Call::Reached(told)).is_ok() {
            let _ = reached.recv();
        }
    }

    /// Replaces a block's text.
    pub fn update(&self, block: u64, text: &str) {
        let mut state = self.lock();
        self.change(&mut state, block, text, false);
        self.keep(&state, block);
    }

    /// Replaces a block's text even when the feed already holds the same text.
    pub fn refresh(&self, block: u64, text: &str) {
        let mut state = self.lock();
        self.change(&mut state, block, text, true);
        self.keep(&state, block);
    }

    /// Sets or clears what opening `block` does.
    pub fn set_opens(&self, block: u64, opens: Option<Opens>) {
        let mut state = self.lock();
        match opens {
            Some(opens) => {
                state.opens.insert(block, opens);
            }
            None => {
                state.opens.remove(&block);
            }
        }
    }

    fn change(&self, state: &mut State, block: u64, text: &str, force: bool) {
        let text = cut_chars(text, BLOCK_CHARS);
        if let Some((_, shown)) = state.shown.get_mut(&block) {
            if !force && *shown == text {
                return;
            }
            shown.clone_from(&text);
        }
        let tab = TabRef(self.tab);
        let params = ChatUpdateParams {
            tab,
            block,
            text,
            task: None,
        };
        self.call(methods::CHAT_UPDATE, &params);
    }

    /// The block no longer waits for the user.
    pub fn settle(&self, block: u64) {
        self.settle_where(|id, _| id == block);
    }

    /// Whether a turn that failed waits for the user.
    pub fn has_failed_turn(&self) -> bool {
        let state = self.lock();
        let mut waiting = state.waiting.iter();
        waiting.any(|id| state.opens.get(id) == Some(&Opens::FailedTurn))
    }

    /// No failed turn waits for the user any more.
    pub fn settle_failed_turns(&self) {
        self.settle_where(|_, opens| opens == Some(&Opens::FailedTurn));
    }

    /// What opening `block` shows, if anything.
    #[must_use]
    pub fn opens(&self, block: u64) -> Option<Opens> {
        self.lock().opens.get(&block).cloned()
    }

    fn settle_where(&self, settled: impl Fn(u64, Option<&Opens>) -> bool) {
        let mut state = self.lock();
        let State { opens, waiting, .. } = &mut *state;
        let before = waiting.len();
        waiting.retain(|id| !settled(*id, opens.get(id)));
        if waiting.len() < before {
            self.send_waiting(&state);
        }
    }

    fn send_waiting(&self, state: &State) {
        let blocks = state.waiting.iter().copied().collect();
        let tab = TabRef(self.tab);
        self.call(methods::CHAT_PENDING, &ChatPendingParams { tab, blocks });
        self.news.tell();
    }

    fn block(&self, kind: ChatBlockKind, text: &str, opens: Option<Opens>, waits: bool) -> u64 {
        let mut state = self.lock();
        let name = self.turn.as_ref().map(|turn| turn.name());
        self.named(&mut state, name, (kind, text), opens, waits)
    }

    /// Adds the block `name`, or changes the one the chat has.
    fn named(
        &self,
        state: &mut State,
        name: Option<Origin>,
        (kind, text): (ChatBlockKind, &str),
        opens: Option<Opens>,
        waits: bool,
    ) -> u64 {
        self.end_stream(state);
        let id = match self.find_or_append(state, name, (kind, text), opens.as_ref()) {
            (NO_BLOCK, _) => return NO_BLOCK,
            (id, true) => id,
            (id, false) => {
                self.change(state, id, text, false);
                id
            }
        };
        if let Some(opens) = opens {
            state.opens.insert(id, opens);
        }
        self.keep(state, id);
        if waits {
            state.waiting.insert(id);
            self.send_waiting(state);
        }
        id
    }

    /// The id of the block `name`, and whether it is a new one, with `text`.
    fn find_or_append(
        &self,
        state: &mut State,
        name: Option<Origin>,
        (kind, text): (ChatBlockKind, &str),
        opens: Option<&Opens>,
    ) -> (u64, bool) {
        match name.as_ref().map(|name| state.place_of(name)) {
            Some(Place::At(id)) => return (id, false),
            Some(Place::Dropped) => return (NO_BLOCK, false),
            Some(Place::Nowhere) | None => {}
        }
        let task = self.task(kind, opens);
        let id = self.append(state, kind, cut_chars(text, BLOCK_CHARS), task);
        if let Some(name) = name {
            state.origins.insert(id, name);
        }
        (id, true)
    }

    fn append(
        &self,
        state: &mut State,
        kind: ChatBlockKind,
        text: String,
        task: Option<ChatTask>,
    ) -> u64 {
        state.last_id += 1;
        let id = state.last_id;
        // Ruvi refuses a list that names a block it dropped.
        let oldest = (id + 1).saturating_sub(KEPT_BLOCKS);
        state.shown = state.shown.split_off(&oldest);
        state.opens = state.opens.split_off(&oldest);
        state.waiting = state.waiting.split_off(&oldest);
        state.origins = state.origins.split_off(&oldest);
        state.tasks = state.tasks.split_off(&oldest);
        state.shown.insert(id, (kind, text.clone()));
        state.tasks.extend(task.clone().map(|task| (id, task)));
        let blocks = vec![plain(id, kind, text, task)];
        let tab = TabRef(self.tab);
        self.call(methods::CHAT_APPEND, &ChatAppendParams { tab, blocks });
        id
    }
}

/// A block whose message is about nothing in particular.
const fn plain(id: u64, kind: ChatBlockKind, text: String, task: Option<ChatTask>) -> ChatBlock {
    ChatBlock {
        id,
        kind,
        text,
        task,
        subject: None,
    }
}

/// The file in `worktree` that a tool call's words name: `src/lib.rs`, or
/// its whole path. The words come from the agent, so anything that is not a
/// file inside its worktree, links followed, is nothing.
#[must_use]
pub fn named_file(worktree: &Path, words: &str) -> Option<PathBuf> {
    let root = worktree.canonicalize().ok()?;
    let file = root.join(words).canonicalize().ok()?;
    (file.starts_with(&root) && file.is_file()).then_some(file)
}

#[cfg(test)]
#[path = "chat_feed_tests.rs"]
mod tests;
