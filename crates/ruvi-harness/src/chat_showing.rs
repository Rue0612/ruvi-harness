//! What one turn shows in its chat, for the Ruvi that sent the message and
//! for one that came later (harness decision `0077`).
//!
//! The daemon tells both the same, so both show the same. A question that was
//! asked elsewhere, or before this Ruvi came, only says what was asked and
//! answered: nothing in it can be answered again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ruvi_harnessd::agent_team::{AGENT_TEAM, CHOICE, TeamChoice};
use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::client::ClientError;
use ruvi_harnessd::peer::{AGENT_ANSWERED, AGENT_ASKED, AGENT_CONFIRM, AGENT_OUTPUT, TURN_STARTED};
use ruvi_plugin_sdk::protocol::{ChatBlockKind, ChatBlockRef, METHOD_NOT_FOUND, TabRef};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::chat::{Target, agent_of, is_running};
use crate::chat_feed::{Feed, Opens};
use crate::chat_output::{ChatOut, TurnEnd, TurnOutput, clean, note};
use crate::chat_questions::Questions;
use crate::confirm::{self, AskOutcome, InChat};
use crate::daemon::DaemonClient;
use crate::team_card;

/// Put under a question that got no answer.
const NOBODY: &str = "nobody answered, so nothing was allowed";
/// Names, in an answer, how it reads in the chat: for the other Ruvis.
const SAID: &str = "said";
/// Most characters shown of how a question was answered elsewhere.
const SAID_CHARS: usize = 512;
/// JSON-RPC "internal error": this Ruvi can't ask the user.
const CANNOT_ASK: i64 = -32603;

/// Follows the number of answers that are lost.
const LOST: &str = "earlier answer(s) are not shown: the harness keeps only the last ones \
                    that end while no Ruvi is open";

/// One turn on its way into a chat.
pub struct Showing {
    host: Host,
    runtime: Handle,
    target: Target,
    worktree: PathBuf,
    limit_key: String,
    /// The chat, for what is only of this Ruvi.
    chat: Feed,
    /// The same, for the blocks of the turn.
    feed: Feed,
    output: TurnOutput,
    /// The questions that were not answered yet: their blocks and words.
    asked: HashMap<u64, (u64, String)>,
    one_agent: bool,
    /// Where its questions can be answered too.
    questions: Questions,
}

impl Showing {
    /// The next turn of `target`, which works in `worktree`, in `chat`.
    /// `limit_key` opens the spending limits.
    pub fn new(host: Host, target: Target, worktree: &Path, chat: Feed, limit_key: &str) -> Self {
        Self {
            host,
            runtime: Handle::current(),
            output: TurnOutput::new(&target.id, worktree).naming(limit_key),
            target,
            worktree: worktree.to_owned(),
            limit_key: limit_key.to_owned(),
            feed: chat.clone(),
            chat,
            asked: HashMap::new(),
            one_agent: false,
            questions: Questions::default(),
        }
    }

    /// The same, with its questions among those of all the open chats.
    pub fn listing(self, questions: &Questions) -> Self {
        Self {
            questions: questions.clone(),
            ..self
        }
    }

    /// The blocks of the turn.
    pub const fn feed(&self) -> &Feed {
        &self.feed
    }

    /// Whether the agent said or did anything.
    pub fn wrote_any(&self) -> bool {
        self.output.wrote_any()
    }

    /// Whether the user chose one agent for the plan, in this Ruvi.
    pub const fn chose_one_agent(&self) -> bool {
        self.one_agent
    }

    /// Shows what the daemon tells.
    pub fn note(&mut self, method: &str, params: &Value) {
        match method {
            TURN_STARTED => self.start(params),
            AGENT_OUTPUT => {
                for shown in self.output.accept(params) {
                    self.feed.show(shown);
                }
            }
            AGENT_ASKED => {
                let method = params["method"].as_str().unwrap_or_default();
                if let Some(number) = params["ask"].as_u64()
                    && let Some((kind, words)) = words(method, &params["params"])
                {
                    let block = self.feed.question(number, kind, &words, false);
                    self.asked.insert(number, (block, words));
                }
            }
            AGENT_ANSWERED => {
                let number = params["ask"].as_u64().unwrap_or_default();
                if let Some((block, words)) = self.asked.remove(&number) {
                    let said = said(&params["answer"]);
                    self.feed.update(block, &format!("{words}\n{said}"));
                }
            }
            _ => {}
        }
    }

    /// The blocks from now on are of the turn that `params` names.
    fn start(&mut self, params: &Value) {
        let Some(key) = params["key"].as_str() else {
            return;
        };
        self.feed = self.chat.of_turn(key);
        self.output = TurnOutput::new(&self.target.id, &self.worktree).naming(&self.limit_key);
        self.asked.clear();
        self.one_agent = false;
        if let Some(lost @ 1..) = params["lost"].as_u64() {
            self.feed.show(note("lost", &format!("{lost} {LOST}")));
        }
    }

