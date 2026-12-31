//! The screen with the parts of a project's code, opened on what changed
//! since the user last looked (harness decision `0115`).
//!
//! The daemon remembers the commit only once the map closes, so one that
//! closes by a crash shows the same changes again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_harnessd::config::KeysConfig;
use ruvi_plugin_sdk::protocol::{Level, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::code_map_cards::{BACK, Code, FILE, KEEP, NEXT, ORGANIZE, Shown, program_of};
use crate::code_map_organize::OrganizeWindow;
use crate::daemon::Daemon;
use crate::models_view::ask;
use crate::plugin::show;

#[path = "code_map_screen_organize.rs"]
mod organize;

/// The tab's title.
const TITLE: &str = "Code map";
/// Told while the daemon reads the code, which takes longer the first time.
const READING: &str = "reading the code for the map…";
/// Told when there is nothing to show.
const NO_PARTS: &str = "no code to show: only Rust in a `src` folder is read";

#[derive(Deserialize)]
struct FlowRef {
    flow: u64,
}

/// Whose code the screen shows.
#[derive(Clone)]
pub struct Source {
    pub root: PathBuf,
    /// `daemon.sock`.
    pub socket: Daemon,
    pub keys: KeysConfig,
}

/// What suggests folders without an agent.
const CODE: &str = "the code";

/// The parts in each folder, by its name.
type Folders = BTreeMap<String, Vec<String>>;

/// The map that is open.
struct State {
    source: Source,
    flow: u64,
    code: Code,
    program: usize,
    /// The folders of the program are not the user's yet.
    suggested: Option<Suggested>,
}

/// Where the folders on the map come from, until the user keeps them.
struct Suggested {
    /// The agent that chose them. The code did without one.
    by: Option<String>,
    /// The folders from before.
    before: Folders,
}

/// The project's name.
fn project_of(root: &Path) -> String {
    let name = root.file_name().unwrap_or(root.as_os_str());
    name.to_string_lossy().into_owned()
}

impl State {
    /// Does `then` with what the screen shows.
    fn shown<T>(&self, then: impl FnOnce(&Shown<'_>) -> T) -> T {
        then(&Shown {
            project: &project_of(&self.source.root),
            code: &self.code,
            program: self.program,
            suggested_by: self
                .suggested
                .as_ref()
                .map(|it| it.by.as_deref().unwrap_or(CODE)),
            keys: &self.source.keys,
        })
    }
}

/// What to do after an action.
enum Next {
    Draw(Value),
    Open(PathBuf),
    /// Asks how to organize the parts.
    Organize,
    /// Has the daemon keep the folders, and then draws the map.
    Keep(Value),
}

/// The screen: one at a time.
#[derive(Clone, Default)]
pub struct CodeMapScreen {
    state: Arc<Mutex<Option<State>>>,
    /// One at a time, in the order they came.
    turn: Arc<tokio::sync::Mutex<()>>,
    organize: OrganizeWindow,
}

impl CodeMapScreen {
    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the screen, or goes to the open one.
    pub async fn open(&self, host: &Host, source: Source) {
        let _turn = self.turn.lock().await;
        let open = self.lock().as_ref().map(|state| state.flow);
        if let Some(flow) = open {
            let focus = json!({ "flow": flow });
            let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, &focus);
            if went.await.is_ok() {
                return;
            }
        }
        show(host, true, Level::Info, READING.to_owned()).await;
        let params = json!({ "repoPath": source.root });
        let answer = ask(&source.socket, "code/map", params).await;
        let code = answer.and_then(|answer| {
            serde_json::from_value::<Code>(answer).map_err(|err| err.to_string())
        });
        let code = match code {
            Ok(code) => code,
            Err(problem) => return show(host, true, Level::Warn, problem).await,
        };
        let Some(program) = code.first() else {
            return show(host, true, Level::Info, NO_PARTS.to_owned()).await;
        };
        let mut state = State {
            source,
            flow: 0,
            code,
            program,
            suggested: None,
        };
        let map = state.shown(|shown| {
            let mut map = shown.map();
            map["title"] = json!(TITLE);
            map["layout"] = json!("modules");
            map["mode"] = json!("map");
            map
        });
        let opened = host.request::<_, FlowRef>(methods::UI_FLOW_OPEN, &map);
        match opened.await {
            Ok(FlowRef { flow }) => {
                state.flow = flow;
                *self.lock() = Some(state);
            }
            Err(err) => {
                let message = format!("cannot open the code map: {}", err.message);
                show(host, true, Level::Error, message).await;
            }
        }
    }

    /// Takes a `ui/flow/action`. Returns whether it is this screen's.
    pub fn action(&self, host: &Host, params: &Value) -> bool {
        let text = |field: &str| params[field].as_str().unwrap_or_default();
        let next = {
            let mut open = self.lock();
            let ours = |state: &&mut State| params["flow"].as_u64() == Some(state.flow);
            let Some(state) = open.as_mut().filter(ours) else {
                return false;
            };
            state.next(text("node"), text("action"))
        };
        let Some(next) = next else {
            return true;
        };
        let (this, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let _turn = this.turn.lock().await;
            let done = match next {
                Next::Draw(map) => call(&host, methods::UI_FLOW_UPDATE, &map).await,
                Next::Open(path) => {
                    let file = json!({ "path": path, "target": "current" });
                    call(&host, methods::EDITOR_OPEN, &file).await
                }
                Next::Organize => this.organize.open(&host).await,
                Next::Keep(params) => this.keep(&host, params).await,
            };
            if let Err(problem) = done {
                let problem = format!("cannot do that: {problem}");
                show(&host, true, Level::Error, problem).await;
            }
        });
        true
    }

    /// Takes a `ui/flow/closed`: the user saw the map, so the next one
    /// compares with it. Its window goes too, with the agent that works for
    /// it.
    pub fn flow_closed(&self, host: &Host, params: &Value) {
        let closed = {
            let mut open = self.lock();
            open.take_if(|state| params["flow"].as_u64() == Some(state.flow))
        };
        let Some(State { source, code, .. }) = closed else {
            return;
        };
        let works = self.organize.leave(host);
        let host = host.clone();
        tokio::spawn(async move {
            if works {
                organize::stop(&source).await;
            }
            let params = json!({ "repoPath": source.root, "commit": code.commit });
            if let Err(problem) = ask(&source.socket, "code/seen", params).await {
                show(&host, true, Level::Warn, problem).await;
            }
        });
    }
}

