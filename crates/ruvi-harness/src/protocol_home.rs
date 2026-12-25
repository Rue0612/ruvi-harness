//! The part of Ruvi's plugin API that draws the home tab (Ruvi decision
//! 0041), windows with a list, and styled text.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Method names, as in Ruvi's `ruvi_protocols::plugin::methods`.
pub mod methods {
    pub const HOME_SHOW: &str = "home/show";
    pub const HOME_UPDATE: &str = "home/update";
    pub const HOME_CLOSE: &str = "home/close";
    pub const HOME_ACTION: &str = "home/action";
    pub const UI_INPUT_KEY: &str = "ui/input/key";
    pub const UI_INPUT_RESTORE: &str = "ui/input/restore";
    pub const UI_INPUT_STATUS: &str = "ui/input/status";
    pub const UI_OPEN: &str = "ui/open";
    pub const UI_UPDATE: &str = "ui/update";
    pub const UI_CLOSE: &str = "ui/close";
    pub const UI_KEY: &str = "ui/key";
    pub const UI_CLOSED: &str = "ui/closed";
}

/// What a text means; the theme gives its color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    #[default]
    Normal,
    Muted,
    Accent,
    Ok,
    Warn,
    Error,
    Info,
    Brand,
    Background,
}

/// A run of text with one style.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Span {
    pub text: String,
    pub style: Style,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<Style>,
}

impl Span {
    /// `text` in `style`.
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
            bg: None,
        }
    }
}

/// `tab/open` parameters of the home.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeOpenParams {
    pub root: PathBuf,
    pub title: String,
    pub home: bool,
    /// Take the place of the empty tab Ruvi starts with.
    pub at_start: bool,
}

/// What a menu line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HomeItemKind {
    /// Sends `home/action`.
    Action,
    /// Goes to the text box.
    Write,
    /// Opens Ruvi's list of what waits for the user, which also counts it.
    Pending,
}

/// One line of the home's menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeItem {
    pub key: String,
    pub desc: String,
    pub kind: HomeItemKind,
    pub action: String,
    pub note: String,
    pub note_style: Style,
}

/// `home/update` parameters: all the home shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HomeUpdateParams {
    pub tab: u64,
    pub logo: Vec<Vec<Span>>,
    pub status: Vec<Span>,
    pub accent: Style,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Span>,
    pub menu: Vec<HomeItem>,
}

/// `home/action` notification: the user chose a menu line.
#[derive(Clone, Debug, Deserialize)]
pub struct HomeActionParams {
    pub tab: u64,
    pub action: String,
}

/// `ui/input/key` notification: the user pressed one of a box's keys.
#[derive(Clone, Debug, Deserialize)]
pub struct InputKeyParams {
    pub input: u64,
    pub action: String,
}

/// `ui/input/restore` parameters: gives back a text that wasn't used.
#[derive(Clone, Debug, Serialize)]
pub struct InputRestoreParams {
    pub input: u64,
    pub text: String,
}

/// `ui/input/status` parameters: what the statusline shows for a box's tab.
#[derive(Clone, Debug, Serialize)]
pub struct InputStatusParams {
    pub input: u64,
    pub status: Vec<Span>,
}

/// A key of a box or of a window, sent back as `action`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ViewKey {
    pub key: String,
    pub action: String,
    pub desc: String,
}

impl ViewKey {
    /// `key` that sends `action`, named `desc` on the screen.
    pub fn new(key: impl Into<String>, action: &str, desc: &str) -> Self {
        Self {
            key: key.into(),
            action: action.to_owned(),
            desc: desc.to_owned(),
        }
    }
}

/// `ui/open` parameters of a window with a list.
#[derive(Clone, Debug, Serialize)]
pub struct ListView {
    pub kind: &'static str,
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub list: bool,
    pub lines: Vec<Vec<Span>>,
    pub keys: Vec<ViewKey>,
}

/// `ui/update` parameters: all the window shows from now on.
#[derive(Clone, Debug, Serialize)]
pub struct ViewUpdate {
    pub view: u64,
    #[serde(flatten)]
    pub list: ListView,
}

/// `ui/open` result, and the parameters that name an open window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewRef {
    pub view: u64,
}

/// `ui/key` notification: a key of a window was pressed on `line`.
#[derive(Clone, Debug, Deserialize)]
pub struct ViewKeyParams {
    pub view: u64,
    pub action: String,
    #[serde(default)]
    pub line: Option<usize>,
}
