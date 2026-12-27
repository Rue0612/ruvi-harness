//! The home's line of sign-ins, and its window (harness ADR `0058`).

use crate::daemon::Daemon;

use ruvi_plugin_sdk::protocol::{HomeItem, HomeItemKind, Span, Style};
use ruvi_plugin_sdk::tokio::host::Host;

use crate::chat_output::clean;
use crate::home::Home;
use crate::mode::span;
use crate::sign_in_rows::{Row, SignIn};
use crate::sign_in_view::list;

/// What the menu sends for its line of sign-ins.
pub const SIGN_INS: &str = "sign-ins";

/// The menu's line, with `key` and `who` is signed in.
pub(crate) fn line(key: &str, who: &Span) -> HomeItem {
    HomeItem {
        key: key.to_owned(),
        desc: "Sign-ins".to_owned(),
        kind: HomeItemKind::Action,
        action: SIGN_INS.to_owned(),
        note: who.text.clone(),
        note_style: who.style,
    }
}

impl Home {
    /// Asks the daemon who the agents are signed in as, and shows it in the
    /// menu.
    pub(crate) async fn ask_sign_ins(&self, socket: &Daemon) {
        // A daemon from before the sign-ins has none to show.
        let agents = list(socket).await.unwrap_or_default();
        if let Some(tab) = self.tab() {
            self.change(tab, |state| state.sign_ins = note(&agents));
        }
    }

    /// Does what a line of the window says, and shows who is signed in then.
    pub(crate) async fn take_sign_in(&self, host: &Host, socket: &Daemon, row: Row) {
        if self.sign_ins.take(host, row).await {
            self.ask_sign_ins(socket).await;
        }
    }
}

/// The first agent that nobody signed in, or else who is signed in.
fn note(agents: &[SignIn]) -> Option<Span> {
    let out = agents.iter().find(|one| one.account.is_none());
    if out.is_none() && agents.len() > 1 {
        return Some(span(format!("{} signed in", agents.len()), Style::Muted));
    }
    let one = out.or(agents.first())?;
    let who = one.who();
    Some(span(
        format!("{} · {}", clean(&one.agent), who.text),
        who.style,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sign_in_rows::Account;

    #[test]
    fn the_menu_names_who_is_not_signed_in_first() {
        let one = |agent: &str, name: Option<&str>| SignIn {
            agent: agent.to_owned(),
            account: name.map(|name| Account {
                name: Some(name.to_owned()),
                ..Account::default()
            }),
            ..SignIn::default()
        };
        let (claude, codex) = (one("claude", Some("me")), one("codex", None));
        let text = |agents: &[SignIn]| note(agents).map(|note| note.text);
        assert_eq!(text(&[]), None);
        assert_eq!(text(std::slice::from_ref(&claude)).unwrap(), "claude · me");
        assert_eq!(
            text(&[claude.clone(), codex]).unwrap(),
            "codex · not signed in"
        );
        assert_eq!(text(&[claude.clone(), claude]).unwrap(), "2 signed in");
    }
}
