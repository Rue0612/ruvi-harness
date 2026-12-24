//! Build or Plan: whether an agent may write in its worktree. The daemon
//! enforces it (`ARCHITECTURE.md` §3).

use serde::Serialize;

use crate::protocol_home::{Span, Style, ViewKey};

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
        Span::new(name, self.style())
    }

    /// `key` as the box's key that switches the mode.
    #[must_use]
    pub fn key(key: &str) -> ViewKey {
        ViewKey::new(key, SWITCH_MODE, "build/plan")
    }
}
