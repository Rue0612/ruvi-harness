//! The list of the project's agent worktrees in a window: `<CR>` opens one
//! in a tab.

use crate::daemon::Daemon;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::daemon::DaemonClient;
use ruvi_plugin_sdk::protocol::{
    Level, Span, Style, UiKeyParams, View, ViewId, ViewKind, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::complete::{Item, running_items, worktree_items};
use crate::mode::{span, view_key};

/// What the window sends for the key that opens a worktree.
const OPEN: &str = "open";
/// The key that does.
const OPEN_KEY: &str = "<CR>";
/// Size of the window, in percent of the screen.
const WIDTH: u8 = 60;
const HEIGHT: u8 = 50;
/// Columns between an id and what follows it.
const GAP: usize = 2;
/// Told when there is nothing to list.
const NONE: &str = "no agent worktrees";

/// The open window.
struct Open {
    view: ViewId,
    /// The worktree on each of its lines.
    ids: Vec<String>,
}

/// The window, when it is open.
#[derive(Clone, Default)]
pub struct WorktreesView {
    open: Arc<Mutex<Option<Open>>>,
}

/// One line for each worktree: its id, its branch and whether an agent
/// works in it.
fn lines(worktrees: &[Item], running: &[Item]) -> Vec<Vec<Span>> {
    let longest = worktrees.iter().map(|w| w.name.chars().count()).max();
    let width = longest.unwrap_or(0) + GAP;
    let line = |worktree: &Item| {
        let mut line = vec![
            span(format!("{:width$}", worktree.name), Style::Normal),
            span(&*worktree.desc, Style::Muted),
        ];
        if let Some(agent) = running.iter().find(|r| r.name == worktree.name) {
            line.push(span(format!("  {}", agent.desc), Style::Info));
        }
        line
    };
    worktrees.iter().map(line).collect()
}

/// The project's worktrees and running agents. Blocks on the daemon.
fn fetch(root: PathBuf, socket: Daemon) -> Result<(Vec<Item>, Vec<Item>), String> {
    let client = DaemonClient::new(socket);
    let call =
        |method: &str, params: &Value| client.call(method, params).map_err(|err| err.to_string());
    let worktrees = call("worktree/list", &json!({ "repoPath": root }))?;
    let running = call("agent/list", &Value::Null)?;
    let root = root.canonicalize().unwrap_or(root);
    Ok((worktree_items(&worktrees), running_items(&running, &root)))
}

impl WorktreesView {
    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the window on the worktrees of `root`.
    pub async fn show(&self, host: &Host, root: PathBuf, socket: Daemon) {
        let fetched = tokio::task::spawn_blocking(move || fetch(root, socket)).await;
        let (worktrees, running) = match fetched.unwrap_or_else(|err| Err(err.to_string())) {
            Ok((worktrees, _)) if worktrees.is_empty() => {
                return crate::plugin::show(host, true, Level::Info, NONE.to_owned()).await;
            }
            Ok(lists) => lists,
            Err(problem) => return crate::plugin::show(host, true, Level::Warn, problem).await,
        };
        let view = View {
            copy: None,
            kind: ViewKind::Float,
            title: Some("Worktrees".to_owned()),
            width: Some(WIDTH),
            height: Some(HEIGHT),
            list: true,
            cursor: None,
            selectable: None,
            field: None,
            lines: lines(&worktrees, &running),
            keys: vec![view_key(OPEN_KEY, OPEN, "open")],
        };
        match host.request::<_, ViewRef>(methods::UI_OPEN, &view).await {
            Ok(ViewRef { view }) => {
                let ids = worktrees.into_iter().map(|w| w.name).collect();
                *self.lock() = Some(Open { view, ids });
            }
            Err(err) => crate::plugin::show(host, true, Level::Error, err.message).await,
        }
    }

    /// Takes a `ui/key`: closes the window and returns the worktree to open.
    pub fn key(&self, host: &Host, params: Value) -> Option<String> {
        let UiKeyParams { view, action, line } = serde_json::from_value(params).ok()?;
        let mut open = self.lock();
        let shown = open.as_ref().filter(|o| o.view == view && action == OPEN)?;
        let id = shown.ids.get(line?)?.clone();
        *open = None;
        let host = host.clone();
        tokio::spawn(async move {
            let _ = host
                .request::<_, Value>(methods::UI_CLOSE, &ViewRef { view })
                .await;
        });
        Some(id)
    }

    /// Takes a `ui/closed`.
    pub fn closed(&self, params: Value) {
        if let Ok(ViewRef { view }) = serde_json::from_value(params) {
            self.lock().take_if(|o| o.view == view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_where_an_agent_works() {
        let item = |name: &str, desc: &str| Item {
            name: name.to_owned(),
            desc: desc.to_owned(),
        };
        let worktrees = [item("claude-1", "ruvi/agent/claude-1"), item("b-10", "b")];
        let lines = lines(&worktrees, &[item("b-10", "running on b")]);
        let text = |line: &[Span]| line.iter().map(|s| s.text.as_str()).collect::<String>();
        assert_eq!(text(&lines[0]), "claude-1  ruvi/agent/claude-1");
        assert_eq!(text(&lines[1]), "b-10      b  running on b");
    }
}
