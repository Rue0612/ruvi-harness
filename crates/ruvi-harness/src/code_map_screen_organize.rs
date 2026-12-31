//! Other folders for the parts on the code map: the daemon suggests them, the
//! map shows them, and the user keeps them or goes back.

use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{CodeMapScreen, Folders, Source, State, Suggested, call};
use crate::code_map_organize::{How, Taken};
use crate::models_view::ask;

/// Told when the way chosen changes nothing.
const SAME: &str = "The folders are like this already.";

/// What `code/organize` answers.
#[derive(Deserialize)]
struct Organized {
    folders: Folders,
    by: Option<String>,
}

impl CodeMapScreen {
    /// Takes a `ui/key`. `false` when it isn't of the window here.
    pub fn key(&self, host: &Host, params: &Value) -> bool {
        self.take(host, self.organize.key(host, params))
    }

    /// Takes the text of a window's field. `false` when it isn't of the
    /// window here.
    pub fn submitted(&self, host: &Host, params: &Value) -> bool {
        self.take(host, self.organize.submitted(host, params))
    }

    /// Takes a `ui/closed`. The agent that still works stops: the user wants
    /// nothing of it any more.
    pub fn view_closed(&self, params: &Value) {
        if !self.organize.closed(params) {
            return;
        }
        let source = self.lock().as_ref().map(|state| state.source.clone());
        let Some(source) = source else {
            return;
        };
        tokio::spawn(async move { stop(&source).await });
    }

    fn take(&self, host: &Host, taken: Taken) -> bool {
        match taken {
            Taken::No => false,
            Taken::Yes => true,
            Taken::Go(view, how) => {
                let (this, host) = (self.clone(), host.clone());
                tokio::spawn(async move { this.suggest(&host, view, &how).await });
                true
            }
        }
    }

    /// Asks for the folders that the user chose in window `view`, and shows
    /// them. Nothing is kept yet.
    async fn suggest(&self, host: &Host, view: u64, how: &How) {
        let about = self.lock().as_ref().and_then(|state| {
            let program = state.code.programs.get(state.program)?;
            Some((state.source.clone(), state.flow, program.dir.clone()))
        });
        let Some((source, flow, dir)) = about else {
            // The map closed while the window opened.
            self.organize.done(host, view).await;
            return;
        };
        let (way, words) = how.wire();
        let params = json!({
            "repoPath": source.root, "dir": dir, "how": way, "words": words,
        });
        let answer = ask(&source.socket, "code/organize", params).await;
        let organized = answer.and_then(|answer| {
            serde_json::from_value::<Organized>(answer).map_err(|err| err.to_string())
        });
        let organized = match organized {
            Ok(organized) => organized,
            Err(problem) => return self.organize.failed(host, view, problem),
        };
        let is_same = self.lock().as_ref().is_some_and(|state| {
            let program = state.code.programs.get(state.program);
            program.is_some_and(|program| same(&program.folders, &organized.folders))
        });
        if is_same {
            return self.organize.failed(host, view, SAME.to_owned());
        }
        if !self.organize.done(host, view).await {
            return;
        }
        let map = {
            let mut open = self.lock();
            let state = open.as_mut().filter(|state| state.flow == flow);
            state.and_then(|state| state.show_suggested(&dir, organized))
        };
        if let Some(map) = map {
            let _turn = self.turn.lock().await;
            let _ = call(host, methods::UI_FLOW_UPDATE, &map).await;
        }
    }

    /// Has the daemon keep the folders on the map, and draws it without the
    /// question.
    pub(super) async fn keep(&self, host: &Host, params: Value) -> Result<(), String> {
        let socket = self
            .lock()
            .as_ref()
            .map(|state| state.source.socket.clone());
        let Some(socket) = socket else {
            return Ok(());
        };
        ask(&socket, "code/keep_folders", params).await?;
        let map = self.lock().as_mut().map(|state| {
            state.suggested = None;
            state.anew()
        });
        match map {
            Some(map) => call(host, methods::UI_FLOW_UPDATE, &map).await,
            None => Ok(()),
        }
    }
}

/// Ends what the daemon organizes now.
pub(super) async fn stop(source: &Source) {
    let params = json!({ "repoPath": source.root });
    // One that ended meanwhile has nothing to stop.
    let _ = ask(&source.socket, "code/organize_stop", params).await;
}

impl State {
    /// The map with the folders of `organized`, when it still shows the
    /// program in `dir`.
    fn show_suggested(&mut self, dir: &str, organized: Organized) -> Option<Value> {
        let program = self.code.programs.get_mut(self.program)?;
        if program.dir != dir {
            return None;
        }
        let shown = std::mem::replace(&mut program.folders, organized.folders);
        // A second suggestion goes back to the user's folders too.
        let before = self.suggested.take().map_or(shown, |last| last.before);
        self.suggested = Some(Suggested {
            by: organized.by,
            before,
        });
        Some(self.anew())
    }
}

/// Whether the parts are in the same folders, with the same names.
fn same(one: &Folders, other: &Folders) -> bool {
    let sorted = |folders: &Folders| {
        let folders = folders.iter().map(|(name, parts)| {
            let mut parts = parts.clone();
            parts.sort();
            (name.clone(), parts)
        });
        folders.collect::<Folders>()
    };
    sorted(one) == sorted(other)
}
