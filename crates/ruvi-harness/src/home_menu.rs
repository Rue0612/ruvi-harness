//! The lines of the home's menu.

use ruvi_plugin_sdk::protocol::{HomeItem, HomeItemKind, Style};

use super::{CHATS, LIMITS, MAP, MODELS, State, WORKTREES};
use crate::commands_view::COMMANDS;
use crate::home_sign_ins::line;
use crate::models_rows::Choice;
use crate::notes_view::NOTES;
use crate::notices_view;

impl State {
    pub(super) fn menu(&self) -> Vec<HomeItem> {
        let item = |key: &str, desc: &str, kind| HomeItem {
            key: key.to_owned(),
            desc: desc.to_owned(),
            kind,
            action: String::new(),
            note: String::new(),
            note_style: Style::Muted,
        };
        let open = self.running.map(|n| format!("{n} open"));
        let count = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
        let mut menu = vec![
            self.new_agent(item(&self.keys.new_agent, "New agent", HomeItemKind::Write)),
            HomeItem {
                action: MAP.to_owned(),
                note: open.unwrap_or_default(),
                note_style: Style::Info,
                ..item(&self.keys.map, "Map of the agents", HomeItemKind::Action)
            },
            item(&self.keys.pending, "Pending", HomeItemKind::Pending),
            HomeItem {
                action: WORKTREES.to_owned(),
                note: count(self.worktrees),
                ..item(&self.keys.worktrees, "Worktrees", HomeItemKind::Action)
            },
            HomeItem {
                action: CHATS.to_owned(),
                note: count(self.chats),
                ..item(&self.keys.chats, "Chats", HomeItemKind::Action)
            },
            HomeItem {
                action: COMMANDS.to_owned(),
                note: count(self.commands),
                ..item(
                    &self.keys.commands,
                    "Commands agents may run",
                    HomeItemKind::Action,
                )
            },
            HomeItem {
                action: NOTES.to_owned(),
                note: count(self.notes),
                ..item(
                    &self.keys.notes,
                    "Notes of the agents",
                    HomeItemKind::Action,
                )
            },
            HomeItem {
                action: MODELS.to_owned(),
                note: self
                    .default_ai
                    .as_ref()
                    .map(Choice::name)
                    .unwrap_or_default(),
                ..item(&self.keys.models, "AI models", HomeItemKind::Action)
            },
            HomeItem {
                action: LIMITS.to_owned(),
                note: self.spent.clone().unwrap_or_default(),
                ..item(&self.keys.limits, "Spending limits", HomeItemKind::Action)
            },
        ];
        let told = self.notices.as_deref();
        menu.extend(told.map(|told| notices_view::line(&self.keys.notifications, told)));
        let who = self.sign_ins.as_ref();
        menu.extend(who.map(|who| line(&self.keys.sign_ins, who)));
        menu
    }
}
