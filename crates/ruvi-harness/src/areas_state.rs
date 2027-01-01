//! What the screen of a project's teams holds, and what it asks the daemon
//! and the user (harness decision `0044`).

use crate::daemon::Daemon;
use std::collections::BTreeMap;
use std::path::PathBuf;

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::client::ClientError;

use crate::daemon::DaemonClient;
use ruvi_harnessd::config::TeamKeys;
use ruvi_plugin_sdk::protocol::{
    ConfirmChoice, ConfirmKind, INVALID_PARAMS, Level, UiConfirmParams,
};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::agents_map_cards::count;
use crate::areas_cards::{Counts, Picking, Shown};
use crate::areas_draft::{Draft, Told};
use crate::areas_window::Window;
use crate::home_facts::told;
use crate::other_ruvis::OtherRuvis;
use crate::other_ruvis_join::Others;
use crate::plugin::show;
use crate::team_list::Teams;

/// Told while the daemon reads the code, which takes longer the first time.
pub const READING: &str = "reading the code to suggest teams…";
/// Told when the code suggests nothing.
const NO_SUGGESTION: &str = "the code suggests no team: only Rust is read. Write your own";
/// Choices of the last question.
pub const NOT_YET: &str = "not-yet";
pub const USE: &str = "use";

/// Whose teams the screen shows.
#[derive(Clone, Debug)]
pub struct Source {
    /// The project.
    pub root: PathBuf,
    /// `daemon.sock`.
    pub socket: Daemon,
    pub keys: TeamKeys,
    /// What the other open Ruvis say.
    pub others: OtherRuvis,
}

impl Source {
    /// The project's name.
    pub fn project(&self) -> String {
        let name = self.root.file_name().unwrap_or(self.root.as_os_str());
        name.to_string_lossy().into_owned()
    }

    /// The path as the other Ruvis and the daemon know it.
    fn known_root(&self) -> PathBuf {
        let root = self.root.canonicalize();
        root.unwrap_or_else(|_| self.root.clone())
    }

    /// The projects that are open in other Ruvis.
    pub fn other_projects(&self) -> Others {
        self.others.projects(Some(&self.known_root()))
    }

    /// Calls `method` about the project, with its `areas` if any, off the
    /// message loop.
    pub async fn ask<T: DeserializeOwned>(
        &self,
        method: &'static str,
        areas: Option<Value>,
    ) -> Result<T, Problem> {
        let client = DaemonClient::new(&self.socket);
        let mut params = json!({ "repoPath": self.root });
        if let Some(areas) = areas {
            params["areas"] = areas;
        }
        let called = tokio::task::spawn_blocking(move || client.call(method, &params)).await;
        let answer = called.map_err(|err| Problem::Other(err.to_string()))?;
        let answer = answer.map_err(|err| match err {
            ClientError::DaemonError { code, message } if code == INVALID_PARAMS => {
                Problem::Refused(message)
            }
            err => Problem::Other(told(&err)),
        })?;
        serde_json::from_value(answer).map_err(|err| Problem::Other(err.to_string()))
    }
}

/// How many goals each team of a project has, by the team's id.
pub type Goals = BTreeMap<String, usize>;

impl Source {
    /// The goals of the teams now, those the user did not read included.
    pub async fn goals(&self) -> Option<Goals> {
        let client = DaemonClient::new(&self.socket);
        let listed = tokio::task::spawn_blocking(move || client.call("agent/list", &Value::Null));
        let listed = listed.await.ok()?.ok()?;
        let teams: Teams = serde_json::from_value(listed).ok()?;
        let root = self.known_root();
        let mut goals = Goals::new();
        let ours = teams.goals.iter().filter(|goal| goal.repo_root == root);
        for area in ours.flat_map(|goal| &goal.areas) {
            *goals.entry(area.id.clone()).or_default() += 1;
        }
        Some(goals)
    }
}

