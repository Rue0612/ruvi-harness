//! One turn of a chat: a message to the agent, the output it streams back,
//! and the review of its work (harness decision `0005`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ruvi_harnessd::agent_team::{AGENT_TEAM, CHOICE, TeamChoice};
use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::peer::{AGENT_CONFIRM, AGENT_OUTPUT};
use ruvi_plugin_sdk::protocol::{ChatBlockKind, ChatBlockRef, METHOD_NOT_FOUND, TabRef};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::{Target, is_running};
use crate::chat_feed::{Feed, Opens};
use crate::chat_history::{REMADE, find, start_again};
use crate::chat_marks::{Mark, Marked};
use crate::chat_output::{self, ChatOut, TurnEnd, TurnOutput};
use crate::confirm;
use crate::home_launch::signed_out;
use crate::mode::Mode;
use crate::outcome::{Feedback, Outcomes};
use crate::review::{self, Reviews};
use crate::team_card;

/// Follows the number of marked messages the agent does not get.
const MARKS_LEFT_OUT: &str =
    "marked message(s) did not reach the agent: too much text, or gone from the chat";
/// Separates what the harness says ahead of a message from the user's words.
const MESSAGE_FOLLOWS: &str = "The user's message follows.";

/// How a turn ended.
pub struct Ended {
    pub end: TurnEnd,
    /// The user chose one agent for the plan of a turn that only read.
    pub alone: bool,
    /// It can go on once something outside it changed.
    pub held: Option<Held>,
}

/// Why a turn stopped that can go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The agent's sign-in ended.
    SignedOut(Reached),
    /// The plan of its AI ran out.
    PlanIsOut(Reached),
}

/// How far a held turn came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    /// The agent did nothing with the message.
    Start,
    /// It had started to work.
    Midway,
}

/// One message to the agent and what comes of it.
pub struct Turn {
    pub host: Host,
    pub target: Target,
    pub worktree: PathBuf,
    pub feed: Feed,
    pub text: String,
    pub images: Vec<String>,
    /// Whether the agent may write.
    pub mode: Mode,
    /// How many blocks the user marked, and those the chat still has.
    pub marked: usize,
    pub marks: Vec<Mark>,
    pub feedback: Option<Feedback>,
    /// Its agent may have closed, and then starts again first.
    pub wakes: bool,
    /// The key that opens the spending limits.
    pub(super) limit_key: String,
}

/// What the agent reads: what the harness says `ahead`, then the user's
/// words.
fn prompt(ahead: &str, text: &str) -> String {
    if ahead.is_empty() {
        return text.to_owned();
    }
    format!("{ahead}{MESSAGE_FOLLOWS}\n\n{text}")
}

impl Turn {
    /// Sends the message and shows the turn. `reviews` opens the review of
    /// its work.
    pub async fn run(mut self, reviews: Option<&Reviews>, outcomes: &Outcomes) -> Ended {
        if self.wakes
            && let Err(held) = self.wake().await
        {
            return Ended {
                end: TurnEnd::Failed,
                alone: false,
                held,
            };
        }
        let diagnostics = crate::diagnostics::fetch(&self.host).await;
        let runtime = tokio::runtime::Handle::current();
        let (host, target, feed) = (self.host.clone(), self.target.clone(), self.feed.clone());
        let output = TurnOutput::new(&self.target.id, &self.worktree).naming(&self.limit_key);
        let feedback = self.feedback.as_ref().map(|f| f.text.as_str());
        let (feedback, text) = (feedback.unwrap_or_default().to_owned(), self.text.clone());
        let (worktree, count) = (self.worktree.clone(), self.marked);
        let mode = self.mode;
        let images = std::mem::take(&mut self.images);
        let marks = std::mem::take(&mut self.marks);
        let alone = Arc::new(AtomicBool::new(false));
        let chosen = Arc::clone(&alone);
        let ended = tokio::task::spawn_blocking(move || {
            let marked = Marked::new(&worktree, marks);
            let left_out = count - marked.messages.len();
            if left_out > 0 {
                let told = format!("{left_out} {MARKS_LEFT_OUT}");
                feed.show(chat_output::note("marked", &told));
            }
            let mut params = json!({
                "repoPath": target.project_root,
                "id": target.id,
                "prompt": prompt(&(marked.prompt() + &feedback), &text),
                "mode": mode,
                "confirm": true,
            });
            if !images.is_empty() {
                params["images"] = json!(images);
            }
            crate::diagnostics::attach(&mut params, diagnostics);
            marked.attach(&mut params);
            let mut team = |ask: &Value| {
                let waits = || is_at_work(&target, &worktree);
                let choice = choose_team(&runtime, &host, &feed, ask, waits);
                chosen.store(choice == Some(TeamChoice::OneAgent), Ordering::Release);
                choice
            };
            let mut allow = |ask: &Value| {
                let words = confirm::question(ask);
                let block = feed.wait(ChatBlockKind::Permission, &words, None);
                // Ruvi must have the block before the question names it.
                feed.wait_shown();
                let tab = TabRef(feed.tab());
                let at = Some(ChatBlockRef { tab, block });
                let outcome = crate::plugin::ask_user(&runtime, &host, ask, at);
                feed.settle(block);
                feed.update(block, &format!("{words}\n{}", outcome.status_text()));
                outcome.is_allowed()
            };
            run_turn(&target, &params, output, &feed, &mut allow, &mut team)
        })
        .await;
        let (end, held) = ended.unwrap_or_else(|err| {
            eprintln!("ruvi-harness: a chat turn failed: {err}");
            (TurnEnd::Failed, None)
        });
        match end {
            TurnEnd::Finished => {
                if let Some(feedback) = &self.feedback {
                    outcomes.delivered(feedback);
                }
            }
            TurnEnd::Cancelled | TurnEnd::Failed => {}
        }
        if let Some(reviews) = reviews {
            self.review(reviews, outcomes).await;
        }
        let alone = self.mode == Mode::Plan && alone.load(Ordering::Acquire);
        Ended { end, alone, held }
    }

