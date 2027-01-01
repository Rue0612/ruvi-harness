//! The card of a chat whose agent's sign-in ended (harness decision `0060`):
//! the user signs in from it, and what the agent was asked goes on.

use std::collections::HashMap;

use ruvi_plugin_sdk::protocol::{
    ChatBlockKind, ChatBlockRef, ConfirmChoice, ConfirmKind, TabRef, UiConfirmParams,
    UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;
use tokio::sync::watch;

use super::asks::agent_of;
use super::held::After;
use super::{Chats, Target};
use crate::chat_feed::{Feed, Opens};
use crate::chat_output::clean;
use crate::chat_turn::Reached;
use crate::sign_in_rows::SignIn;
use crate::sign_in_view::list;

/// Choice ids of the card.
const AGAIN: &str = "again";
const LATER: &str = "later";
/// Shown when the daemon can't say whose sign-in it was.
const UNKNOWN: &str = "error: the agent's sign-in ended: run :Harness sign-in";

/// What the card says under its title.
const fn asks(when: Reached) -> &'static str {
    match when {
        Reached::Start => "The agent is waiting. Your message goes out as soon as you sign in.",
        Reached::Midway => "The agent is waiting. It goes on as soon as you sign in.",
    }
}

/// What it says once it is over.
const fn over(when: Reached, signed_in: bool) -> &'static str {
    match (signed_in, when) {
        (true, Reached::Start) => "You signed in, and your message went out.",
        (true, Reached::Midway) => "You signed in, and the agent goes on.",
        (false, Reached::Start) => "Not signed in. Your message is back in the box.",
        (false, Reached::Midway) => "Not signed in. The agent stopped where it was.",
    }
}

fn title(one: &SignIn) -> String {
    format!("Your {} sign-in ended", clean(&one.name))
}

fn card(one: &SignIn, when: Reached, at: ChatBlockRef) -> UiConfirmParams {
    let choice = |id: &str, label: &str| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut: None,
    };
    UiConfirmParams {
        title: title(one),
        message: asks(when).to_owned(),
        choices: vec![choice(AGAIN, "Sign in again"), choice(LATER, "Not now")],
        kind: ConfirmKind::Plain,
        cancel_id: None,
        default_id: Some(AGAIN.to_owned()),
        // The approve key is for an agent's asks; this one opens the browser.
        approve_id: None,
        chat: Some(at),
    }
}

/// Follows the sign-ins of one agent.
struct News {
    times: watch::Receiver<HashMap<String, u64>>,
    agent: String,
    before: Option<u64>,
}

impl News {
    fn new(times: watch::Receiver<HashMap<String, u64>>, agent: &str) -> Self {
        let before = times.borrow().get(agent).copied();
        Self {
            times,
            agent: agent.to_owned(),
            before,
        }
    }

    fn has_signed_in(&self) -> bool {
        self.times.borrow().get(&self.agent).copied() != self.before
    }

    /// Ends once the agent was signed in, from this chat or anywhere else.
    async fn signed_in(&mut self) {
        let (agent, before) = (&self.agent, self.before);
        let changed = |times: &HashMap<String, u64>| times.get(agent).copied() != before;
        if self.times.wait_for(changed).await.is_err() {
            // The plugin is ending: nobody signs in any more.
            std::future::pending::<()>().await;
        }
    }
}

impl Chats {
    /// Asks the user to sign in again, in the chat `feed` of `target`.
    pub(super) async fn sign_in_again(
        &self,
        host: &Host,
        (target, feed, _): (&Target, &Feed, u64),
        when: Reached,
    ) -> After {
        let signed_in = if let Some(one) = self.whose(target).await {
            self.ask_to_sign_in(host, (target, feed), &one, when).await
        } else {
            feed.wait(ChatBlockKind::Notice, UNKNOWN, Some(Opens::FailedTurn));
            false
        };
        if signed_in { After::GoOn } else { After::Stop }
    }

    /// The sign-in that the agent of `target` uses.
    async fn whose(&self, target: &Target) -> Option<SignIn> {
        let agent = super::running_ai(target).await?.agent;
        let all = list(&target.socket).await.ok()?;
        all.into_iter().find(|one| one.agent == agent)
    }

    /// Shows the card until the agent is signed in, or the user says no. A
    /// sign-in that did not work asks again.
    async fn ask_to_sign_in(
        &self,
        host: &Host,
        (target, feed): (&Target, &Feed),
        one: &SignIn,
        when: Reached,
    ) -> bool {
        let mut news = News::new(self.sign_ins.signed_in(), &one.agent);
        let words = |how: &str| format!("{}\n{how}", title(one));
        let block = feed.wait(ChatBlockKind::Permission, &words(asks(when)), None);
        // Ruvi must have the block before the question names it.
        let shown = feed.clone();
        let _ = tokio::task::spawn_blocking(move || shown.wait_shown()).await;
        let tab = TabRef(feed.tab());
        let card = card(one, when, ChatBlockRef { tab, block });
        let _listed = self.questions.in_chat(agent_of(target), &title(one));
        let signed_in = loop {
            if news.has_signed_in() {
                break true;
            }
            let Ok((id, answer)) = host.start_request(methods::UI_CONFIRM, &card) else {
                break false;
            };
            let again = tokio::select! {
                biased;
                () = news.signed_in() => {
                    host.cancel(id);
                    break true;
                }
                answer = answer => answer.is_ok_and(|answer| answer.is_ok_and(is_again)),
            };
            if !again {
                break false;
            }
            let socket = target.socket.clone();
            self.sign_ins.sign_in(host, socket, &one.agent).await;
            if news.has_signed_in() {
                break true;
            }
            tokio::select! {
                biased;
                () = news.signed_in() => break true,
                () = self.sign_ins.wait_closed() => {}
            }
        };
        feed.settle(block);
        feed.update(block, &words(over(when, signed_in)));
        signed_in
    }
}

fn is_again(answer: Value) -> bool {
    let answer = serde_json::from_value::<UiConfirmResult>(answer);
    answer.is_ok_and(|answer| answer.choice.as_deref() == Some(AGAIN))
}