    /// Asks the user, and says what the daemon is answered. Blocks.
    ///
    /// # Errors
    /// When this Ruvi can't ask. The daemon asks another one, or takes it as
    /// a no.
    pub fn ask(&mut self, method: &str, ask: &Value) -> Result<Value, (i64, String)> {
        let Some((kind, words)) = words(method, ask) else {
            return Err((METHOD_NOT_FOUND, format!("unknown ask `{method}`")));
        };
        let number = ask["ask"].as_u64();
        let feed = match number {
            Some(_) => &self.feed,
            // The daemon doesn't keep it, so it is only in this Ruvi.
            None => &self.chat,
        };
        let block = match number {
            Some(number) => {
                self.asked.remove(&number);
                feed.question(number, kind, &words, true)
            }
            None => feed.wait(kind, &words, None),
        };
        // Ruvi must have the block before the question names it.
        feed.wait_shown();
        let tab = TabRef(feed.tab());
        let at = ChatBlockRef { tab, block };
        let agent = agent_of(&self.target);
        let (mut answer, said, problem) = if method == AGENT_TEAM {
            let _listed = self.questions.in_chat(agent, team_card::TITLE);
            let waits = || is_at_work(&self.target, &self.worktree);
            let choice = team_card::ask(&self.runtime, &self.host, ask, at, waits);
            let said = team_card::how(&choice);
            self.one_agent = choice == Ok(TeamChoice::OneAgent);
            let answer = json!({ CHOICE: choice.as_ref().ok().map(|choice| choice.id()) });
            (answer, said, choice.err())
        } else {
            let chat = InChat {
                at,
                agent,
                questions: &self.questions,
            };
            let outcome = crate::plugin::ask_user(&self.runtime, &self.host, ask, Some(chat));
            let answer = json!({ "allow": outcome.is_allowed() });
            (answer, outcome.status_text(), Some(outcome))
        };
        feed.settle(block);
        feed.update(block, &format!("{words}\n{said}"));
        if let Some(AskOutcome::RpcError(problem)) = problem {
            return Err((CANNOT_ASK, problem));
        }
        answer[SAID] = json!(said);
        Ok(answer)
    }

    /// Shows how the turn ended. One that the end of the plan cut says
    /// `plan`, if anything.
    pub fn end(&mut self, answer: Result<Value, ClientError>, plan: Option<&str>) -> TurnEnd {
        let is_cut = plan_is_out(&answer);
        let is_told = match &answer {
            Ok(_) | Err(ClientError::DaemonError { .. }) => true,
            Err(_) => false,
        };
        if is_told {
            self.feed.at_end();
        } else {
            // The turn may go on without this Ruvi, and end in another way.
            self.feed.flush();
            self.feed = self.chat.clone();
        }
        let made = answer.as_ref().map(made_images).unwrap_or_default();
        let (shown, last, end) = self.output.end(&answer.map_err(|err| err.to_string()));
        for out in shown {
            self.feed.show(out);
        }
        let end = if is_cut { TurnEnd::Failed } else { end };
        match (&end, last) {
            _ if is_cut => {
                if let Some(plan) = plan {
                    let opens = Some(Opens::FailedTurn);
                    self.feed.wait(ChatBlockKind::Notice, plan, opens);
                }
            }
            (TurnEnd::Failed, (kind, text)) => {
                self.feed.wait(kind, &text, Some(Opens::FailedTurn));
            }
            (_, (kind, text)) => self.feed.show(ChatOut::Block(kind, text)),
        }
        // After the turn's last line: an older Ruvi refuses the kind, and
        // then only the cards are lost.
        for path in made {
            self.feed.show(ChatOut::Block(ChatBlockKind::Image, path));
        }
        if is_told {
            self.feed.confirm();
        }
        end
    }
}

fn said(answer: &Value) -> String {
    let said = answer[SAID].as_str().unwrap_or(NOBODY);
    cut_chars(&clean(said), SAID_CHARS)
}

/// What a question of the agent says in the chat.
fn words(method: &str, ask: &Value) -> Option<(ChatBlockKind, String)> {
    let (kind, words) = match method {
        AGENT_CONFIRM => (ChatBlockKind::Permission, confirm::question(ask)),
        AGENT_TEAM => (ChatBlockKind::Question, team_card::words(ask)),
        _ => return None,
    };
    Some((kind, clean(&words)))
}

/// Whether the agent of `target` still runs. A daemon that doesn't answer
/// says nothing about it.
fn is_at_work(target: &Target, worktree: &Path) -> bool {
    let listed = DaemonClient::new(&target.socket)
        .quiet()
        .call("agent/list", &Value::Null);
    listed.map_or(true, |list| is_running(&list, &target.id, worktree))
}

/// Whether the end of its AI's plan cut the turn (harness decision `0075`).
pub fn plan_is_out(answer: &Result<Value, ClientError>) -> bool {
    answer.as_ref().is_ok_and(|a| a["planIsOut"] == true)
}

/// The image files the daemon says the turn made.
fn made_images(answer: &Value) -> Vec<String> {
    let images = answer["images"].as_array().into_iter().flatten();
    images
        .filter_map(|i| i.as_str().map(str::to_owned))
        .collect()
}
