//! The card of a chat whose conversation the AI lost (harness decision
//! `0138`). Only the user's yes sends the chat's messages to it again.

use ruvi_plugin_sdk::protocol::{
    ChatBlockKind, ChatBlockRef, ConfirmChoice, ConfirmKind, TabRef, UiConfirmParams,
    UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use super::asks::agent_of;
use super::held::After;
use super::{Chats, Target};
use crate::chat_feed::Feed;
use crate::chat_output::note;
use crate::models_view::ask;

/// Choice ids of the card.
const GO_ON: &str = "go_on";
const LATER: &str = "later";
const TITLE: &str = "The AI no longer has this conversation";
/// What the card says under its title. The numbers are what the daemon sends
/// at most, 4 bytes to a token.
const ASKS: &str = "It can go on in a new one, which first reads this chat's messages and your \
rules again: about 8,000 tokens at most, plus the rules. Files and changes stay.";
/// The same in the project's chat, which tells its AI less.
const ASKS_PROJECT: &str = "It can go on in a new one, which first reads the last messages and \
your rules again: about 4,000 tokens at most, plus the rules.";
/// What it says once it is over.
const GOES_ON: &str = "It goes on in a new conversation, and your message went out.";
const STOPPED: &str = "Nothing was sent. Your message is back in the box.";

fn card(asks: &str, chat: ChatBlockRef) -> UiConfirmParams {
    let choice = |id: &str, label: &str| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut: None,
    };
    UiConfirmParams {
        title: TITLE.to_owned(),
        message: asks.to_owned(),
        choices: vec![choice(GO_ON, "Send and go on"), choice(LATER, "Not now")],
        kind: ConfirmKind::Plain,
        cancel_id: None,
        default_id: Some(GO_ON.to_owned()),
        // The approve key is for an agent's asks; this one spends tokens.
        approve_id: None,
        chat: Some(chat),
    }
}

impl Chats {
    /// Asks whether the agent of `target` goes on in a new conversation, in
    /// the chat `feed`, and has the daemon start one after a yes.
    pub(super) async fn ask_to_start_over(
        &self,
        host: &Host,
        (target, feed, _): (&Target, &Feed, u64),
    ) -> After {
        let asks = if target.is_project() {
            ASKS_PROJECT
        } else {
            ASKS
        };
        let words = |how: &str| format!("{TITLE}\n{how}");
        let block = feed.wait(ChatBlockKind::Permission, &words(asks), None);
        // Ruvi must have the block before the question names it.
        let shown = feed.clone();
        let _ = tokio::task::spawn_blocking(move || shown.wait_shown()).await;
        let tab = TabRef(feed.tab());
        let card = card(asks, ChatBlockRef { tab, block });
        let _listed = self.questions.in_chat(agent_of(target), TITLE);
        let answer = host.request::<_, UiConfirmResult>(methods::UI_CONFIRM, &card);
        let says_yes = answer
            .await
            .is_ok_and(|answer| answer.choice.as_deref() == Some(GO_ON));
        let goes_on = says_yes && start_over(target, feed).await;
        feed.settle(block);
        feed.update(block, &words(if goes_on { GOES_ON } else { STOPPED }));
        if goes_on { After::GoOn } else { After::Stop }
    }
}

/// Whether the next message starts a new conversation. Shows why not.
async fn start_over(target: &Target, feed: &Feed) -> bool {
    let params: Value = json!({ "repoPath": target.project_root, "id": target.id });
    match ask(&target.socket, "chat/start_over", params).await {
        Ok(_) => true,
        Err(problem) => {
            feed.show(note("error", &problem));
            false
        }
    }
}
