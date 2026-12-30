//! The requests for access of a chat's agent (harness decision `0102`): each
//! is a question in its own block, for as long as it waits. Its yes only
//! opens the window where the user writes the command, or reads what changed
//! in one that they allowed (decision `0112`).

use ruvi_plugin_sdk::protocol::{
    ChatBlockRef, ConfirmChoice, ConfirmKind, TabRef, UiConfirmParams, UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use tokio::sync::oneshot;

use super::asks::{Asked, NO_ANSWER, OVER, agent_of};
use super::{Chats, Target};
use crate::access_rows::{message, title, words};
use crate::access_view::{Answer, send};
use crate::chat_feed::Feed;
use crate::confirm::DENY;
use crate::team_list::{Access, Teams};

/// Choice id that opens the window.
const WRITE: &str = "write";
const DENIED: &str = "You denied it. The agent isn't told.";
/// Nothing starts the agent of a chat but a message of the user.
const NEXT: &str = "It hears of it with your next message.";

/// The request in its block, before and after the answer.
fn asked(access: &Access) -> String {
    format!("{}\n{}", title(access), words(access))
}

/// The question about `access` in block `at` of its agent's chat.
fn card(access: &Access, at: ChatBlockRef) -> UiConfirmParams {
    let choice = |id: &str, label: &str, shortcut| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut: Some(shortcut),
    };
    let open = if access.command.is_some() {
        choice(WRITE, "See the change", 's')
    } else {
        choice(WRITE, "Write the command", 'w')
    };
    UiConfirmParams {
        title: title(access),
        message: message(access),
        choices: vec![open, choice(DENY, "Deny", 'd')],
        cancel_id: None,
        default_id: Some(WRITE.to_owned()),
        // The approve key is for what an agent wrote. This has nothing to
        // approve yet.
        approve_id: None,
        chat: Some(at),
        kind: ConfirmKind::Caution,
    }
}

/// One request that waits, in a chat.
struct Question {
    chats: Chats,
    host: Host,
    target: Target,
    feed: Feed,
    access: Access,
    block: u64,
}

impl Question {
    /// Asks until there is an answer. `gone` says when the request is over,
    /// or that the chat is.
    async fn run(self, mut gone: oneshot::Receiver<()>) {
        // Ruvi must have the block before the question names it.
        let feed = self.feed.clone();
        let _ = tokio::task::spawn_blocking(move || feed.wait_shown()).await;
        loop {
            let at = ChatBlockRef {
                tab: TabRef(self.feed.tab()),
                block: self.block,
            };
            let card = card(&self.access, at);
            let Ok((id, answer)) = self.host.start_request(methods::UI_CONFIRM, &card) else {
                return;
            };
            let answer = tokio::select! {
                answer = answer => answer,
                gone = &mut gone => {
                    self.host.cancel(id);
                    return self.over(gone.is_ok());
                }
            };
            let result = match answer {
                Ok(Ok(result)) => serde_json::from_value::<UiConfirmResult>(result)
                    .unwrap_or(UiConfirmResult { choice: None }),
                Ok(Err(problem)) => return self.end(&format!("Not asked: {}", problem.message)),
                Err(_) => return,
            };
            match result.choice.as_deref() {
                // Its chat closed, unless the block is still there.
                None => return self.end(NO_ANSWER),
                Some(WRITE) => {}
                Some(_) => return self.deny().await,
            }
            let (host, view) = (&self.host, &self.chats.access);
            let asked = view.ask(host, self.target.socket.clone(), self.access.clone());
            let answer = tokio::select! {
                answer = asked => answer,
                gone = &mut gone => {
                    view.close(host, Some(&self.access)).await;
                    return self.over(gone.is_ok());
                }
            };
            match answer {
                Answer::Once(command) => return self.allowed("once", &command),
                Answer::Always(command) => return self.allowed("in this project", &command),
                Answer::Denied => return self.end(DENIED),
                Answer::Back => {}
            }
        }
    }

    async fn deny(&self) {
        match send(&self.target.socket, &self.access, None).await {
            Ok(()) => self.end(DENIED),
            Err(problem) => {
                self.end(&format!("Your answer did not arrive: {problem}"));
                // It is asked again if it still waits.
                self.chats.forget_access(&self.feed, &self.access.request);
            }
        }
    }

    fn allowed(&self, how: &str, command: &str) {
        let mut said = format!("You allowed {how}: {command}");
        if self.access.task.is_none() {
            said = format!("{said}\n{NEXT}");
        }
        self.end(&said);
    }

    /// The request is over. A chat that closed leaves its block as it is.
    fn over(&self, chat_is_open: bool) {
        if chat_is_open {
            self.end(OVER);
        }
    }

    /// The question ended: its block says how.
    fn end(&self, how: &str) {
        if self.chats.is_open(&self.feed) {
            let text = format!("{}\n{how}", asked(&self.access));
            self.feed.update(self.block, &text);
            self.feed.settle(self.block);
        }
    }
}

impl Chats {
    fn forget_access(&self, feed: &Feed, request: &str) {
        let mut chats = self.lock();
        let its = |chat: &&mut super::Chat| chat.feed.tab() == feed.tab();
        if let Some(chat) = chats.values_mut().find(its) {
            chat.team.access.remove(request);
        }
        drop(chats);
        self.news.tell();
    }

    /// Asks in every open chat what its agent asked access for.
    pub fn show_access(&self, host: &Host, teams: &Teams) {
        for chat in self.lock().values_mut() {
            let agent = agent_of(&chat.target);
            let its: Vec<&Access> = teams.access_of(&agent).collect();
            let waits = |id: &String| its.iter().any(|access| access.request == *id);
            let over = chat.team.access.extract_if(|id, _| !waits(id));
            for (_, asked) in over {
                // One that was answered doesn't listen any more.
                let _ = asked.over.send(());
            }
            for access in its {
                if chat.team.access.contains_key(&access.request) {
                    continue;
                }
                let block = chat.feed.ask(&asked(access));
                let (over, gone) = oneshot::channel();
                let asked = Asked { block, over };
                chat.team.access.insert(access.request.clone(), asked);
                let question = Question {
                    chats: self.clone(),
                    host: host.clone(),
                    target: chat.target.clone(),
                    feed: chat.feed.clone(),
                    access: access.clone(),
                    block,
                };
                tokio::spawn(question.run(gone));
            }
        }
    }
}

#[cfg(test)]
#[path = "chat_access_tests.rs"]
mod tests;
