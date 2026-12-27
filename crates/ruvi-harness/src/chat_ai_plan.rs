//! The card of a chat whose AI's plan ran out (harness decision `0075`). The
//! agent stopped where it was, and only the user lets it go on. Any chat, and
//! the pending list, answers for all agents on that plan.

use std::path::Path;

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::plan_limits::Answer;
use ruvi_plugin_sdk::protocol::{
    ChatBlockKind, ChatBlockRef, ConfirmChoice, TabRef, UiConfirmParams, UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::held::After;
use super::{Chats, Target, running_ai};
use crate::agent_list_watcher::RETRY;
use crate::agents_map_cards::Running;
use crate::ai_plan::{ANOTHER, AiPlan, answer_of};
use crate::chat_feed::Feed;
use crate::chat_output;
use crate::chat_turn::Reached;
use crate::models_view::{For, Who, ask};

/// Shown when the daemon can't say whose plan it was.
const UNKNOWN: &str = "its AI has no usage left";
/// What the agent does while the chat asks.
const STOPPED: &str = "The agent stopped where it was and keeps its memory and files.";

/// How a card ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Over {
    /// The agent goes on: the plan works again, or the user said so.
    GoesOn,
    /// The same, for money.
    Paid,
    Another,
    Stopped,
}

impl Over {
    /// What comes of an answer. `None` while agents wait.
    const fn of(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Now => Some(Self::GoesOn),
            Answer::Extra => Some(Self::Paid),
            Answer::Stop => Some(Self::Stopped),
            Answer::Wait => None,
        }
    }

    const fn words(self, reached: Reached) -> &'static str {
        match (self, reached) {
            (Self::GoesOn, _) => "The agent goes on.",
            (Self::Paid, _) => "The agent goes on with paid extra usage until the plan renews.",
            (Self::Another, _) => {
                "Choose the AI, then send your message from the box. It reads the messages above."
            }
            (Self::Stopped, Reached::Start) => "Stopped. Your message is back in the box.",
            (Self::Stopped, Reached::Midway) => "The agent stopped where it was.",
        }
    }
}

/// What the card asks about `plan`, or says while agents wait.
fn asks(plan: &AiPlan) -> String {
    if plan.is_awaited() {
        let when = plan.when();
        return format!("{when} The agent then goes on by itself, while this chat is open.");
    }
    format!("{} {STOPPED} {}", plan.when(), plan.shared())
}

/// Asks the daemon for the agents, or for the next change after `seen`.
/// A thread of its own waits, so that it never keeps the plugin running.
async fn running(socket: &Path, seen: Option<u64>) -> Result<Running, ()> {
    let client = DaemonClient::new(socket);
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let params = seen.map_or(Value::Null, |seen| json!({ "seen": seen }));
        let running = client
            .call("agent/list", &params)
            .ok()
            .and_then(|answer| serde_json::from_value(answer).ok())
            .ok_or(());
        let _ = tx.send(running);
    });
    rx.await.unwrap_or(Err(()))
}

/// The daemon's plan of `agent`, and the number of that answer. `None` for a
/// plan that works again.
async fn look(socket: &Path, agent: &str, seen: Option<u64>) -> Result<(Option<AiPlan>, u64), ()> {
    let now = running(socket, seen).await?;
    let mut plans = now.teams.plans.into_iter();
    Ok((plans.find(|plan| plan.agent == agent), now.seen))
}

/// Ends once the daemon tells something else of `plan`.
async fn changed(socket: &Path, plan: &AiPlan, mut seen: Option<u64>) {
    loop {
        match look(socket, &plan.agent, seen).await {
            Ok((now, _)) if now.as_ref() != Some(plan) => return,
            Ok((_, number)) => seen = Some(number),
            // A daemon that starts again counts from the start.
            Err(()) => {
                seen = None;
                tokio::time::sleep(RETRY).await;
            }
        }
    }
}

