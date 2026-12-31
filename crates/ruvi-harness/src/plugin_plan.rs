//! What the user answers to a plan on the map (harness decision `0045`).
//! Each answer names the hash of the plan as the map had it, so the daemon
//! refuses one to a text that changed meanwhile.

use std::fmt::Write as _;

use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_harnessd::spend_format::{format_tokens, format_usd};
use ruvi_plugin_sdk::protocol::Level;
use serde_json::json;

use super::{Doing, NOTHING, question};
use crate::agents_map_cards::count;
use crate::chat::Target;
use crate::limits_rows::Limits;
use crate::mode::Mode;
use crate::plan_pages::Plan;
use crate::plan_text::Edit;
use crate::plugin::show;
use crate::plugin::tabs::open_chat;
use crate::team_list::Draft;
use crate::team_map_drafts::{REFUSE, START};

/// What the start question sends for one agent.
const ALONE: &str = "alone";
/// What that agent is told, in the user's name: they picked it.
const DO_IT_ALONE: &str = "One agent, no team: do all the work of your plan yourself.";
/// The same, for the project's chat: its AI writes no code, so it opens the
/// agent, which gets this message.
const OPEN_ONE: &str = "One agent, no team: open one agent with `open_agent` that does all of \
                        this plan. I read it and said yes to it:";
/// Told when the plan is another one now.
const CHANGED: &str = "the plan changed meanwhile; read it again";

/// What the agent of the draft `id` is told, in the user's name. The plan's
/// own words stay out: the agent wrote them, not the user.
fn wants(id: &str, words: &str) -> String {
    format!(
        "Change your draft plan {id}: {words}\n\n\
         Read it first, since I may have edited it: `propose_team` with only `draft` set to \
         `{id}`. Then send the whole new text in `plan`, with the same `draft`."
    )
}

/// How the user knows the chat of the agent `id`.
fn its_chat(id: &str) -> String {
    if id == PROJECT_CHAT {
        "The project's chat".to_owned()
    } else {
        format!("The chat with {id}")
    }
}

/// How the user knows the agent `id`.
fn agent_name(id: &str) -> &str {
    if id == PROJECT_CHAT {
        "the project's chat"
    } else {
        id
    }
}

/// What the project's chat is told, with all that its agent has to do.
fn for_one_agent(plan: &Plan) -> String {
    let mut text = format!("{OPEN_ONE}\n\n{}\n", plan.goal);
    for rule in &plan.conventions {
        let _ = write!(text, "\nRule: {rule}");
    }
    for task in &plan.tasks {
        let _ = write!(text, "\n- {}: {}", task.id, task.goal);
        if !task.owns.is_empty() {
            let _ = write!(text, " (changes {})", task.owns.join(", "));
        }
    }
    text
}

impl Doing {
    pub(super) async fn warn(&self, message: String) {
        show(&self.host, true, Level::Warn, message).await;
    }

    pub(super) async fn plan(&self) -> Result<Plan, String> {
        let plan = self.call("team/plan", json!({ "goal": self.about.goal }));
        serde_json::from_value(plan.await?).map_err(|err| err.to_string())
    }

    /// Opens the pages of the plan, on the one of the card.
    pub(super) async fn read_plan(self) {
        let plan = match self.plan().await {
            Ok(plan) => plan,
            Err(problem) => return self.warn(problem).await,
        };
        let task = self.about.task.as_ref().map(|task| task.id.as_str());
        let about = (self.about.name.clone(), task);
        self.show_pages(plan, about).await;
    }

    pub(super) async fn show_pages(&self, plan: Plan, about: (String, Option<&str>)) {
        let keys = self.config.keys.clone();
        let pages = &self.map.plans;
        pages.show(&self.host, &self.chats, plan, about, keys).await;
    }

    /// Opens the text of the plan in a tab, on the line of the card's task.
    /// Each `:w` there sends it.
    pub(super) async fn edit_plan(self) {
        let Some(draft) = &self.about.draft else {
            if let Some(task) = self.about.task.clone() {
                self.edit_task(task).await;
            }
            return;
        };
        let plan = match self.plan().await {
            Ok(plan) => plan,
            Err(problem) => return self.warn(problem).await,
        };
        let (Some(hash), Some(text)) = (plan.hash, plan.text) else {
            return;
        };
        if hash != draft.hash {
            return self.warn(CHANGED.to_owned()).await;
        }
        self.open_text(Edit {
            socket: self.socket.clone(),
            goal: self.about.goal.clone(),
            task: None,
            hash,
            text,
        })
        .await;
    }

    pub(super) async fn open_text(&self, edit: Edit) {
        let task = self.about.task.as_ref().map(|task| task.id.as_str());
        let place = (self.texts_dir.as_path(), self.config.saved_chats_days);
        let opened = self.texts.open(&self.host, place, edit, task);
        if let Err(problem) = opened.await {
            self.warn(format!("cannot open the plan: {problem}")).await;
        }
    }

