//! What a message to the project's chat is about: one goal, or the whole
//! project (harness decision `0130`). Ruvi shows the goal over the box and
//! sends its id with each message until the user drops it (Ruvi decision
//! `0141`).

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_plugin_sdk::protocol::{
    InputRef, InputSubject, Level, METHOD_NOT_FOUND, UiInputSubjectParams, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

use super::{Chats, Target, one_line};

/// What the line is about, and what dropping it does.
pub(crate) const LABEL: &str = "GOAL";
const WITHOUT: &str = "talk about the whole project";
/// The longest name that Ruvi takes, in characters.
const NAME_CHARS: usize = 256;
const OLD_RUVI: &str =
    "this Ruvi can't show what a message is about (Ruvi decision 0141); update it";

/// The goal that a message is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    /// The goal's id.
    pub id: String,
    /// What the goal is called.
    pub name: String,
}

impl Chats {
    /// The next messages in the open chat with `target` are about `goal`,
    /// until the user drops it.
    pub async fn talk_about(&self, host: &Host, target: &Target, goal: Subject) {
        let Some(input) = self.input_of(target) else {
            return;
        };
        let name = cut_chars(&one_line(&goal.name), NAME_CHARS);
        let params = UiInputSubjectParams {
            input: InputRef(input),
            subject: Some(InputSubject {
                id: goal.id.clone(),
                label: LABEL.to_owned(),
                text: name.clone(),
                without: WITHOUT.to_owned(),
            }),
        };
        if let Some(chat) = self.lock().get_mut(&input) {
            chat.goals.insert(goal.id, name);
        }
        let shown = host.request::<_, Value>(methods::UI_INPUT_SUBJECT, &params);
        let shown = shown.await;
        if let Err(err) = shown {
            let problem = if err.code == METHOD_NOT_FOUND {
                OLD_RUVI.to_owned()
            } else {
                format!("this chat is not about the goal: {}", err.message)
            };
            crate::plugin::show(host, true, Level::Warn, problem).await;
        }
    }
}
