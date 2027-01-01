//! A chat opened while its agent works, or after it ended a turn that no
//! Ruvi showed to its end (harness decision `0077`): the daemon tells those
//! turns from their start, and goes on live with one that runs.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender, channel};

use ruvi_harnessd::client::ClientError;
use ruvi_harnessd::peer::{TURN_ENDED, TURN_STARTED, TURNS_KEPT};
use ruvi_plugin_sdk::protocol::METHOD_NOT_FOUND;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::{Chats, Target};
use crate::chat_output::TurnEnd;
use crate::chat_queue::give_back_left;
use crate::chat_showing::Showing;
use crate::daemon::DaemonClient;
use crate::mode::Mode;

/// Shown for a turn that the end of the plan cut. Only the Ruvi that sent its
/// message asks at once: two that ask could both tell the agent to go on.
const PLAN_IS_OUT: &str = "The agent stopped where it was: its AI has no usage left. \
                           Send a message, and the chat asks you how to go on";

/// The turns the daemon keeps of a chat that opens.
pub(super) struct Watching {
    showing: Sender<Showing>,
    last: JoinHandle<Option<Last>>,
}

/// The last of those turns.
struct Last {
    end: TurnEnd,
    /// It ended while this Ruvi watched.
    is_live: bool,
    /// This Ruvi sent its message, in a tab that is closed by now, and
    /// still does what follows a turn.
    sent_here: bool,
    /// The user chose one agent for its plan, here.
    alone: bool,
}

/// Asks the daemon for the turns that `target`'s chat may miss. `None` when
/// there are none. Once this returns, a block that is not in the saved chat
/// yet comes from here.
async fn watch(target: &Target) -> Option<Watching> {
    let (tell, kept) = oneshot::channel();
    let (showing, shown) = channel();
    let target = target.clone();
    let last = tokio::task::spawn_blocking(move || follow(&target, tell, &shown));
    let any = kept.await.unwrap_or(false);
    any.then_some(Watching { showing, last })
}

/// What [`follow`] knows of the turns so far.
#[derive(Default)]
struct Turns {
    showing: Option<Showing>,
    /// One was started and not ended.
    is_open: bool,
    last: Option<Last>,
    mode: Value,
    is_live: bool,
}

impl Turns {
    fn note(&mut self, method: &str, params: &Value) {
        let Some(showing) = &mut self.showing else {
            return;
        };
        if method == TURN_ENDED {
            let error = &params["error"];
            let answer = if error.is_object() {
                Err(ClientError::DaemonError {
                    code: error["code"].as_i64().unwrap_or_default(),
                    message: error["message"].as_str().unwrap_or_default().to_owned(),
                })
            } else {
                Ok(params["result"].clone())
            };
            return self.end(answer);
        }
        showing.note(method, params);
        if method == TURN_STARTED {
            self.is_open = true;
            self.mode = params["mode"].clone();
            self.is_live = params["ended"] != true;
        }
    }

    fn end(&mut self, answer: Result<Value, ClientError>) {
        let Some(showing) = &mut self.showing else {
            return;
        };
        self.is_open = false;
        let sent_here = showing.feed().was_sent_here();
        self.last = Some(Last {
            end: showing.end(answer, Some(PLAN_IS_OUT)),
            is_live: self.is_live,
            sent_here,
            alone: showing.chose_one_agent() && self.mode == json!(Mode::Plan),
        });
    }
}

/// Shows every kept turn of `target`, once `shown` has the chat to do it in.
/// Blocks on the daemon until the last one ended.
fn follow(target: &Target, tell: oneshot::Sender<bool>, shown: &Receiver<Showing>) -> Option<Last> {
    let mut tell = Some(tell);
    let turns = RefCell::new(Turns::default());
    let params = json!({ "repoPath": target.project_root, "id": target.id });
    let answer = DaemonClient::new(&target.socket).call_streaming(
        "turn/watch",
        &params,
        &mut |method, ask| match &mut turns.borrow_mut().showing {
            Some(showing) => showing.ask(method, ask),
            None => Err((METHOD_NOT_FOUND, "the chat is not open".to_owned())),
        },
        &mut |method, params| {
            if method != TURNS_KEPT {
                return turns.borrow_mut().note(method, params);
            }
            let any = params["turns"].as_array().is_some_and(|t| !t.is_empty());
            if let Some(tell) = tell.take() {
                let _ = tell.send(any);
            }
            if any {
                turns.borrow_mut().showing = shown.recv().ok();
            }
        },
    );
    let mut turns = turns.into_inner();
    if let (true, Err(err)) = (turns.is_open, answer) {
        // The daemon is gone in the middle of the turn.
        turns.end(Err(err));
    }
    turns.last
}

impl Chats {
    /// What a chat with `target` that opens now may miss. Chats that are not
    /// saved here miss nothing.
    pub(super) async fn missed(&self, target: &Target) -> Option<Watching> {
        self.saver.as_ref()?;
        watch(target).await
    }

    /// Gives back what waited in a Ruvi that closed. Then shows what the chat
    /// `input` `missed`, or else the review of work from
    /// before, if there was `earlier` work.
    pub(super) fn catch_up(
        &self,
        host: &Host,
        input: u64,
        missed: Option<Watching>,
        earlier: bool,
    ) {
        if let Some(chat) = self.lock().get(&input) {
            give_back_left(host, input, &chat.feed);
        }
        if let Some(missed) = missed {
            self.follow(host, input, missed);
        } else if earlier {
            self.review_unfinished(host, input);
        }
    }

    /// Shows what `watching` tells in the chat `input`, and then does what
    /// follows a turn. Messages wait until it is done.
    pub(super) fn follow(&self, host: &Host, input: u64, watching: Watching) {
        let chats = self.lock();
        let Some(chat) = chats.get(&input) else {
            return;
        };
        chat.outbox.hold();
        let (target, feed) = (chat.target.clone(), chat.feed.clone());
        let showing = Showing::new(
            host.clone(),
            target,
            &chat.worktree,
            feed,
            &chat.keys.change_limit,
        )
        .listing(&self.questions);
        let _ = watching.showing.send(showing);
        drop(chats);
        let (host, this) = (host.clone(), self.clone());
        tokio::spawn(async move {
            let last = watching.last.await.ok().flatten();
            this.after_kept(&host, input, last).await;
        });
    }

    async fn after_kept(&self, host: &Host, input: u64, last: Option<Last>) {
        let last = last.unwrap_or(Last {
            end: TurnEnd::Finished,
            is_live: false,
            sent_here: false,
            alone: false,
        });
        if let Some(reviews) = self.reviews.clone()
            && !last.sent_here
        {
            self.open_unfinished(host, input, &reviews, !last.is_live)
                .await;
        }
        // What the user writes doesn't wait for a turn of the past.
        let end = if last.is_live {
            last.end
        } else {
            TurnEnd::Finished
        };
        let alone = last.alone && end == TurnEnd::Finished;
        let alone = alone.then(|| self.work_alone(host, input)).flatten();
        let chats = self.lock();
        let Some(chat) = chats.get(&input) else {
            return;
        };
        let next = alone.or_else(|| chat.outbox.next(end, host, input, &chat.feed));
        if let Some(message) = next {
            self.run(host, input, chat, message);
        }
    }
}

#[cfg(test)]
#[path = "chat_watch_tests.rs"]
mod tests;
