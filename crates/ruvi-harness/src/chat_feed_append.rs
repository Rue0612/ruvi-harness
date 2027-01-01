//! New blocks on their way to Ruvi.

use ruvi_plugin_sdk::protocol::{
    ChatAppendParams, ChatBlock, ChatBlockKind, ChatSubject, TabRef, methods,
};

use super::{Feed, KEPT_BLOCKS, Opens, State};
use crate::chat::subject::LABEL;

impl Feed {
    /// Adds a block that `opens` this, and returns its id.
    pub(super) fn append(
        &self,
        state: &mut State,
        kind: ChatBlockKind,
        text: String,
        opens: Option<&Opens>,
    ) -> u64 {
        state.last_id += 1;
        let id = state.last_id;
        // Ruvi refuses a list that names a block it dropped.
        let oldest = (id + 1).saturating_sub(KEPT_BLOCKS);
        state.shown = state.shown.split_off(&oldest);
        state.opens = state.opens.split_off(&oldest);
        state.waiting = state.waiting.split_off(&oldest);
        state.origins = state.origins.split_off(&oldest);
        state.tasks = state.tasks.split_off(&oldest);
        state.shown.insert(id, (kind, text.clone()));
        state.opens.extend(opens.map(|opens| (id, opens.clone())));
        let task = self.task(kind, opens);
        state.tasks.extend(task.clone().map(|task| (id, task)));
        self.send_new(vec![ChatBlock {
            id,
            kind,
            text,
            task,
            subject: opens.and_then(over_message),
        }]);
        id
    }

    /// Sends new `blocks`.
    pub(super) fn send_new(&self, blocks: Vec<ChatBlock>) {
        let tab = TabRef(self.tab);
        self.call(methods::CHAT_APPEND, &ChatAppendParams { tab, blocks });
    }
}

/// The line over a message: the goal it is about.
pub(super) fn over_message(opens: &Opens) -> Option<ChatSubject> {
    let Opens::Goal(goal) = opens else {
        return None;
    };
    Some(ChatSubject {
        label: LABEL.to_owned(),
        text: goal.clone(),
    })
}
