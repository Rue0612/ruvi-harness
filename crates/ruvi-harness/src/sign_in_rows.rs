//! What the window of sign-ins shows (harness ADR `0058`). Only lines;
//! `sign_in_view` asks the daemon and takes the keys.

use std::path::{Path, PathBuf};

use ruvi_plugin_sdk::protocol::{Span, Style, ViewCopy};
use serde::Deserialize;

use crate::chat_output::clean;
use crate::fit;
use crate::mode::span;

/// Columns of the names of an account's facts, and of an agent's.
const NAME_COLUMNS: usize = 15;
/// Most columns of a path, and the parts of a longer one that stay.
const PATH_COLUMNS: usize = 50;
const PATH_START: usize = 4;
const PATH_END: usize = 2;

/// An agent of the config with a login that the harness keeps, as
/// `sign_in/list` says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignIn {
    pub agent: String,
    /// Whose account it is, such as `Claude`.
    pub name: String,
    /// The program that signs in, such as `Claude Code`.
    pub program: String,
    #[serde(default)]
    pub account: Option<Account>,
    /// Why the program could not say who is signed in.
    #[serde(default)]
    pub problem: Option<String>,
    /// What `sites` must say first, when it doesn't.
    #[serde(default)]
    pub missing: Option<Vec<String>>,
    /// Whether a code from the sign-in page can be pasted.
    #[serde(default)]
    pub paste_code: bool,
    pub kept_in: PathBuf,
}

/// Who is signed in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub name: Option<String>,
    pub plan: Option<String>,
    pub ends_at: Option<String>,
}

impl SignIn {
    /// The account in few words, for the home and for the list of agents.
    #[must_use]
    pub fn who(&self) -> Span {
        match &self.account {
            Some(account) => span(account.shown(), Style::Muted),
            None => span("not signed in", Style::Warn),
        }
    }
}

impl Account {
    fn shown(&self) -> String {
        clean(self.name.as_deref().unwrap_or("signed in"))
    }
}

/// How the page to sign in got to the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Browser {
    /// The program has no page yet.
    NoPage,
    /// Ruvi asks the user.
    Asking,
    Opened,
    /// The user said no.
    Refused,
    /// It can't open, and why.
    Failed(String),
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// Every agent, to choose one.
    Agents,
    /// One of them, by its place in the list.
    Agent(usize),
    /// Waiting for the user to sign in with that one.
    Waiting(usize, Browser),
    /// Waiting for the code that the sign-in page shows.
    Code(usize, Browser),
    /// The code was sent.
    Checking(usize),
    /// Waiting for the provider's program to sign out that one.
    SigningOut(usize),
}

/// What `<CR>` on a line does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Nothing.
    Text,
    Show(usize),
    Start(usize),
    OpenAgain,
    /// Copies the address of the page. Ruvi does it, not the harness.
    Copy,
    /// Signs in with a code in place of the browser's answer.
    PasteCode(usize),
    /// Returns to the list of agents.
    Back,
    /// Closes the window, which also cancels.
    Close,
    SignOut(usize),
}

/// The window: its title, its lines and what each one does.
#[derive(Debug, Default)]
pub struct Screen {
    pub title: String,
    pub lines: Vec<Vec<Span>>,
    pub rows: Vec<Row>,
    /// How many lines go above the field to write in, when there is one.
    pub field: Option<usize>,
    /// The address of the page and the choice that copies it, which need
    /// more room.
    pub copy: Option<ViewCopy>,
    /// The columns of the window, when Ruvi says them.
    cols: Option<u16>,
}

impl Screen {
    fn new(title: String, cols: Option<u16>) -> Self {
        let mut screen = Self {
            title,
            cols,
            ..Self::default()
        };
        screen.blank();
        screen
    }

    fn add(&mut self, line: Vec<Span>, row: Row) {
        self.lines.push(line);
        self.rows.push(row);
    }

    fn text(&mut self, text: impl Into<String>, style: Style) {
        self.add(vec![span(text, style)], Row::Text);
    }

    fn blank(&mut self) {
        self.text("", Style::Normal);
    }

    fn choice(&mut self, text: impl Into<String>, row: Row) {
        self.add(vec![span(text, Style::Normal)], row);
    }

    /// The columns left after `used` ones.
    fn room(&self, used: usize) -> usize {
        self.cols
            .map_or(usize::MAX, |cols| usize::from(cols).saturating_sub(used))
    }

    fn fact(&mut self, name: &str, value: &str) {
        let name = span(fit::pad(name, NAME_COLUMNS), Style::Muted);
        let value = fit::cut_end(value, self.room(NAME_COLUMNS));
        self.add(vec![name, span(value, Style::Normal)], Row::Text);
    }

    fn problem(&mut self, problem: &str) {
        for line in clean(problem).lines() {
            self.text(line, Style::Error);
        }
        self.blank();
    }
}

