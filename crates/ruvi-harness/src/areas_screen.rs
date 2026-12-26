//! The screen where the user names, joins, splits and confirms the teams of
//! a project (harness decision `0044`): a map of cards that Ruvi draws, and
//! a window with what is in a team.
//!
//! The harness suggests the first teams from the code. Nothing counts before
//! the user's yes: until then the teams are only in this plugin. The daemon
//! checks every change, so a name or path it refuses never shows.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{
    Level, UiConfirmResult, UiKeyParams, UiUpdateParams, ViewId, ViewRef, methods,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::count;
use crate::areas_cards::{
    ACCEPT, ADD, CANCEL, JOIN, NEW, OPEN, PICK, Picking, REMOVE, RENAME, SUGGEST, UNDO, node_of,
    team_of,
};
use crate::areas_draft::Draft;
use crate::areas_state::{Areas, Problem, Source, State, USE, question, start, suggested};
use crate::areas_window::{self as window, MARK, SEND, SPLIT, TAKE_OUT, Window};
use crate::plugin::show;

/// The tab's title.
const TITLE: &str = "Harness teams";
#[derive(Deserialize)]
struct FlowRef {
    flow: u64,
}

/// What the user did.
enum Did {
    Card {
        node: String,
        action: String,
        text: String,
    },
    Window {
        action: String,
        line: usize,
    },
}

