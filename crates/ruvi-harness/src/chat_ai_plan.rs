//! The card of a chat whose AI's plan ran out (harness decision `0075`). The
//! agent stopped where it was, and only the user lets it go on. Any chat, and
//! the pending list, answers for all agents on that plan.

use ruvi_harnessd::plan_limits::Answer;
use ruvi_plugin_sdk::protocol::{
    ChatBlockKind, ChatBlockRef, ConfirmChoice, ConfirmKind, TabRef, UiConfirmParams,
    UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::asks::agent_of;
use super::held::After;
use super::{Chats, Target, running_ai};
use crate::agents_map::{RETRY, running};
use crate::ai_plan::{ANOTHER, AiPlan, answer_of};
use crate::chat_feed::{Feed, Opens};
use crate::chat_output;
use crate::chat_turn::Reached;
use crate::daemon::Daemon;
use crate::models_rows::Role;
use crate::models_view::{For, Who, ask};

/// Shown when the daemon can't say whose plan it was.
const UNKNOWN: &str = "its AI has no usage left";
/// What the agent does while the chat asks.
const STOPPED: &str = "The agent stopped where it was and keeps its memory and files.";
/// Non-destructive cancel choice on the on-demand wait override prompt.
const KEEP_WAITING: &str = "keep_waiting";

/// Signals between a chat's event handlers (`chat/open`, `ui/input/closed`)
/// and an active plan-wait loop.
pub(super) struct PlanWait {
    opened: watch::Sender<(u64, u64)>,
    closed: watch::Sender<bool>,
}

impl Default for PlanWait {
    fn default() -> Self {
        Self {
            opened: watch::Sender::new((0, 0)),
            closed: watch::Sender::new(false),
        }
    }
}

impl PlanWait {
    /// Notes that the user opened plan-wait `block`.
    pub(super) fn open(&self, block: u64) {
        self.opened.send_modify(|(seq, id)| {
            *seq += 1;
            *id = block;
        });
    }

    /// Notes that the chat tab closed.
    pub(super) fn close(&self) {
        self.closed.send_replace(true);
    }

    fn subscribe(&self) -> (watch::Receiver<(u64, u64)>, watch::Receiver<bool>) {
        (self.opened.subscribe(), self.closed.subscribe())
    }
}

/// Waits until the user opens `block`. Returns `false` if the chat closed.
async fn opened_block(rx: &mut watch::Receiver<(u64, u64)>, block: u64) -> bool {
    loop {
        if rx.changed().await.is_err() {
            return false;
        }
        if rx.borrow_and_update().1 == block {
            return true;
        }
    }
}

/// Waits until the chat tab closes.
async fn closed(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|closed| *closed).await;
}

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

/// What the block shows for `plan`, including the open-to-change hint while waiting.
fn asks(plan: &AiPlan) -> String {
    if plan.is_awaited() {
        return format!(
            "{} Open this block to change your choice.",
            asks_prompt(plan)
        );
    }
    asks_prompt(plan)
}

/// What the confirmation prompt says for `plan`.
fn asks_prompt(plan: &AiPlan) -> String {
    if plan.is_awaited() {
        let when = plan.when();
        return format!("{when} The agent then goes on by itself, while this chat is open.");
    }
    format!("{} {STOPPED} {}", plan.when(), plan.shared())
}

/// The daemon's plan of `agent`, and the number of that answer. `None` for a
/// plan that works again.
async fn look(
    socket: &Daemon,
    agent: &str,
    seen: Option<u64>,
) -> Result<(Option<AiPlan>, u64), ()> {
    let now = running(socket, seen).await.map_err(drop)?;
    let mut plans = now.teams.plans.into_iter();
    Ok((plans.find(|plan| plan.agent == agent), now.seen))
}