/// The lines of `page`, in a window of `cols` columns when Ruvi says them.
/// `problem` is what went wrong last, and `address` the page to sign in at.
#[must_use]
pub fn screen(
    agents: &[SignIn],
    page: &Page,
    problem: Option<&str>,
    cols: Option<u16>,
    address: Option<&str>,
) -> Screen {
    let one = |at: usize| agents.get(at);
    let many = agents.len() > 1;
    let shown = match page {
        Page::Agents => None,
        Page::Agent(at) => one(*at).map(|one| agent(one, *at, many, problem, cols)),
        Page::Waiting(at, browser) => one(*at).map(|one| waiting(one, *at, browser, cols, address)),
        Page::Code(at, browser) => one(*at).map(|one| code(one, browser, problem, cols, address)),
        Page::Checking(at) => one(*at).map(|one| checking(one, cols)),
        Page::SigningOut(at) => one(*at).map(|one| signing_out(one, cols)),
    };
    shown.unwrap_or_else(|| list(agents, cols))
}

fn list(agents: &[SignIn], cols: Option<u16>) -> Screen {
    let mut screen = Screen::new("Sign-ins".to_owned(), cols);
    for (at, one) in agents.iter().enumerate() {
        let name = fit::column(&clean(&one.agent), NAME_COLUMNS);
        let mut who = one.who();
        who.text = fit::cut_end(&who.text, screen.room(NAME_COLUMNS));
        screen.add(vec![span(name, Style::Normal), who], Row::Show(at));
    }
    if agents.is_empty() {
        screen.text("No agent keeps a sign-in in the harness.", Style::Muted);
    }
    screen
}

fn agent(one: &SignIn, at: usize, many: bool, problem: Option<&str>, cols: Option<u16>) -> Screen {
    let name = clean(&one.name);
    let problem = problem.or(one.problem.as_deref());
    if let Some(account) = &one.account {
        return signed_in(one, account, at, many, problem, cols);
    }
    let mut screen = Screen::new(format!("Set up {name} for the agents"), cols);
    if let Some(problem) = problem {
        screen.problem(problem);
    }
    if let Some(sites) = &one.missing {
        missing(&mut screen, one, sites);
        if many {
            screen.choice("Back", Row::Back);
        }
        screen.choice("Close", Row::Close);
        return screen;
    }
    screen.text("The agents get a sign-in of their own.", Style::Normal);
    let untouched = format!("The {name} you already use on this computer is not touched.");
    screen.text(untouched, Style::Normal);
    screen.blank();
    never_sees(&mut screen, one);
    screen.choice(format!("Sign in with your {name} plan"), Row::Start(at));
    if many {
        screen.choice("Back", Row::Back);
    }
    screen.choice("Not now", Row::Close);
    screen
}

/// The user opens every site by hand, so this only says what to write.
fn missing(screen: &mut Screen, one: &SignIn, sites: &[String]) {
    let program = clean(&one.program);
    let why = format!("{program} needs a site that config.toml doesn't open yet.");
    screen.text(why, Style::Warn);
    screen.text("Write this there and save:", Style::Normal);
    screen.blank();
    let table = clean(&one.agent);
    let table = format!("[plugin.ruvi-harness.config.agents.{table}]");
    screen.text(table, Style::Accent);
    let sites: Vec<String> = sites.iter().map(|s| format!("\"{}\"", clean(s))).collect();
    let line = format!("sites = [{}]", sites.join(", "));
    screen.text(line, Style::Accent);
    screen.blank();
    screen.text(
        "The harness restarts by itself once no agent works.",
        Style::Normal,
    );
    screen.text(
        ":Harness restart does it now, and stops the agents at work.",
        Style::Normal,
    );
    screen.blank();
}

fn never_sees(screen: &mut Screen, one: &SignIn) {
    let program = clean(&one.program);
    let note = format!("Ruvi never sees your password. {program} keeps the sign-in.");
    screen.text(note, Style::Muted);
    screen.blank();
}

fn waiting(
    one: &SignIn,
    at: usize,
    browser: &Browser,
    cols: Option<u16>,
    address: Option<&str>,
) -> Screen {
    let mut screen = Screen::new(format!("Sign in to {}", clean(&one.name)), cols);
    screen.text(says(one, browser), Style::Normal);
    screen.blank();
    let line = address.map(|address| by_hand(&mut screen, address));
    if *browser == Browser::Refused {
        screen.text("Nobody is signed in yet.", Style::Warn);
    } else {
        screen.text("Waiting for you to finish…", Style::Warn);
    }
    screen.blank();
    never_sees(&mut screen, one);
    if *browser != Browser::NoPage {
        again(&mut screen, line);
        if one.paste_code {
            screen.choice("Paste a code instead", Row::PasteCode(at));
        }
    }
    screen.choice("Cancel", Row::Close);
    screen
}

/// The choices about a page that Ruvi was asked to open. `line` is where its
/// address is.
fn again(screen: &mut Screen, line: Option<usize>) {
    screen.choice("Open the browser again", Row::OpenAgain);
    if let Some(text) = line {
        screen.copy = Some(ViewCopy {
            text,
            choice: Some(screen.lines.len()),
        });
        screen.choice("Copy the address", Row::Copy);
    }
}

