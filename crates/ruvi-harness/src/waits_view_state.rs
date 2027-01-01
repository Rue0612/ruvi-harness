//! In-memory state of an open waits window (`waits_view.rs`), including staged
//! marks and any pending inline discard confirmation.

use std::time::Instant;

use ruvi_plugin_sdk::protocol::{View, ViewId};

use crate::singleton_float::FloatState;
use crate::team_list::Access;
use crate::waits_cards::{Answer, Answers, CHANGE, Choice, Discard, Shown, WRITE, can_allow, view};
use crate::waits_list::{Everything, Goes, Request, What};
use crate::waits_view::About;

/// Action waiting for inline confirmation before discarding unsent marks.
pub(super) enum Pending {
    /// Open an item from the waits window.
    Open { id: String, goes: Goes },
    /// Replace the open window with another project or team.
    Scope(Box<About>),
}

pub(super) struct Open {
    pub(super) view: ViewId,
    /// The columns of the window, when Ruvi says them.
    pub(super) cols: Option<u16>,
    pub(super) about: About,
    pub(super) all: Everything,
    pub(super) answers: Answers,
    /// Pending destructive navigation while unsent marks exist.
    pub(super) pending: Option<Pending>,
    /// What Ruvi shows now.
    pub(super) drawn: Option<View>,
}

impl Open {
    pub(super) fn new(about: About) -> Self {
        Self {
            view: ViewId(0),
            cols: None,
            all: about.everything(),
            about,
            answers: Answers::new(),
            pending: None,
            drawn: None,
        }
    }

    pub(super) fn marked_count(&self) -> usize {
        self.all
            .requests
            .iter()
            .filter(|one| matches!(self.answers.get(&one.id), Some(Answer::Marked(_))))
            .count()
    }

    pub(super) fn content(&self) -> View {
        let discard = (self.marked_count() > 0)
            .then_some(self.pending.as_ref())
            .flatten()
            .map(|pending| match pending {
                Pending::Open { .. } => Discard::Open,
                Pending::Scope(about) => Discard::Scope(&about.name),
            });
        view(&Shown {
            name: &self.about.name,
            all: &self.all,
            answers: &self.answers,
            cols: self.cols.map(usize::from),
            keys: &self.about.keys,
            discard,
            now: Instant::now(),
        })
    }

    /// Takes what waits now. An answer goes with its request.
    pub(super) fn look(&mut self) {
        self.all = self.about.everything();
        let all = &self.all;
        self.answers.retain(|id, _| all.request(id).is_some());
        if self.marked_count() == 0 {
            self.pending = None;
        }
    }

    /// Marks `choice` for the request `id`, or takes the same mark off.
    pub(super) fn mark(&mut self, id: &str, choice: Choice) {
        let Some(request) = self.all.request(id) else {
            return;
        };
        let fits = match (&request.what, &choice) {
            (_, Choice::Deny) | (What::Access(_), Choice::Command(_)) => true,
            (What::Call { ask, .. }, Choice::Allow) => can_allow(ask),
            _ => false,
        };
        if !fits {
            return;
        }
        match self.answers.get(id) {
            // It left already.
            Some(Answer::Sending(_) | Answer::Sent(_)) => {}
            Some(Answer::Marked(now)) if *now == choice => {
                self.answers.remove(id);
                self.pending = None;
            }
            _ => {
                self.answers.insert(id.to_owned(), Answer::Marked(choice));
                self.pending = None;
            }
        }
    }

    /// The request `id` that a window of its own answers, when `action` is
    /// the key that opens it.
    pub(super) fn wanted(&self, id: &str, action: &str) -> Option<Access> {
        let What::Access(access) = &self.all.request(id)?.what else {
            return None;
        };
        let its = if access.command.is_some() {
            CHANGE
        } else {
            WRITE
        };
        let left = matches!(
            self.answers.get(id),
            Some(Answer::Sending(_) | Answer::Sent(_))
        );
        (action == its && !left).then(|| access.clone())
    }

    /// The marked answers, in the order of the window. They leave now.
    pub(super) fn take_marked(&mut self) -> Vec<(Request, Choice)> {
        let mut marked = Vec::new();
        for request in &self.all.requests {
            let answer = self.answers.get_mut(&request.id);
            if let Some(answer) = answer
                && let Answer::Marked(choice) = answer.clone()
            {
                *answer = Answer::Sending(choice.clone());
                marked.push((request.clone(), choice));
            }
        }
        if !marked.is_empty() {
            self.pending = None;
        }
        marked
    }

    /// Replaces the open window's scope and drops any unsent marks.
    pub(super) fn replace_scope(&mut self, about: About) {
        self.all = about.everything();
        self.about = about;
        self.answers.clear();
        self.pending = None;
        self.drawn = None;
    }
}

impl FloatState for Open {
    fn view_id(&self) -> ViewId {
        self.view
    }

    fn set_view_id(&mut self, id: ViewId) {
        self.view = id;
    }

    fn cols(&self) -> Option<u16> {
        self.cols
    }

    fn set_cols(&mut self, cols: Option<u16>) {
        self.cols = cols;
    }

    fn render(&mut self) -> View {
        let content = self.content();
        self.drawn = Some(content.clone());
        content
    }
}
