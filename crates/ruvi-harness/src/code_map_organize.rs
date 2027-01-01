//! The window that puts the parts of the code map in other folders (harness
//! decision `0115`): how, then what it waits for. The map shows what comes
//! out, and only the user keeps it ([`crate::code_map_screen`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::{
    Span, Style, UiFieldSubmitParams, UiKeyParams, UiOpenResult, UiUpdateParams, View, ViewField,
    ViewId, ViewKey, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

use crate::fit;
use crate::mode::{choices, span, view_key};
use crate::singleton_float;

const TITLE: &str = "Organize the folders";
/// Under the ways, and under the field.
const SAFE: &str = "Only the map changes. No file moves.";
/// Over the field.
const LABEL: &str = "How should an agent organize them?";
const EXAMPLE: &str = "Such as: by who touches my files";
const BACK: &str = "Back";
const LINKS_WORK: &str = "Reading the code…";
const AGENT_WORKS: &str = "An agent is reading the parts…";
/// Under it: the only key there is Ruvi's.
const STOPS: &str = "It stops if you close this.";
/// What the only key sends: it takes the line.
const CHOOSE: &str = "choose";
const CHOOSE_KEY: &str = "<CR>";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 64;
const HEIGHT: u8 = 60;
/// Columns between a way and what it means.
const GAP: usize = 4;

/// How to organize the parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum How {
    /// What works together, by the code alone.
    Links,
    /// By the job of each part. An agent reads them.
    Jobs,
    /// As the user says. An agent does it.
    Words(String),
}

impl How {
    /// What `code/organize` calls it, and the user's words.
    pub fn wire(&self) -> (&'static str, &str) {
        match self {
            Self::Links => ("links", ""),
            Self::Jobs => ("jobs", ""),
            Self::Words(words) => ("words", words),
        }
    }
}

/// What a line of the window is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Text,
    Way(How),
    /// Asks for the words.
    Another,
    Back,
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    Ways {
        /// Why the last one gave no folders.
        problem: Option<String>,
    },
    Words,
    Works(How),
}

/// The lines of `page`, with what each is, and where the field goes.
fn lines(page: &Page) -> (Vec<(Vec<Span>, Row)>, Option<usize>) {
    let text = |text: &str, style| (vec![span(text, style)], Row::Text);
    let blank = || text("", Style::Normal);
    match page {
        Page::Ways { problem } => {
            let mut lines = vec![blank()];
            if let Some(problem) = problem {
                lines.extend([text(&show_hidden(problem), Style::Error), blank()]);
            }
            let ways = [
                (
                    "By what works together",
                    "from the code, no tokens",
                    Row::Way(How::Links),
                ),
                (
                    "By what each part does",
                    "an agent reads the parts",
                    Row::Way(How::Jobs),
                ),
                ("Another way", "you say how, an agent does it", Row::Another),
            ];
            let widest = ways.iter().map(|(way, ..)| fit::width(way)).max();
            let room = widest.unwrap_or_default() + GAP;
            for (way, means, row) in ways {
                let way = span(fit::pad(way, room), Style::Normal);
                lines.extend([(vec![way, span(means, Style::Muted)], row), blank()]);
            }
            lines.push(text(SAFE, Style::Muted));
            (lines, None)
        }
        Page::Words => {
            let back = (vec![span(BACK, Style::Normal)], Row::Back);
            let lines = vec![
                blank(),
                blank(),
                text(EXAMPLE, Style::Muted),
                text(SAFE, Style::Muted),
                blank(),
                back,
            ];
            (lines, Some(1))
        }
        Page::Works(How::Links) => (vec![blank(), text(LINKS_WORK, Style::Normal)], None),
        Page::Works(_) => {
            let works = text(AGENT_WORKS, Style::Normal);
            let lines = vec![blank(), works, blank(), text(STOPS, Style::Muted)];
            (lines, None)
        }
    }
}

fn view(page: &Page) -> View {
    let (lines, field) = lines(page);
    let (lines, rows): (Vec<_>, Vec<_>) = lines.into_iter().unzip();
    let keys: Vec<ViewKey> = match page {
        // Closing the window, which Ruvi's own keys do, stops the agent.
        Page::Works(_) => Vec::new(),
        Page::Ways { .. } | Page::Words => vec![view_key(CHOOSE_KEY, CHOOSE, CHOOSE)],
    };
    View {
        kind: ViewKind::Float,
        title: Some(TITLE.to_owned()),
        lines,
        width: Some(WIDTH),
        height: Some(HEIGHT),
        list: !keys.is_empty(),
        details: Vec::new(),
        cards: Vec::new(),
        field: field.map(|at| ViewField {
            label: LABEL.to_owned(),
            mask: None,
            at: Some(at),
        }),
        cursor: None,
        copy: None,
        selectable: Some(choices(&rows, |row| *row == Row::Text)),
        keys,
        page: None,
    }
}

