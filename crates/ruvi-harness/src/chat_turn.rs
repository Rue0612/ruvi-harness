//! One turn of a chat: a message to the agent, the output it streams back,
//! and the review of its work (harness decision `0005`).

use std::cell::RefCell;
use std::path::PathBuf;

use crate::daemon::DaemonClient;
use ruvi_harnessd::client::ClientError;
use ruvi_harnessd::peer::TURN_STARTED;
use ruvi_harnessd::supervisor::CONVERSATION_LOST;
use ruvi_plugin_sdk::protocol::ChatBlockKind;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::chat::Target;
use crate::chat::subject::Subject;
use crate::chat_feed::{Feed, Opens};
use crate::chat_history::{REMADE, find, start_again};
use crate::chat_marks::{Mark, Marked};
use crate::chat_output::{self, TurnEnd};
use crate::chat_questions::Questions;
use crate::chat_showing::{Showing, plan_is_out};
use crate::help::HelpAccess;
use crate::home_launch::signed_out;
use crate::mode::Mode;
use crate::outcome::{Feedback, Outcomes};
use crate::prompt_context::PromptContext;
use crate::review::{self, Reviews};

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
    /// The AI no longer has the conversation. The message never reached it.
    Lost,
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
    pub help: HelpAccess,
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
    /// The goal it is about.
    pub about: Option<Subject>,
    pub feedback: Option<Feedback>,
    /// Its agent may have closed, and then starts again first.
    pub wakes: bool,
    /// The key that opens the spending limits.
    pub(super) limit_key: String,
    /// The questions of all the open chats.
    pub questions: Questions,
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
        let context = PromptContext::fetch(&self.host, &self.help).await;
        let (host, target, feed) = (self.host.clone(), self.target.clone(), self.feed.clone());
        let showing = Showing::new(
            host,
            target.clone(),
            &self.worktree,
            feed.clone(),
            &self.limit_key,
        )
        .listing(&self.questions);
        let feedback = self.feedback.as_ref().map(|f| f.text.as_str());
        let (feedback, text) = (feedback.unwrap_or_default().to_owned(), self.text.clone());
        let (worktree, count) = (self.worktree.clone(), self.marked);
        let mode = self.mode;
        let images = std::mem::take(&mut self.images);
        let marks = std::mem::take(&mut self.marks);
        let about = self.about.take();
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
                "keep": true,
            });
            if !images.is_empty() {
                params["images"] = json!(images);
            }
            if let Some(goal) = about {
                params["goal"] = json!(goal.id);
            }
            context.attach(&mut params);
            marked.attach(&mut params);
            run_turn(&target, &params, showing)
        })
        .await;
        let (end, held, alone) = ended.unwrap_or_else(|err| {
            eprintln!("ruvi-harness: a chat turn failed: {err}");
            (TurnEnd::Failed, None, false)
        });
        match end {
            TurnEnd::Finished => {
                if let Some(feedback) = &self.feedback {
                    outcomes.delivered(feedback);
                }
            }
            TurnEnd::Cancelled | TurnEnd::Failed => {}
        }
        if let Some(reviews) = reviews.filter(|_| !self.target.is_project()) {
            self.review(reviews, outcomes).await;
        }
        let alone = self.mode == Mode::Plan && alone;
        Ended { end, alone, held }
    }

    /// Starts the agent again if it closed. When it can't, says whether only
    /// a sign-in is missing.
    async fn wake(&self) -> Result<(), Option<Held>> {
        let target = self.target.clone();
        let woken = tokio::task::spawn_blocking(move || {
            match find(&target).map_err(|problem| (problem, false))? {
                Some(_) => Ok(false),
                None => start_again(&target).map_err(|err| (err.to_string(), signed_out(&err))),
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

/// Runs one turn: `agent/prompt` with `params`, all it tells in `showing`. Why
/// it is held is left for the caller to show. Blocks on the daemon.
fn run_turn(target: &Target, params: &Value, showing: Showing) -> (TurnEnd, Option<Held>, bool) {
    let showing = RefCell::new(showing);
    let answer = DaemonClient::new(&target.socket).call_streaming(
        "agent/prompt",
        params,
        &mut |method, ask| showing.borrow_mut().ask(method, ask),
        &mut |method, note| {
            let mut showing = showing.borrow_mut();
            showing.note(method, note);
            if method == TURN_STARTED {
                showing.feed().mark_sent();
            }
        },
    );
    let mut showing = showing.into_inner();
    let alone = showing.chose_one_agent();
    let reached = if showing.wrote_any() {
        Reached::Midway
    } else {
        Reached::Start
    };
    let held = match &answer {
        Err(err) if signed_out(err) => Some(Held::SignedOut(reached)),
        Err(ClientError::DaemonError { code, .. }) if *code == CONVERSATION_LOST => {
            Some(Held::Lost)
        }
        _ => None,
    };
    if held.is_some() {
        showing.feed().confirm();
        return (TurnEnd::Failed, held, alone);
    }
    let held = plan_is_out(&answer).then_some(Held::PlanIsOut(reached));
    // The card about the plan says how the turn ended.
    (showing.end(answer, None), held, alone)
}
