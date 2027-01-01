//! Build or Plan: whether an agent may write in its worktree. The daemon
//! enforces it (`ARCHITECTURE.md` §3).

use ruvi_plugin_sdk::protocol::{Span, Style, ViewKey};
use serde::Serialize;

/// Builds a styled [`Span`] with no background override.
#[must_use]
pub(crate) fn span(text: impl Into<String>, style: Style) -> Span {
    Span {
        text: text.into(),
        style,
        bg: None,
    }
}

/// Builds a [`ViewKey`] binding `key` to `action` with description `desc`.
#[must_use]
pub(crate) fn view_key(key: impl Into<String>, action: &str, desc: &str) -> ViewKey {
    ViewKey {
        key: key.into(),
        action: action.to_owned(),
        desc: desc.to_owned(),
        reads: false,
    }
}

/// The lines of a window the cursor may stop on: those whose row does
/// something (`View::selectable`).
#[must_use]
pub(crate) fn choices<T>(rows: &[T], only_text: impl Fn(&T) -> bool) -> Vec<usize> {
    let does = rows.iter().enumerate().filter(|(_, row)| !only_text(row));
    does.map(|(line, _)| line).collect()
}

/// What the box sends for the key that switches the mode.
pub const SWITCH_MODE: &str = "mode";

/// The mode a message is sent in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The agent may edit its worktree.
    #[default]
    Build,
    /// The agent only reads.
    Plan,
}

impl Mode {
    /// The other mode.
    #[must_use]
    pub const fn switched(self) -> Self {
        match self {
            Self::Build => Self::Plan,
            Self::Plan => Self::Build,
        }
    }

    /// The style that marks it wherever it shows.
    #[must_use]
    pub const fn style(self) -> Style {
        match self {
            Self::Build => Style::Info,
            Self::Plan => Style::Warn,
        }
    }

    /// Its name on the screen.
    #[must_use]
    pub fn span(self) -> Span {
        let name = match self {
            Self::Build => "Build",
            Self::Plan => "Plan",
        };
        span(name, self.style())
    }

    /// `key` as the box's key that switches the mode.
    #[must_use]
    pub fn key(key: &str) -> ViewKey {
        view_key(key, SWITCH_MODE, "build/plan")
    }
}