    /// Formats the live shared session limits from `limit/list`, falling back
    /// to startup defaults from `config.toml` if the daemon call fails.
    async fn session_limits_line(&self) -> String {
        let live = self
            .call("limit/list", json!({}))
            .await
            .and_then(|value| serde_json::from_value::<Limits>(value).map_err(|e| e.to_string()))
            .ok()
            .and_then(|limits| Some((limits.all.tokens.cap?, limits.all.cost.cap?)));
        match live {
            Some((tokens_cap, cost_cap)) => format!(
                "Limit: {} tokens, {}, shared with every other agent",
                format_tokens(tokens_cap),
                format_usd(cost_cap),
            ),
            None => format!(
                "Limit: {} tokens, {} (startup defaults), shared with every other agent",
                format_tokens(self.config.max_session_tokens),
                format_usd(self.config.max_session_cost_micros),
            ),
        }
    }

    /// Asks, and only then starts the agents.
    pub(super) async fn start_plan(self) {
        let Some(draft) = self.about.draft.clone() else {
            return;
        };
        let plan = match self.plan().await {
            Ok(plan) => plan,
            Err(problem) => return self.warn(problem).await,
        };
        if plan.hash.as_ref() != Some(&draft.hash) {
            return self.warn(CHANGED.to_owned()).await;
        }
        let at_once = plan.at_once.min(self.config.max_global_agents);
        let limits_line = self.session_limits_line().await;
        let mut message = format!(
            "{}\n\n{}, up to {} at once\n{limits_line}\n",
            self.about.name,
            count(plan.tasks.len(), "task"),
            count(at_once, "agent"),
        );
        if self.about.unread > 0 {
            let pages = count(self.about.unread, "page");
            let _ = writeln!(message, "You did not read {pages}");
        }
        message += "\nEach agent gets its task and the rules of this plan.\n\
                    You still review each change before it is yours.";
        let question = question(
            "Start this goal?",
            &message,
            &[
                (NOTHING, "Not yet"),
                (START, "Start the goal"),
                (ALONE, "One agent does it all"),
            ],
        );
        let named = json!({ "goal": self.about.goal, "hash": draft.hash });
        match self.ask(question).await.as_deref() {
            Some(START) => {
                let called = self.call("team/approve", named).await;
                self.tell(called).await;
            }
            Some(ALONE) => self.alone(draft, &plan).await,
            _ => {}
        }
    }

    /// The plan goes, and the agent that wrote it does the work in its chat.
    /// The project's chat opens an agent for it.
    async fn alone(self, draft: Draft, plan: &Plan) {
        let target = self.writer(&draft);
        let (host, chats, start) = (self.host.clone(), self.chats.clone(), self.start.clone());
        open_chat(host, chats, target.clone(), start).await;
        if !self.chats.has(&target) {
            // Told already why it did not open. The plan stays.
            return;
        }
        let named = json!({ "goal": self.about.goal, "hash": draft.hash });
        if let Err(problem) = self.call("team/refuse", named).await {
            return self.warn(problem).await;
        }
        let (words, mode) = if target.is_project() {
            (for_one_agent(plan), None)
        } else {
            let words = format!("{DO_IT_ALONE} ({})", self.about.goal);
            (words, Some(Mode::Build))
        };
        self.chats.say(&self.host, &target, words, mode);
    }

    pub(super) async fn refuse_plan(self) {
        let Some(draft) = &self.about.draft else {
            return;
        };
        let question = question(
            "Refuse this plan?",
            &format!(
                "{}\n\nIt leaves the map, and nothing starts. {} stays.",
                self.about.name,
                its_chat(&draft.by)
            ),
            &[(NOTHING, "Not now"), (REFUSE, "Refuse the plan")],
        );
        if self.ask(question).await.as_deref() == Some(REFUSE) {
            let named = json!({ "goal": self.about.goal, "hash": draft.hash });
            let called = self.call("team/refuse", named).await;
            self.tell(called).await;
        }
    }

    pub(super) async fn undo_plan(self) {
        let Some(draft) = &self.about.draft else {
            return;
        };
        let named = json!({ "goal": self.about.goal, "hash": draft.hash });
        let called = self.call("team/undo", named).await;
        self.tell(called).await;
    }

    /// Sends the user's words to the agent that wrote the plan, as a message
    /// in its chat. The user stays on the map.
    pub(super) async fn ask_for_changes(self, words: &str) {
        let Some(draft) = &self.about.draft else {
            return;
        };
        let target = self.writer(draft);
        let message = wants(&self.about.goal, words);
        if !self.chats.has(&target) {
            let (host, chats) = (self.host.clone(), self.chats.clone());
            open_chat(host, chats, target.clone(), self.start.clone()).await;
            self.map.focus(&self.host).await;
        }
        if self.chats.say(&self.host, &target, message, None) {
            let who = agent_name(&draft.by);
            let told = format!("asked {who}; the plan changes here when it is done");
            show(&self.host, true, Level::Info, told).await;
        }
    }

    /// The agent that wrote `draft`.
    fn writer(&self, draft: &Draft) -> Target {
        Target {
            id: draft.by.clone(),
            project_root: self.about.root.clone(),
            socket: self.socket.clone(),
        }
    }
}

#[cfg(test)]
#[path = "plugin_plan_tests.rs"]
mod tests;