struct Open {
    view: u64,
    page: Page,
}

/// What came of a key in the window.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// It isn't of this window.
    No,
    /// The window took it.
    Yes,
    /// The user chose: the parts are to be organized like this, for this
    /// window.
    Go(u64, How),
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct OrganizeWindow(Arc<Mutex<Option<Open>>>);

impl OrganizeWindow {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window, unless it is open: `o` can come twice before Ruvi
    /// shows it.
    ///
    /// # Errors
    /// When Ruvi doesn't open it.
    pub async fn open(&self, host: &Host) -> Result<(), String> {
        if self.lock().is_some() {
            return Ok(());
        }
        let page = Page::Ways { problem: None };
        let content = view(&page);
        let opened = host.request::<_, UiOpenResult>(methods::UI_OPEN, &content);
        let view = opened.await.map_err(|err| err.message)?.view.0;
        *self.lock() = Some(Open { view, page });
        Ok(())
    }

    /// Takes a `ui/key`.
    pub fn key(&self, host: &Host, params: &Value) -> Taken {
        let Ok(UiKeyParams { view, line, .. }) = serde_json::from_value(params.clone()) else {
            return Taken::No;
        };
        let mut open = self.lock();
        let Some(open) = open.as_mut().filter(|open| open.view == view.0) else {
            return Taken::No;
        };
        let row = line.and_then(|line| lines(&open.page).0.into_iter().nth(line));
        let (page, taken) = match row.map(|(_, row)| row) {
            Some(Row::Way(how)) => (Page::Works(how.clone()), Taken::Go(open.view, how)),
            Some(Row::Another) => (Page::Words, Taken::Yes),
            Some(Row::Back) => (Page::Ways { problem: None }, Taken::Yes),
            Some(Row::Text) | None => return Taken::Yes,
        };
        open.turn_to(host, page);
        taken
    }

    /// Takes the text of the field.
    pub fn submitted(&self, host: &Host, params: &Value) -> Taken {
        let Ok(UiFieldSubmitParams { view, text }) = serde_json::from_value(params.clone()) else {
            return Taken::No;
        };
        let mut open = self.lock();
        let Some(open) = open.as_mut().filter(|open| open.view == view.0) else {
            return Taken::No;
        };
        if open.page != Page::Words {
            return Taken::Yes;
        }
        let how = How::Words(text);
        open.turn_to(host, Page::Works(how.clone()));
        Taken::Go(open.view, how)
    }

    /// Shows the ways again in window `view`, and why there are no new
    /// folders.
    pub fn failed(&self, host: &Host, view: u64, problem: String) {
        if let Some(open) = self.lock().as_mut().filter(|open| open.view == view) {
            let problem = Some(problem);
            open.turn_to(host, Page::Ways { problem });
        }
    }

    /// Closes window `view`, whose work is done. `false` when the user closed
    /// it before, and wants nothing of it any more.
    pub async fn done(&self, host: &Host, view: u64) -> bool {
        if self.lock().take_if(|open| open.view == view).is_none() {
            return false;
        }
        singleton_float::close(host, ViewId(view)).await;
        true
    }

    /// The map of the window is gone, so the window goes too. Whether it
    /// worked, so that has to stop.
    pub fn leave(&self, host: &Host) -> bool {
        let Some(open) = self.lock().take() else {
            return false;
        };
        let host = host.clone();
        tokio::spawn(async move { singleton_float::close(&host, ViewId(open.view)).await });
        matches!(open.page, Page::Works(_))
    }

    /// Takes a `ui/closed`. Whether the window worked, so that has to stop.
    pub fn closed(&self, params: &Value) -> bool {
        let Ok(ViewRef { view }) = serde_json::from_value(params.clone()) else {
            return false;
        };
        let closed = self.lock().take_if(|open| open.view == view.0);
        closed.is_some_and(|open| matches!(open.page, Page::Works(_)))
    }
}

impl Open {
    fn turn_to(&mut self, host: &Host, page: Page) {
        let update = UiUpdateParams {
            view: ViewId(self.view),
            content: view(&page),
        };
        self.page = page;
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
        });
    }
}

#[cfg(test)]
#[path = "code_map_organize_tests.rs"]
mod tests;