    /// Starts the agent again if it closed. When it can't, says whether only
    /// a sign-in is missing.
    async fn wake(&self) -> Result<(), Option<Held>> {
        let target = self.target.clone();
        let woken = tokio::task::spawn_blocking(move || {
            match find(&target).map_err(|problem| (problem, false))? {
                Some(_) => Ok(false),
                None => start_again(&target)
                    .map(|agent| agent.remade)
                    .map_err(|err| (err.to_string(), signed_out(&err))),
            }
        });
        match woken
            .await
            .unwrap_or_else(|err| Err((err.to_string(), false)))
        {
            Ok(remade) => {
                if remade {
                    self.feed.show(chat_output::note("worktree", REMADE));
                }
                Ok(())
            }
            Err((_, true)) => Err(Some(Held::SignedOut(Reached::Start))),
            Err((problem, false)) => {
                let text = format!("{} did not start: {problem}", self.target.id);
                let opens = Some(Opens::FailedTurn);
                self.feed.wait(ChatBlockKind::Notice, &text, opens);
                Err(None)
            }
        }
    }

    /// Opens the review of the turn's work, which waits in the chat.
    async fn review(&self, reviews: &Reviews, outcomes: &Outcomes) {
        let opened = |review, note| outcomes.opened(review, &self.target, &self.feed, note);
        let note = match review::after_turn(&self.host, &self.target, reviews, opened, false).await
        {
            Ok(note) => note,
            Err(err) => Some(format!("no review of this turn: {err}")),
        };
        if let Some(note) = note {
            self.feed.show(chat_output::note("review", &note));
        }
    }
}

/// Whether the agent of `target` still runs. A daemon that doesn't answer
/// says nothing about it.
fn is_at_work(target: &Target, worktree: &Path) -> bool {
    let listed = DaemonClient::new(&target.socket).call("agent/list", &Value::Null);
    listed.map_or(true, |list| is_running(&list, &target.id, worktree))
}

/// Shows the card that says one agent is enough, and returns the choice.
fn choose_team(
    runtime: &tokio::runtime::Handle,
    host: &Host,
    feed: &Feed,
    ask: &Value,
    waits: impl FnMut() -> bool,
) -> Option<TeamChoice> {
    let block = feed.wait(ChatBlockKind::Question, &team_card::words(ask, None), None);
    // Ruvi must have the block before the question names it.
    feed.wait_shown();
    let tab = TabRef(feed.tab());
    let choice = team_card::ask(runtime, host, ask, ChatBlockRef { tab, block }, waits);
    feed.settle(block);
    feed.update(block, &team_card::words(ask, Some(&choice)));
    choice.ok()
}

/// Runs one turn: `agent/prompt` with `params`, its output shown in `feed`.
/// Tool asks go to `confirm`, and one agent or a team to `team`. Why a turn is
/// held is left for the caller to show. Blocks on the daemon.
fn run_turn(
    target: &Target,
    params: &Value,
    mut output: TurnOutput,
    feed: &Feed,
    confirm: &mut dyn FnMut(&Value) -> bool,
    team: &mut dyn FnMut(&Value) -> Option<TeamChoice>,
) -> (TurnEnd, Option<Held>) {
    let answer = DaemonClient::new(&target.socket).call_streaming(
        "agent/prompt",
        params,
        &mut |method, ask| match method {
            AGENT_CONFIRM => Ok(json!({ "allow": confirm(ask) })),
            AGENT_TEAM => Ok(json!({ CHOICE: team(ask).map(TeamChoice::id) })),
            _ => Err((METHOD_NOT_FOUND, format!("unknown ask `{method}`"))),
        },
        &mut |method, note| {
            if method == AGENT_OUTPUT {
                for shown in output.accept(note) {
                    feed.show(shown);
                }
            }
        },
    );
    let reached = if output.wrote_any() {
        Reached::Midway
    } else {
        Reached::Start
    };
    if answer.as_ref().is_err_and(signed_out) {
        return (TurnEnd::Failed, Some(Held::SignedOut(reached)));
    }
    let plan_is_out = answer.as_ref().is_ok_and(|a| a["planIsOut"] == true);
    let made = answer.as_ref().map(made_images).unwrap_or_default();
    let (shown, last, end) = output.end(&answer.map_err(|err| err.to_string()));
    for out in shown {
        feed.show(out);
    }
    match (&end, last) {
        // The card about the plan says how the turn ended.
        _ if plan_is_out => {}
        (TurnEnd::Failed, (kind, text)) => {
            feed.wait(kind, &text, Some(Opens::FailedTurn));
        }
        (_, (kind, text)) => feed.show(ChatOut::Block(kind, text)),
    }
    // After the turn's last line: an older Ruvi refuses the kind, and then
    // only the cards are lost.
    for path in made {
        feed.show(ChatOut::Block(ChatBlockKind::Image, path));
    }
    if plan_is_out {
        return (TurnEnd::Failed, Some(Held::PlanIsOut(reached)));
    }
    (end, None)
}

/// The image files the daemon says the turn made.
fn made_images(answer: &Value) -> Vec<String> {
    let images = answer["images"].as_array().into_iter().flatten();
    images
        .filter_map(|i| i.as_str().map(str::to_owned))
        .collect()
}
