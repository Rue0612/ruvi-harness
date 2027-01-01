//! The questions that wait in this Ruvi's open chats, for the window with
//! everything that waits (harness decision `0137`).
//!
//! A question is here only while the chat waits for its answer. An answer
//! given in that window goes to the same wait as one given in the chat, and
//! the first one counts.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde_json::Value;

use crate::confirm::Heard;
use crate::news::News;
use crate::outcome::Agent;
use crate::team_asks::is_new_name;
use crate::team_list::Ask;

/// Why an answer did not arrive.
const OVER: &str = "the chat doesn't wait for it any more";

/// What a chat asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum About {
    /// Whether its agent may make this call.
    Call {
        ask: Ask,
        /// When no answer becomes a no.
        until: Instant,
    },
    /// Something that is answered only in the chat. This is its title.
    InChat(String),
}

/// One question of an open chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// Names it: no other question of this Ruvi ever has the same.
    pub number: u64,
    pub agent: Agent,
    pub about: About,
}

#[derive(Default)]
struct State {
    /// How many there were.
    last: u64,
    /// The oldest first, each with where a yes or a no goes.
    open: Vec<(Question, Option<Sender<Heard>>)>,
}

/// The questions that wait, in the chats of this Ruvi.
#[derive(Clone, Default)]
pub struct Questions {
    state: Arc<Mutex<State>>,
    news: News,
}

impl Questions {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the list usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hears that a question came or went.
    pub const fn news(&self) -> &News {
        &self.news
    }

    pub fn list(&self) -> Vec<Question> {
        let state = self.lock();
        state.open.iter().map(|(one, _)| one.clone()).collect()
    }

    /// `agent` waits for a yes to the call in `asked` (`agent/confirm`) until
    /// `until`. One that is given elsewhere goes to `answer`.
    pub fn call(
        &self,
        agent: Agent,
        asked: &Value,
        until: Instant,
        answer: Sender<Heard>,
    ) -> Listed {
        let ask: Option<Ask> = serde_json::from_value(asked.clone()).ok();
        // The window shows only a part of what a tool with a name of the
        // harness's own gets, so such a call is answered in the chat.
        match ask.filter(|ask| !is_new_name(ask) && !ask.is_access()) {
            Some(ask) => self.list_one(agent, About::Call { ask, until }, Some(answer)),
            None => self.in_chat(agent, "answer its question"),
        }
    }

    /// The chat of `agent` asks what is called `title`, and is the only place
    /// to answer it.
    pub fn in_chat(&self, agent: Agent, title: &str) -> Listed {
        self.list_one(agent, About::InChat(title.to_owned()), None)
    }

    fn list_one(&self, agent: Agent, about: About, answer: Option<Sender<Heard>>) -> Listed {
        let mut state = self.lock();
        state.last += 1;
        let number = state.last;
        let question = Question {
            number,
            agent,
            about,
        };
        state.open.push((question, answer));
        drop(state);
        self.news.tell();
        Listed {
            number,
            questions: self.clone(),
        }
    }

    /// Answers the call of question `number`, once.
    ///
    /// # Errors
    /// When the chat doesn't wait for it any more.
    pub fn answer(&self, number: u64, allow: bool) -> Result<(), String> {
        let (_, answer) = self.take(number).ok_or(OVER)?;
        let sent = answer.and_then(|answer| answer.send(Heard::Elsewhere(allow)).ok());
        sent.ok_or_else(|| OVER.to_owned())
    }

    fn take(&self, number: u64) -> Option<(Question, Option<Sender<Heard>>)> {
        let taken = {
            let mut state = self.lock();
            let at = state.open.iter().position(|(one, _)| one.number == number);
            at.map(|at| state.open.remove(at))
        };
        if taken.is_some() {
            self.news.tell();
        }
        taken
    }
}

/// Keeps a question listed until it is dropped.
#[must_use]
pub struct Listed {
    number: u64,
    questions: Questions,
}

impl Listed {
    /// No answer from elsewhere is taken from now on.
    pub fn close(&self) {
        self.questions.take(self.number);
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
#[path = "chat_questions_tests.rs"]
mod tests;