impl State {
    fn next(&mut self, node: &str, action: &str) -> Option<Next> {
        if action == FILE {
            let file = self.shown(|shown| shown.file_of(node).map(PathBuf::from))?;
            return Some(Next::Open(self.source.root.join(file)));
        }
        if action == ORGANIZE {
            return Some(Next::Organize);
        }
        if action == KEEP {
            self.suggested.as_ref()?;
            let program = self.code.programs.get(self.program)?;
            return Some(Next::Keep(json!({
                "repoPath": self.source.root,
                "dir": program.dir,
                "folders": program.folders,
            })));
        }
        let mut map = if action == NEXT {
            // Ruvi goes to the active card.
            json!({ "active": self.shown(|shown| shown.next_changed(node))? })
        } else if action == BACK {
            self.go_back();
            return Some(Next::Draw(self.anew()));
        } else {
            let program = program_of(action)?;
            if program >= self.code.programs.len() {
                return None;
            }
            self.go_back();
            self.program = program;
            return Some(Next::Draw(self.anew()));
        };
        map["flow"] = json!(self.flow);
        Some(Next::Draw(map))
    }

    /// The whole map, on its first card.
    fn anew(&self) -> Value {
        let mut map = self.shown(|shown| {
            let mut map = shown.map();
            map["active"] = map["nodes"][0]["id"].clone();
            map
        });
        map["flow"] = json!(self.flow);
        map
    }

    /// Takes the folders away that were only suggested.
    fn go_back(&mut self) {
        if let Some(Suggested { before, .. }) = self.suggested.take()
            && let Some(program) = self.code.programs.get_mut(self.program)
        {
            program.folders = before;
        }
    }
}

async fn call(host: &Host, method: &str, params: &Value) -> Result<(), String> {
    let called = host.request::<_, Value>(method, params).await;
    called.map(|_| ()).map_err(|err| err.message)
}

#[cfg(test)]
#[path = "code_map_screen_tests.rs"]
mod tests;