/// Ends once the daemon tells something else of `plan`.
async fn changed(socket: &Daemon, plan: &AiPlan, mut seen: Option<u64>) {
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
        let Some((mut open_rx, mut closed_rx)) = self
            .lock()
            .get(&input)
            .map(|chat| chat.plan_wait.subscribe())
        else {
            return After::Stop;
        };
        let Some(ai) = running_ai(target).await else {
            feed.show(chat_output::note("error", UNKNOWN));
            return After::Stop;
        };
        // The block that asks, once there is one, and the plan's title.
        let mut card: Option<(u64, String)> = None;
        let mut refresh = false;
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
            open_rx.borrow_and_update();
            let block = show(feed, card.as_ref().map(|(block, _)| *block), &plan, refresh).await;
            refresh = false;
            card = Some((block, plan.title()));
            if plan.is_awaited() {
                let opened = tokio::select! {
                    biased;
                    () = closed(&mut closed_rx) => break Over::Stopped,
                    () = changed(&target.socket, &plan, Some(seen)) => continue,
                    opened = opened_block(&mut open_rx, block) => opened,
                };
                if !opened {
                    break Over::Stopped;
                }
            }
            let waits = !plan.is_awaited();
            let _listed = waits.then(|| self.questions.in_chat(agent_of(target), &plan.title()));
            let chosen = tokio::select! {
                biased;
                () = closed(&mut closed_rx) => break Over::Stopped,
                () = changed(&target.socket, &plan, Some(seen)) => continue,
                chosen = choose(host, feed.tab(), block, &plan) => chosen,
            };
            if let Some(over) =
                Box::pin(self.apply_choice(host, (target, feed, input), &plan, chosen.as_deref()))
                    .await
            {
                break over;
            }
            refresh = plan.is_awaited();
        };
        if let Some((block, title)) = card {
            feed.settle(block);
            feed.set_opens(block, None);
            feed.update(block, &format!("{title}\n{}", over.words(reached)));
        }
        match over {
            Over::GoesOn | Over::Paid => After::GoOn,
            Over::Another => After::Another,
            Over::Stopped => After::Stop,
        }
    }

    /// Applies the user's `chosen` option for `plan`, returning `Some(over)` when
    /// waiting ends or `None` to keep looping.
    async fn apply_choice(
        &self,
        host: &Host,
        (target, feed, input): (&Target, &Feed, u64),
        plan: &AiPlan,
        chosen: Option<&str>,
    ) -> Option<Over> {
        match chosen {
            // While awaited, cancelling or keeping the wait returns to passive wait.
            None | Some(KEEP_WAITING) if plan.is_awaited() => None,
            // The question left with the chat: it stops here only.
            None => Some(Over::Stopped),
            Some(ANOTHER) => {
                Box::pin(self.show_models(host, target, input)).await;
                Some(Over::Another)
            }
            Some(id) => {
                let Some(answer) = answer_of(id) else {
                    return (!plan.is_awaited()).then_some(Over::Stopped);
                };
                let params = json!({ "agent": plan.agent, "answer": answer });
                match ask(&target.socket, "plan/answer", params).await {
                    // The next answer of the daemon may be about a newer
                    // turn, so this one counts for the chat that gave it.
                    Ok(_) => Over::of(answer),
                    // It changed meanwhile: the card shows it as it is.
                    Err(problem) => {
                        feed.show(chat_output::note("error", &problem));
                        None
                    }
                }
            }
        }
    }

    /// Opens the window of AI models for the chat in box `input`.
    async fn show_models(&self, host: &Host, target: &Target, input: u64) {
        let of_chat = self
            .lock()
            .get(&input)
            .map(|chat| (chat.ai.clone(), chat.keys.clone()));
        let Some((now, keys)) = of_chat else {
            return;
        };
        let socket = target.socket.clone();
        if target.is_project() {
            let role = Role::Orchestrator;
            self.models.show_role(host, socket, keys, role).await;
        } else {
            let who = Who::Chat(input);
            let one = Some(For { who, now });
            self.models.show(host, socket, keys, one).await;
        }
    }
}

/// Shows `plan` in `block`, or in a new one. It waits for the user until
/// they chose to wait for the plan.
async fn show(feed: &Feed, block: Option<u64>, plan: &AiPlan, refresh: bool) -> u64 {
    let words = format!("{}\n{}", plan.title(), asks(plan));
    let block = match block {
        Some(block) if refresh => {
            feed.refresh(block, &words);
            block
        }
        Some(block) => {
            feed.update(block, &words);
            block
        }
        None if plan.is_awaited() => feed.put(ChatBlockKind::Permission, &words),
        None => feed.wait(ChatBlockKind::Permission, &words, None),
    };
    if plan.is_awaited() {
        feed.settle(block);
        feed.set_opens(block, Some(Opens::PlanWait));
    } else {
        feed.set_opens(block, None);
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
    let mut choices = Vec::new();
    let (default_id, cancel_id) = if plan.is_awaited() {
        choices.push(ConfirmChoice {
            id: KEEP_WAITING.to_owned(),
            label: "Keep waiting".to_owned(),
            shortcut: None,
        });
        choices.extend(plan.choices(true));
        (Some(KEEP_WAITING.to_owned()), Some(KEEP_WAITING.to_owned()))
    } else {
        choices = plan.choices(true);
        // Never what costs money.
        let free = |choice: &&ConfirmChoice| answer_of(&choice.id) != Some(Answer::Extra);
        let first = choices.iter().find(free).map(|choice| choice.id.clone());
        (first, None)
    };
    let card = UiConfirmParams {
        title: plan.title(),
        message: asks_prompt(plan),
        kind: ConfirmKind::Plain,
        default_id,
        choices,
        cancel_id,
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