/// Why the daemon didn't answer.
#[derive(Debug)]
pub enum Problem {
    /// The teams can't be like that.
    Refused(String),
    Other(String),
}

impl Problem {
    pub fn text(self) -> String {
        match self {
            Self::Refused(why) | Self::Other(why) => why,
        }
    }
}

/// The answer of `team/areas`, `team/suggest_areas` and `team/set_areas`.
#[derive(Deserialize)]
pub struct Areas {
    pub areas: Vec<Told>,
}

/// The teams on the screen, open or closed.
pub struct State {
    pub source: Source,
    /// The map, while it is open.
    pub flow: Option<u64>,
    pub draft: Draft,
    /// `None` when the daemon can't count, such as before the first commit.
    pub counts: Option<Counts>,
    pub picking: Option<Picking>,
    pub window: Option<Window>,
    pub note: Option<String>,
    /// The goals of each team, by its id. `None` when the daemon can't say.
    pub goals: Option<Goals>,
    /// Whether closing the screen goes back to the map.
    pub from_map: bool,
}

impl State {
    pub fn map(&self) -> Value {
        let shown = Shown {
            project: &self.source.project(),
            draft: &self.draft,
            counts: self.counts.as_ref(),
            picking: self.picking.as_ref(),
            note: self.note.as_deref(),
            goals: self.goals.as_ref(),
            keys: &self.source.keys,
        };
        shown.map()
    }
}

/// The teams the code suggests.
pub async fn suggested(host: &Host, source: &Source) -> Result<Vec<Told>, Problem> {
    show(host, true, Level::Info, READING.to_owned()).await;
    let Areas { areas } = source.ask("team/suggest_areas", None).await?;
    // Takes the place of the first message.
    let found = match areas.len() {
        0 => NO_SUGGESTION.to_owned(),
        teams => format!("{} suggested", count(teams, "team")),
    };
    show(host, true, Level::Info, found).await;
    Ok(areas)
}

/// The teams the user confirmed, or else those the code suggests.
pub async fn start(host: &Host, source: Source) -> Result<State, Problem> {
    let Areas { areas } = source.ask("team/areas", None).await?;
    let mut draft = Draft::new(areas);
    if draft.teams.is_empty() {
        match suggested(host, &source).await {
            Ok(areas) if !areas.is_empty() => draft.replace(areas),
            Ok(_) => {}
            // The user can still write teams.
            Err(problem) => show(host, true, Level::Warn, problem.text()).await,
        }
    }
    let counts = source.ask("team/count_files", Some(draft.wanted())).await;
    let goals = source.goals().await;
    Ok(State {
        goals,
        from_map: false,
        source,
        flow: None,
        draft,
        counts: counts.ok(),
        picking: None,
        window: None,
        note: None,
    })
}

/// The question before the teams count.
pub fn question(state: &State) -> UiConfirmParams {
    let project = state.source.project();
    let teams = count(state.draft.teams.len(), "team");
    let mut lines = vec![
        "Your next goals can go into them.".to_owned(),
        "They stay on this computer, not in the repository, and you can change them at any time."
            .to_owned(),
    ];
    if let Some(counts) = state.counts.as_ref().filter(|counts| counts.none > 0) {
        let left = count(counts.none, "file");
        lines.push(format!("{left} in no team, which is fine."));
    }
    let choice = |id: &str, label: &str| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut: None,
    };
    UiConfirmParams {
        title: cut_chars(&format!("Use {teams} in {project}?"), TITLE_CHARS),
        message: lines.join("\n"),
        choices: vec![choice(NOT_YET, "Not yet"), choice(USE, "Use them")],
        kind: ConfirmKind::Plain,
        cancel_id: Some(NOT_YET.to_owned()),
        default_id: None,
        approve_id: Some(USE.to_owned()),
        chat: None,
    }
}

/// Longest title of a question, with room for Ruvi's own words before it.
const TITLE_CHARS: usize = 60;
