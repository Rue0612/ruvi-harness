//! The requests for access of a chat's agent (harness decision `0102`): each
//! is a question in its own block, for as long as it waits. Its yes only
//! opens the window where the user writes the command, or reads what changed
//! in one that they allowed (decision `0112`).

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_plugin_sdk::protocol::{
    ChatBlockRef, ConfirmChoice, ConfirmKind, TabRef, UiConfirmParams, UiConfirmResult, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use tokio::sync::oneshot;

use super::asks::{Asked, NO_ANSWER, OVER, agent_of};
use super::{Chats, Target};
use crate::access_rows::{message, title, words};
use crate::access_view::{Allowed, Answer, Sends, send};
use crate::chat_feed::Feed;
use crate::confirm::{DENY, TITLE_LIMIT};
use crate::team_asks::{OPEN_CHAT, OPEN_CHAT_LABEL};
use crate::team_list::{Access, Teams};

/// Choice id that opens the window.
const WRITE: &str = "write";
const DENIED: &str = "You denied it. The agent isn't told.";
/// Nothing starts the agent of a chat but a message of the user.
const NEXT: &str = "It hears of it with your next message.";
/// The agent of a chat that the project's chat opened does start.
const GOES_ON: &str = "It goes on with it.";

/// The request in its block, before and after the answer.
fn asked(access: &Access) -> String {
    format!("{}\n{}", title(access), words(access))
}

/// Names `access` among those of the chat with `target`.
fn key(target: &Target, access: &Access) -> String {
    if target.is_project() {
        format!("{} {}", access.id, access.request)
    } else {
        access.request.clone()
    }
}

/// The question about `access` in block `at` of its agent's chat, or of the
/// project's, which also leads to the agent's.
fn card(access: &Access, at: ChatBlockRef, in_project: bool) -> UiConfirmParams {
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
    let mut choices = vec![open, choice(DENY, "Deny", 'd')];
    if in_project {
        choices.push(choice(OPEN_CHAT, OPEN_CHAT_LABEL, 'o'));
    }
    let title = match &access.command {
        Some(_) if in_project => {
            cut_chars(&format!("{}: {}", access.id, title(access)), TITLE_LIMIT)
        }
        _ => title(access),
    };
    UiConfirmParams {
        title,
        message: message(access),
        choices,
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
    /// The project's chat opened its agent.
    is_opened: bool,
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
            let card = card(&self.access, at, self.target.is_project());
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
                Some(OPEN_CHAT) => {
                    let agent = self.target.agent(&self.access.id);
                    let request = &self.access.request;
                    self.chats
                        .go_to_opened(&self.host, &agent, Some(request))
                        .await;
                    continue;
                }
                Some(_) => return self.deny().await,
            }
            let (host, view) = (&self.host, &self.chats.access);
            let asked = view.ask(
                host,
                self.target.socket.clone(),
                self.access.clone(),
                Sends::Now,
            );
            let answer = tokio::select! {
                answer = asked => answer,
                gone = &mut gone => {
                    view.close(host, Some(&self.access)).await;
                    return self.over(gone.is_ok());
                }
            };
            match answer {
                Answer::Allowed(Allowed {
                    command, always, ..
                }) => {
                    let how = if always { "in this project" } else { "once" };
                    return self.allowed(how, &command);
                }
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
                self.chats
                    .forget_access(&self.feed, &key(&self.target, &self.access));
            }
        }
    }

    fn allowed(&self, how: &str, command: &str) {
        let mut said = format!("You allowed {how}: {command}");
        if self.is_opened {
            said = format!("{said}\n{GOES_ON}");
        } else if self.access.task.is_none() {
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
    fn forget_access(&self, feed: &Feed, key: &str) {
        let mut chats = self.lock();
        let its = |chat: &&mut super::Chat| chat.feed.tab() == feed.tab();
        if let Some(chat) = chats.values_mut().find(its) {
            chat.team.access.remove(key);
        }
        drop(chats);
        self.news.tell();
    }

    /// Asks in every open chat what its agent asked access for, and in the
    /// project's what the agents did that it opened. There, a turn that runs
    /// has the end of the chat, so new questions wait for it.
    pub fn show_access(&self, host: &Host, teams: &Teams) {
        for chat in self.lock().values_mut() {
            let agent = agent_of(&chat.target);
            let known = self.opened.of(&chat.target.project_root);
            let is_project = chat.target.is_project();
            let is_its = |access: &&Access| {
                access.repo_root == agent.0
                    && (access.id == agent.1 || is_project && known.has(&access.id))
            };
            let its: Vec<&Access> = teams.access.iter().filter(is_its).collect();
            let waits = |of: &String| its.iter().any(|one| key(&chat.target, one) == *of);
            let over = chat.team.access.extract_if(|id, _| !waits(id));
            for (_, asked) in over {
                // One that was answered doesn't listen any more.
                let _ = asked.over.send(());
            }
            if is_project && chat.outbox.is_running() {
                continue;
            }
            for access in its {
                let key = key(&chat.target, access);
                if chat.team.access.contains_key(&key) {
                    continue;
                }
                let block = chat.feed.ask(&asked(access));
                let (over, gone) = oneshot::channel();
                let asked = Asked { block, over };
                chat.team.access.insert(key, asked);
                let question = Question {
                    chats: self.clone(),
                    host: host.clone(),
                    target: chat.target.clone(),
                    feed: chat.feed.clone(),
                    access: access.clone(),
                    is_opened: known.has(&access.id),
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