impl Chats {
    /// Asks what to do about the plan that ran out, in the chat `feed` of
    /// `target` with the box `input`.
    pub(super) async fn ask_about_plan(
        &self,
        host: &Host,
        (target, feed, input): (&Target, &Feed, u64),
        reached: Reached,
    ) -> After {
        let Some(ai) = running_ai(target).await else {
            feed.show(chat_output::note("error", UNKNOWN));
            return After::Stop;
        };
        // The block that asks, once there is one, and the plan's title.
        let mut card: Option<(u64, String)> = None;
        let over = loop {
            let Ok((plan, seen)) = look(&target.socket, &ai.agent, None).await else {
                feed.show(chat_output::note("error", UNKNOWN));
                break Over::Stopped;
            };
            let Some(plan) = plan else {
                break Over::GoesOn;
            };
            if let Some(over) = plan.answer.and_then(Over::of) {
                break over;
            }
            let block = show(feed, card.as_ref().map(|(block, _)| *block), &plan).await;
            card = Some((block, plan.title()));
            let chosen = tokio::select! {
                biased;
                () = changed(&target.socket, &plan, Some(seen)) => continue,
                chosen = choose(host, feed.tab(), block, &plan) => chosen,
            };
            match chosen.as_deref() {
                // The question left with the chat: it stops here only.
                None => break Over::Stopped,
                Some(ANOTHER) => {
                    self.show_models(host, target, input).await;
                    break Over::Another;
                }
                Some(id) => {
                    let Some(answer) = answer_of(id) else {
                        break Over::Stopped;
                    };
                    let params = json!({ "agent": plan.agent, "answer": answer });
                    match ask(&target.socket, "plan/answer", params).await {
                        // The next answer of the daemon may be about a newer
                        // turn, so this one counts for the chat that gave it.
                        Ok(_) => {
                            if let Some(over) = Over::of(answer) {
                                break over;
                            }
                        }
                        // It changed meanwhile: the card shows it as it is.
                        Err(problem) => feed.show(chat_output::note("error", &problem)),
                    }
                }
            }
        };
        if let Some((block, title)) = card {
            feed.settle(block);
            feed.update(block, &format!("{title}\n{}", over.words(reached)));
        }
        match over {
            Over::GoesOn | Over::Paid => After::GoOn,
            Over::Another => After::Another,
            Over::Stopped => After::Stop,
        }
    }

    /// Opens the window of AI models for the chat in box `input`.
    async fn show_models(&self, host: &Host, target: &Target, input: u64) {
        let of_chat = self
            .lock()
            .get(&input)
            .map(|chat| (chat.ai.clone(), chat.keys.clone()));
        if let Some((now, keys)) = of_chat {
            let who = Who::Chat(input);
            let one = Some(For { who, now });
            self.models
                .show(host, target.socket.clone(), keys, one)
                .await;
        }
    }
}

/// Shows `plan` in `block`, or in a new one. It waits for the user until
/// they chose to wait for the plan.
async fn show(feed: &Feed, block: Option<u64>, plan: &AiPlan) -> u64 {
    let words = format!("{}\n{}", plan.title(), asks(plan));
    let block = match block {
        Some(block) => {
            feed.update(block, &words);
            block
        }
        None => feed.wait(ChatBlockKind::Permission, &words, None),
    };
    if plan.is_awaited() {
        feed.settle(block);
    }
    // Ruvi must have the block before the question names it.
    let shown = feed.clone();
    let _ = tokio::task::spawn_blocking(move || shown.wait_shown()).await;
    block
}

/// Takes its question back when it is dropped unanswered.
struct Asked<'a> {
    host: &'a Host,
    id: Option<u64>,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.host.cancel(id);
        }
    }
}

/// The choice of the user on the card, or `None` when it left unanswered.
async fn choose(host: &Host, tab: u64, block: u64, plan: &AiPlan) -> Option<String> {
    let choices = plan.choices(true);
    // Never what costs money.
    let free = |choice: &&ConfirmChoice| answer_of(&choice.id) != Some(Answer::Extra);
    let first = choices.iter().find(free).map(|choice| choice.id.clone());
    let card = UiConfirmParams {
        title: plan.title(),
        message: asks(plan),
        default_id: first,
        choices,
        cancel_id: None,
        // The approve key is for an agent's asks; this one may cost money.
        approve_id: None,
        chat: Some(ChatBlockRef {
            tab: TabRef(tab),
            block,
        }),
    };
    let (id, answer) = host.start_request(methods::UI_CONFIRM, &card).ok()?;
    let mut asked = Asked { host, id: Some(id) };
    let answer: Value = answer.await.ok()?.ok()?;
    asked.id = None;
    let answer = serde_json::from_value::<UiConfirmResult>(answer);
    answer.ok()?.choice
}
