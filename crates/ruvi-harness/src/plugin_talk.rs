//! `<CR>` on a goal: the project's chat, about that goal (harness decision
//! `0130`).

use ruvi_plugin_sdk::protocol::Level;

use super::{Doing, open_chat, show};
use crate::chat::subject::Subject;
use crate::chat::{Target, project};

impl Doing {
    /// Goes to the project's chat, or opens it, and makes the next messages
    /// about the goal.
    pub(super) async fn talk(self) {
        let target = Target::of_project(self.about.root, self.socket);
        let its = target.clone();
        let made = tokio::task::spawn_blocking(move || project::create(&its)).await;
        let made = made.unwrap_or_else(|err| Err(err.to_string()));
        if let Err(problem) = made {
            return show(&self.host, true, Level::Warn, problem).await;
        }
        let (host, chats) = (self.host.clone(), self.chats.clone());
        open_chat(host, chats, target.clone(), self.start).await;
        let goal = Subject {
            id: self.about.goal,
            name: self.about.name,
        };
        self.chats.talk_about(&self.host, &target, goal).await;
    }
}
