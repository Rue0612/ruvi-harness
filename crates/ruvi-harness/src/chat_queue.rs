//! The messages of a chat, one turn at a time: what is sent while a turn
//! runs waits in the chat, and goes when that turn finishes.
//!
//! A turn that was cancelled or failed, as when its agent is stopped, takes
//! no message after it, and neither does a closed tab. What waited then says
//! so in the chat and goes back to the box.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{ChatBlockKind, InputRef, methods};
use serde_json::{Value, json};

use crate::chat::subject::Subject;
use crate::chat_feed::Feed;
use crate::chat_marks::Mark;
use crate::chat_output::{TurnEnd, clean};
use crate::mode::Mode;
use ruvi_plugin_sdk::tokio::host::Host;

/// Starts the block of a message that waits.
const WAITS: &str = "waiting: ";
/// Put in a waiting message's block once it is sent.
const SENT: &str = "queued message, sent below";
/// Why a message stays unsent.
const CANCELLED: &str = "the turn was cancelled";
const FAILED: &str = "the turn failed";
const CLOSED: &str = "the chat was closed";
const RUVI_CLOSED: &str = "Ruvi was closed";

/// A message as the user sent it.
#[derive(Clone)]
pub struct Message {
    pub text: String,
    /// Image files that go with the text.
    pub images: Vec<String>,
    /// The mode the box showed when it was sent.
    pub mode: Mode,
    /// How many blocks the user marked, and those the chat still had.
    pub marked: usize,
    pub marks: Vec<Mark>,
    /// The goal it is about, in the project's chat.
    pub about: Option<Subject>,
}

#[derive(Default)]
struct State {
    running: bool,
    closed: bool,
    /// Each with the block that shows it waits, if one does.
    waiting: VecDeque<(Option<u64>, Message)>,
}

/// One chat's messages on their way to its agent.
#[derive(Clone, Default)]
pub struct Outbox {
    state: Arc<Mutex<State>>,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the queue usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes messages wait, as they do for a turn, until [`Self::next`].
    pub fn hold(&self) {
        self.lock().running = true;
    }

    /// Whether a turn runs, or messages wait for something else.
    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    /// Takes `message`: returns it when its turn can start now. Otherwise it
    /// waits, and `feed` shows it.
    pub fn take(&self, message: Message, feed: &Feed) -> Option<Message> {
        let mut state = self.lock();
        if !state.running {
            state.running = true;
            return Some(message);
        }
        let words = format!("{WAITS}{}", preview(&message));
        let block = feed.put(ChatBlockKind::Notice, &words);
        state.waiting.push_back((Some(block), message));
        None
    }

    /// `message` did not reach the agent: it goes back to the box with those
    /// that wait, once [`Self::next`] says that its turn failed.
    pub fn take_back(&self, message: Message) {
        self.lock().waiting.push_front((None, message));
    }

    /// The tab is gone. Says whether a turn runs.
    pub fn close(&self) -> bool {
        let mut state = self.lock();
        state.closed = true;
        state.running
    }

    /// The turn ended as `end`: returns the message to send next. When none
    /// may follow, those that wait go back to the box `input`.
    pub fn next(&self, end: TurnEnd, host: &Host, input: u64, feed: &Feed) -> Option<Message> {
        let mut state = self.lock();
        let why = match end {
            _ if state.closed => CLOSED,
            TurnEnd::Cancelled => CANCELLED,
            TurnEnd::Failed => FAILED,
            TurnEnd::Finished => {
                let next = state.waiting.pop_front();
                state.running = next.is_some();
                if next.is_none() {
                    feed.is_free();
                }
                return next.map(|(block, message)| {
                    if let Some(block) = block {
                        feed.update(block, SENT);
                    }
                    message
                });
            }
        };
        state.running = false;
        feed.is_free();
        let mut texts = Vec::new();
        let mut images = Vec::new();
        for (block, message) in state.waiting.drain(..) {
            if let Some(block) = block {
                feed.update(block, &not_sent(why, &preview(&message)));
            }
            if !message.text.is_empty() {
                texts.push(message.text);
            }
            for image in message.images {
                if !images.contains(&image) {
                    images.push(image);
                }
            }
        }
        if !state.closed && (!texts.is_empty() || !images.is_empty()) {
            give_back(host.clone(), input, &texts.join("\n"), &images);
        }
        None
    }
}

fn preview(message: &Message) -> String {
    let text = clean(&message.text);
    let count = message.images.len();
    if count == 0 {
        return text;
    }
    let tag = if count == 1 {
        "[1 image]".to_owned()
    } else {
        format!("[{count} images]")
    };
    if text.is_empty() {
        tag
    } else {
        format!("{text} {tag}")
    }
}

fn not_sent(why: &str, text: &str) -> String {
    format!("not sent, {why}: {text}")
}

/// The messages that `feed` read from the saved chat and that still wait: the
/// Ruvi that had them is closed. They say so, and go back to the box `input`.
pub fn give_back_left(host: &Host, input: u64, feed: &Feed) {
    let mut back = Vec::new();
    for (block, text) in feed.notices(WAITS) {
        feed.update(block, &not_sent(RUVI_CLOSED, &text));
        back.push(text);
    }
    if !back.is_empty() {
        give_back(host.clone(), input, &back.join("\n"), &[]);
    }
}

/// Puts `text` and `images` back in the box, unless the user writes another by now.
fn give_back(host: Host, input: u64, text: &str, images: &[String]) {
    let mut params = json!({
        "input": InputRef(input),
        "text": text,
    });
    if !images.is_empty() {
        params["images"] = json!(images);
    }
    tokio::spawn(async move {
        let restored = host.request::<_, Value>(methods::UI_INPUT_RESTORE, &params);
        if let Err(err) = restored.await {
            eprintln!("ruvi-harness: cannot give a message back: {}", err.message);
        }
    });
}