/// How the sign-in page got to the browser, in words.
fn says(one: &SignIn, browser: &Browser) -> String {
    let program = clean(&one.program);
    match browser {
        Browser::NoPage => format!("{program} is getting its page ready."),
        Browser::Asking => format!("Ruvi asks if it may open the page of {program}."),
        Browser::Opened => {
            format!("The page of {program} is open in your browser. Sign in there.")
        }
        Browser::Refused => "The browser was not opened.".to_owned(),
        Browser::Failed(why) => format!("The browser did not open: {}", clean(why)),
    }
}

/// The address, to open by hand, in one line that Ruvi wraps. Returns which.
fn by_hand(screen: &mut Screen, address: &str) -> usize {
    screen.text("Or open this address yourself:", Style::Normal);
    let line = screen.lines.len();
    screen.text(clean(address), Style::Accent);
    screen.blank();
    line
}

fn code(
    one: &SignIn,
    browser: &Browser,
    problem: Option<&str>,
    cols: Option<u16>,
    address: Option<&str>,
) -> Screen {
    let title = format!("Sign in to {} with a code", clean(&one.name));
    let mut screen = Screen::new(title, cols);
    if let Some(problem) = problem {
        screen.problem(problem);
    }
    let opened = *browser == Browser::Opened;
    if !opened {
        screen.text(says(one, browser), Style::Normal);
        screen.blank();
    }
    let line = address.map(|address| by_hand(&mut screen, address));
    let page = if opened {
        "that opened in your browser"
    } else {
        "in your browser"
    };
    screen.text(format!("1. Sign in on the page {page}."), Style::Normal);
    screen.text("2. The page shows a code. Copy it.", Style::Normal);
    screen.text("3. Paste it here and press Enter.", Style::Normal);
    screen.blank();
    screen.field = Some(screen.lines.len());
    screen.blank();
    if *browser != Browser::NoPage {
        again(&mut screen, line);
    }
    screen.choice("Cancel", Row::Close);
    screen
}

fn checking(one: &SignIn, cols: Option<u16>) -> Screen {
    let name = clean(&one.name);
    let mut screen = Screen::new(format!("Sign in to {name} with a code"), cols);
    screen.text("Checking the code…", Style::Warn);
    screen.blank();
    screen.choice("Cancel", Row::Close);
    screen
}

fn signing_out(one: &SignIn, cols: Option<u16>) -> Screen {
    let (name, program) = (clean(&one.name), clean(&one.program));
    let mut screen = Screen::new(format!("Sign out of {name}"), cols);
    screen.text(format!("Signing out of {name}…"), Style::Warn);
    screen.blank();
    screen.text(format!("Waiting for {program} to finish."), Style::Muted);
    screen
}

fn signed_in(
    one: &SignIn,
    account: &Account,
    at: usize,
    many: bool,
    problem: Option<&str>,
    cols: Option<u16>,
) -> Screen {
    let (name, program) = (clean(&one.name), clean(&one.program));
    let mut screen = Screen::new(format!("{name} sign-in"), cols);
    if let Some(problem) = problem {
        screen.problem(problem);
    }
    screen.fact("Account", &account.shown());
    if let Some(plan) = &account.plan {
        screen.fact("Plan", &format!("{name} {}", capitalized(&clean(plan))));
    }
    if let Some(ends) = &account.ends_at {
        screen.fact("Sign-in ends", day_of(&clean(ends)));
    }
    screen.fact("Used by", "the agents of Ruvi only");
    screen.fact("Kept by", &program);
    let room = screen.room(NAME_COLUMNS);
    let kept_in = clean(&short(&one.kept_in, room.min(PATH_COLUMNS)));
    // A folder name alone may still be too long.
    screen.fact("Kept in", &fit::cut_start(&kept_in, room));
    screen.blank();
    screen.choice("Sign in with another account", Row::Start(at));
    screen.choice("Sign out", Row::SignOut(at));
    if many {
        screen.choice("Back", Row::Back);
    }
    screen.choice("Close", Row::Close);
    screen
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

/// `path` with `~` for the home directory, and without its middle when it
/// doesn't fit in `columns`.
fn short(path: &Path, columns: usize) -> String {
    let inside = std::env::home_dir().and_then(|home| path.strip_prefix(home).ok());
    let whole = inside.map_or_else(
        || path.display().to_string(),
        |rest| format!("~/{}", rest.display()),
    );
    let parts: Vec<&str> = whole.split('/').collect();
    if fit::width(&whole) <= columns || parts.len() <= PATH_START + PATH_END {
        return whole;
    }
    let (start, end) = (&parts[..PATH_START], &parts[parts.len() - PATH_END..]);
    format!("{}/…/{}", start.join("/"), end.join("/"))
}

/// The day of `moment`, a date that may have a time after it, as in
/// `2027-06-01T00:00:00Z`.
fn day_of(moment: &str) -> &str {
    moment.split_once('T').map_or(moment, |(day, _)| day)
}

#[cfg(test)]
#[path = "sign_in_rows_tests.rs"]
mod tests;