/// The screen: one at a time. Closing it keeps what the user changed until
/// Ruvi closes.
#[derive(Clone, Default)]
pub struct AreasScreen {
    state: Arc<Mutex<Option<State>>>,
    /// One key at a time, in the order they came.
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl AreasScreen {
    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads or changes the state, when there is one.
    fn with<T>(&self, change: impl FnOnce(&mut State) -> T) -> Option<T> {
        self.lock().as_mut().map(change)
    }

    /// Opens the screen, or goes to the open one.
    pub async fn open(&self, host: &Host, source: Source, from_map: bool) {
        let _turn = self.turn.lock().await;
        if let Some(flow) = self.with(|state| state.flow).flatten() {
            let focus = json!({ "flow": flow });
            let went = host.request::<_, Value>(methods::UI_FLOW_FOCUS, &focus);
            if went.await.is_ok() {
                let goals = source.goals().await;
                let news = self.with(|state| {
                    state.from_map = from_map;
                    let news = state.goals != goals;
                    state.goals = goals;
                    news
                });
                if news == Some(true) {
                    self.draw(host, None).await;
                }
                return;
            }
        }
        let daemon = source.clone();
        // What the user changed before closing it is still there.
        let kept = |state: &mut State| state.source.root == source.root && state.draft.is_changed();
        if !self.with(kept).unwrap_or(false) {
            match start(host, source).await {
                Ok(state) => *self.lock() = Some(state),
                Err(problem) => return show(host, true, Level::Warn, problem.text()).await,
            }
        }
        let goals = daemon.goals().await;
        let map = self.with(|state| {
            state.goals = goals;
            state.from_map = from_map;
            let mut map = state.map();
            map["title"] = json!(TITLE);
            map["layout"] = json!("around");
            map["mode"] = json!("map");
            // With the map behind it, `-` closes the screen too. An older
            // Ruvi ignores this, and `q` still closes.
            map["back"] = json!(from_map);
            map["active"] = json!(state.draft.teams.first().map(|team| node_of(team.card)));
            map
        });
        match host
            .request::<_, FlowRef>(methods::UI_FLOW_OPEN, &map)
            .await
        {
            Ok(FlowRef { flow }) => {
                self.with(|state| state.flow = Some(flow));
            }
            Err(err) => {
                let message = format!("cannot open the teams: {}", err.message);
                show(host, true, Level::Error, message).await;
            }
        }
    }

    /// Takes a `ui/flow/action`. Returns whether it is this screen's.
    pub fn action(&self, host: &Host, params: &Value) -> bool {
        let flow = self.with(|state| state.flow).flatten();
        if flow.is_none() || params["flow"].as_u64() != flow {
            return false;
        }
        let text = |field: &str| params[field].as_str().unwrap_or_default().to_owned();
        self.take(
            host,
            Did::Card {
                node: text("node"),
                action: text("action"),
                text: text("text"),
            },
        );
        true
    }

    /// Takes a `ui/key`. Returns whether it is of this screen's window.
    pub fn key(&self, host: &Host, params: &Value) -> bool {
        let Ok(UiKeyParams {
            view: ViewId(view),
            action,
            line,
        }) = UiKeyParams::deserialize(params)
        else {
            return false;
        };
        let open = self.with(|state| state.window.as_ref().map(|window| window.view));
        if open.flatten() != Some(view) {
            return false;
        }
        if let Some(line) = line {
            self.take(host, Did::Window { action, line });
        }
        true
    }

    fn take(&self, host: &Host, did: Did) {
        let (screen, host) = (self.clone(), host.clone());
        tokio::spawn(async move {
            let _turn = screen.turn.lock().await;
            match did {
                Did::Card { node, action, text } => {
                    screen.card(&host, &node, &action, &text).await;
                }
                Did::Window { action, line } => screen.inside(&host, &action, line).await,
            }
        });
    }

    /// Takes a `ui/flow/closed`. Returns whether to go back to the map.
    pub fn flow_closed(&self, params: &Value) -> bool {
        let closed = self.with(|state| {
            let ours = state.flow.is_some() && params["flow"].as_u64() == state.flow;
            if ours {
                state.flow = None;
                state.picking = None;
            }
            ours && state.from_map
        });
        closed.unwrap_or(false)
    }

    /// Takes a `ui/closed`.
    pub fn view_closed(&self, params: &Value) {
        self.with(|state| {
            let closed = |window: &mut Window| params["view"].as_u64() == Some(window.view);
            state.window.take_if(closed);
        });
    }

    /// Does what the user chose on a card.
    async fn card(&self, host: &Host, node: &str, action: &str, text: &str) {
        let team = team_of(node);
        match (action, team) {
            (ACCEPT, _) => self.accept(host).await,
            (SUGGEST, _) => self.suggest(host).await,
            (CANCEL, _) => {
                self.with(|state| state.picking = None);
                self.draw(host, None).await;
            }
            (UNDO, _) => {
                self.change(host, |draft| {
                    draft.undo();
                    (None, "undone".to_owned())
                })
                .await;
            }
            (NEW, _) => {
                let created = |draft: &mut Draft| {
                    let card = draft.create(text);
                    (Some(card), format!("new team {}", text.trim()))
                };
                self.change(host, created).await;
            }
            (OPEN, Some(team)) => self.look_in(host, team).await,
            (JOIN, Some(from)) => self.pick(host, Picking { from, paths: None }).await,
            (PICK, Some(into)) => self.picked(host, into).await,
            (RENAME, Some(team)) => {
                let renamed = |draft: &mut Draft| {
                    draft.rename(team, text);
                    (None, "renamed".to_owned())
                };
                self.change(host, renamed).await;
            }
            (ADD, Some(team)) => {
                let added = |draft: &mut Draft| {
                    draft.add_path(team, text);
                    (None, format!("added {}", text.trim()))
                };
                self.change(host, added).await;
            }
            (REMOVE, Some(team)) => {
                let removed = |draft: &mut Draft| {
                    let name = name_of(draft, team);
                    draft.remove(team);
                    (None, format!("removed {name}"))
                };
                self.change(host, removed).await;
            }
            _ => {}
        }
    }

    /// Does what the user chose in the window of a team.
    async fn inside(&self, host: &Host, action: &str, line: usize) {
        let chosen = self.with(|state| {
            let window = state.window.as_mut()?;
            if action == MARK {
                window.mark(line);
            }
            Some((window.team, window.chosen(line)))
        });
        let Some((team, paths)) = chosen.flatten() else {
            return;
        };
        match action {
            MARK => self.draw_window(host).await,
            _ if paths.is_empty() => {}
            SPLIT => {
                self.close_window(host).await;
                let split = |draft: &mut Draft| {
                    let card = draft.split(team, &paths);
                    let into = name_of(draft, card);
                    let what = count(paths.len(), "path");
                    (Some(card), format!("{what} in the new team {into}"))
                };
                self.change(host, split).await;
            }
            SEND => {
                self.close_window(host).await;
                let paths = Some(paths);
                self.pick(host, Picking { from: team, paths }).await;
            }
            TAKE_OUT => {
                let out = |draft: &mut Draft| {
                    draft.take_out(team, &paths);
                    let what = count(paths.len(), "path");
                    (None, format!("{what} in no team"))
                };
                self.change(host, out).await;
                self.with(|state| {
                    if let Some(window) = &mut state.window {
                        window.marked.clear();
                    }
                });
                self.draw_window(host).await;
            }
            _ => {}
        }
    }

    /// Changes the teams, unless the daemon refuses them. `change` returns
    /// the team to go to, if any, and what to say.
    async fn change(&self, host: &Host, change: impl FnOnce(&mut Draft) -> (Option<u64>, String)) {
        let Some((source, mut draft)) = self.with(|s| (s.source.clone(), s.draft.clone())) else {
            return;
        };
        let (go_to, note) = change(&mut draft);
        let counts = match source.ask("team/count_files", Some(draft.wanted())).await {
            Ok(counts) => Some(counts),
            Err(Problem::Refused(why)) => return show(host, true, Level::Warn, why).await,
            // The teams may still be right: the yes is checked again.
            Err(Problem::Other(_)) => None,
        };
        self.with(|state| {
            state.draft = draft;
            state.counts = counts;
            state.note = Some(note);
        });
        self.draw(host, go_to).await;
    }

    /// Asks which team, on the map.
    async fn pick(&self, host: &Host, picking: Picking) {
        self.with(|state| state.picking = Some(picking));
        self.draw(host, None).await;
    }

    /// The user chose the team `into`.
    async fn picked(&self, host: &Host, into: u64) {
        let Some(Picking { from, paths }) = self.with(|state| state.picking.take()).flatten()
        else {
            return;
        };
        let moved = |draft: &mut Draft| {
            let (old, new) = (name_of(draft, from), name_of(draft, into));
            let note = if let Some(paths) = paths {
                draft.send(from, &paths, into);
                format!("{} now in {new}", count(paths.len(), "path"))
            } else {
                draft.join(from, into);
                format!("{old} is now in {new}")
            };
            (Some(into), note)
        };
        self.change(host, moved).await;
    }

    /// Shows the harness's suggestion in the place of the teams.
    async fn suggest(&self, host: &Host) {
        let Some(source) = self.with(|state| state.source.clone()) else {
            return;
        };
        match suggested(host, &source).await {
            Ok(areas) => {
                let replaced = |draft: &mut Draft| {
                    draft.replace(areas);
                    (None, "suggested again".to_owned())
                };
                self.change(host, replaced).await;
            }
            Err(problem) => show(host, true, Level::Warn, problem.text()).await,
        }
    }

    /// Asks for the user's yes, and only then tells the daemon.
    async fn accept(&self, host: &Host) {
        let Some((source, question, wanted)) = self.with(|state| {
            let changed = state.draft.is_changed();
            let question = changed.then(|| question(state));
            (state.source.clone(), question, state.draft.wanted())
        }) else {
            return;
        };
        let Some(question) = question else {
            let same = "these teams are already in use".to_owned();
            return show(host, true, Level::Info, same).await;
        };
        let answer = host.request::<_, UiConfirmResult>(methods::UI_CONFIRM, &question);
        let yes = match answer.await {
            Ok(answer) => answer.choice.as_deref() == Some(USE),
            Err(err) => return show(host, true, Level::Error, err.message).await,
        };
        if !yes {
            return;
        }
        match source.ask("team/set_areas", Some(wanted)).await {
            Ok(Areas { areas }) => {
                let note = format!("{} in use", count(areas.len(), "team"));
                self.with(|state| {
                    state.draft.confirm(areas);
                    state.note = Some(note);
                });
                self.draw(host, None).await;
            }
            Err(problem) => show(host, true, Level::Warn, problem.text()).await,
        }
    }

    /// Sends the map as it is now, and goes to team `go_to`.
    async fn draw(&self, host: &Host, go_to: Option<u64>) {
        let update = self.with(|state| {
            let mut map = state.map();
            map["flow"] = json!(state.flow?);
            Some(map)
        });
        let Some(update) = update.flatten() else {
            return;
        };
        let focus = go_to.map(|team| json!({ "flow": update["flow"], "node": node_of(team) }));
        let sent = host.request::<_, Value>(methods::UI_FLOW_UPDATE, &update);
        if let Err(err) = sent.await {
            let message = format!("cannot show the teams: {}", err.message);
            return show(host, true, Level::Error, message).await;
        }
        if let Some(focus) = focus {
            // Gone already when the user closed the map meanwhile.
            let _ = host
                .request::<_, Value>(methods::UI_FLOW_FOCUS, &focus)
                .await;
        }
    }

    /// Opens the window of `team`.
    async fn look_in(&self, host: &Host, team: u64) {
        let marked = BTreeSet::new();
        let listed =
            self.with(|s| window::list(&s.draft, s.counts.as_ref(), team, &marked, &s.source.keys));
        let Some((list, lines)) = listed.flatten() else {
            return;
        };
        if lines.is_empty() {
            let empty = "this team has no folder yet: add one on its card".to_owned();
            return show(host, true, Level::Info, empty).await;
        }
        match host.request::<_, ViewRef>(methods::UI_OPEN, &list).await {
            Ok(ViewRef { view: ViewId(view) }) => {
                self.with(|state| {
                    state.window = Some(Window {
                        view,
                        team,
                        marked,
                        lines,
                    });
                });
            }
            Err(err) => show(host, true, Level::Error, err.message).await,
        }
    }

    /// Shows the window as it is now, or closes it when its team is empty.
    async fn draw_window(&self, host: &Host) {
        let update = self.with(|state| {
            let window = state.window.as_mut()?;
            let counts = state.counts.as_ref();
            let (team, marked) = (window.team, &window.marked);
            let (list, lines) =
                window::list(&state.draft, counts, team, marked, &state.source.keys)?;
            let view = window.view;
            window.lines = lines;
            (!window.lines.is_empty()).then_some(UiUpdateParams {
                view: ViewId(view),
                content: list,
            })
        });
        let Some(update) = update.flatten() else {
            return self.close_window(host).await;
        };
        let _ = host.request::<_, Value>(methods::UI_UPDATE, &update).await;
    }

    async fn close_window(&self, host: &Host) {
        if let Some(window) = self.with(|state| state.window.take()).flatten() {
            let view = ViewRef {
                view: ViewId(window.view),
            };
            let _ = host.request::<_, Value>(methods::UI_CLOSE, &view).await;
        }
    }
}

fn name_of(draft: &Draft, team: u64) -> String {
    draft
        .team(team)
        .map(|team| team.name.clone())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "areas_screen_tests.rs"]
mod tests;
