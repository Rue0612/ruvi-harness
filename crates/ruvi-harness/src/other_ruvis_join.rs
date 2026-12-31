//! What the other Ruvis say, on this one's map and in its pending list, and
//! what this one says to them (harness decisions `0085` and `0143`). An agent of another
//! project is only shown here: what one does with it happens in its Ruvi.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use ruvi_plugin_sdk::protocol::UiPendingItem;

use crate::agents_map_cards::{OnMap, Running, SEPARATOR, State, project_name};
use crate::chat::one_line;
use crate::other_ruvis_said::{Goal, GoalIs, Kind, MOST_THINGS, Said, Team, There, Waits};
use crate::outcome;
use crate::team_list::{self, GoalState, Task, Teams};

/// What the other Ruvis say, by project.
pub type Others = BTreeMap<PathBuf, There>;

/// Something in the project of another Ruvi.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    project: PathBuf,
    agent: Option<String>,
    waits: bool,
}

impl Elsewhere {
    /// Where `agent` is, when that isn't this Ruvi.
    pub fn of(agent: &OnMap) -> Option<Self> {
        agent.elsewhere.then(|| Self {
            project: agent.repo_root.clone(),
            agent: Some(agent.id.clone()),
            waits: agent.waits(),
        })
    }

    /// The project, and its agent if it is about one.
    pub fn card(&self) -> (&Path, Option<&str>) {
        (&self.project, self.agent.as_deref())
    }
}

impl fmt::Display for Elsewhere {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let who = self.agent.as_deref().unwrap_or("This");
        let project = project_name(&self.project);
        if self.waits {
            write!(f, "{who} waits in the Ruvi of `{project}`: answer it there")
        } else {
            write!(
                f,
                "{who} is in the Ruvi of `{project}`: open its chat there"
            )
        }
    }
}

/// Puts what the other Ruvis say in `running`. Only a project's own Ruvi
/// speaks for it.
pub fn join(running: &mut Running, others: Others) {
    let theirs = |root: &PathBuf| others.contains_key(root);
    running.agents.retain(|agent| !theirs(&agent.repo_root));
    running.teams.goals.retain(|goal| !theirs(&goal.repo_root));
    running.teams.areas.retain(|area| !theirs(&area.repo_root));
    for (project, there) in others {
        let agents = there.agents.into_iter();
        let agents = agents.map(|agent| OnMap::elsewhere(&project, agent));
        running.agents.extend(agents);
        running.elsewhere.insert(project);
    }
}

/// What waits in the other Ruvis, as lines of the pending list.
pub fn pending(others: &Others) -> Vec<(UiPendingItem, Elsewhere)> {
    let mut ids = HashSet::new();
    let mut list = Vec::new();
    for (project, there) in others {
        for waits in &there.pending {
            let mut hasher = DefaultHasher::new();
            (project, waits).hash(&mut hasher);
            // No id of a goal or a plan is like this.
            let id = format!("in another Ruvi {:016x}", hasher.finish());
            if !ids.insert(id.clone()) {
                continue;
            }
            let mut place = project_name(project);
            if !waits.place.is_empty() {
                place = format!("{place}{SEPARATOR}{}", waits.place);
            }
            let item = UiPendingItem {
                id,
                kind: waits.kind.name().to_owned(),
                text: one_line(&waits.text),
                place: one_line(&place),
            };
            let on = Elsewhere {
                project: project.clone(),
                agent: waits.agent.clone(),
                waits: true,
            };
            list.push((item, on));
        }
    }
    list
}

/// The teams and the goals of the project `own`.
fn teams_of(own: &Path, teams: &Teams) -> (Vec<Team>, Vec<Goal>) {
    let areas = teams.areas.iter().filter(|area| area.repo_root == own);
    let areas = areas.map(|area| Team {
        id: area.id.clone(),
        name: area.name.clone(),
    });
    let mut goals: Vec<_> = teams.goals.iter().filter(|g| g.repo_root == own).collect();
    // The finished ones go first when there are too many.
    let mut too_many = goals.len().saturating_sub(MOST_THINGS);
    goals.retain(|goal| {
        let goes = too_many > 0 && goal.is_over();
        too_many -= usize::from(goes);
        !goes
    });
    (areas.collect(), goals.into_iter().map(said_goal).collect())
}

fn said_goal(goal: &team_list::Goal) -> Goal {
    let next = goal.tasks.iter().filter(|task| task.is_next());
    let state = match goal.state {
        GoalState::Draft => GoalIs::Draft,
        // As its card says of one that only a newer daemon knows.
        GoalState::Waiting | GoalState::Other => GoalIs::Waiting,
        GoalState::Running => GoalIs::Running,
        GoalState::Paused => GoalIs::Paused,
        GoalState::Stopped => GoalIs::Stopped,
        GoalState::Done => GoalIs::Done,
    };
    Goal {
        id: goal.id.clone(),
        name: goal.name.clone(),
        state,
        done: goal.done,
        next: next.count(),
        total: goal.total(),
        teams: goal.areas.iter().map(|area| area.id.clone()).collect(),
    }
}

/// The goal in the project `own` that `agent` works on, and its team there
/// when that is known.
fn work_of(own: &Path, teams: &Teams, agent: &str) -> (Option<String>, Option<String>) {
    let does = |task: &&Task| task.agent.as_deref() == Some(agent);
    let mut goals = teams.goals.iter().filter(|goal| goal.repo_root == own);
    let found = goals.find_map(|goal| Some((goal, goal.tasks.iter().find(does)?)));
    let Some((goal, task)) = found else {
        return (None, None);
    };
    let only = goal.areas.first().filter(|_| goal.areas.len() == 1);
    let team = task.area.clone().or_else(|| Some(only?.id.clone()));
    (Some(goal.id.clone()), team)
}

/// What this Ruvi says about its project `own`: its teams and goals, the
/// agents there, what they need in its chats, and what its teams want.
pub fn said(
    own: Option<&Path>,
    agents: &[OnMap],
    teams: &Teams,
    needs: &HashMap<outcome::Agent, String>,
    mut pending: Vec<Waits>,
) -> Said {
    let Some(root) = own else {
        return Said::new(None, There::default());
    };
    let owed = |agent: &OnMap| needs.get(&(agent.repo_root.clone(), agent.id.clone()));
    let here = agents.iter().filter(|a| a.repo_root == root);
    // Those that wait first, when there are too many.
    let (mut chosen, others): (Vec<_>, Vec<_>) =
        here.partition(|agent| agent.waits() || owed(agent).is_some());
    chosen.extend(others);
    chosen.truncate(MOST_THINGS);
    let listed: HashSet<String> = pending.iter().filter_map(|w| w.agent.clone()).collect();
    let mut all = Vec::new();
    for agent in chosen {
        let owed = owed(agent);
        let mut said = agent.said();
        (said.goal, said.team) = work_of(root, teams, &said.id);
        let kind = if said.state == State::Waiting {
            Some(Kind::Permission)
        } else if owed.is_some() {
            (said.state, said.now) = (State::Waiting, owed.cloned());
            Some(Kind::Review)
        } else {
            None
        };
        if let Some(kind) = kind.filter(|_| !listed.contains(&said.id)) {
            pending.push(Waits {
                kind,
                text: said.now.clone().unwrap_or_default(),
                place: said.id.clone(),
                agent: Some(said.id.clone()),
                goal: None,
            });
        }
        all.push(said);
    }
    for waits in pending.iter_mut().filter(|waits| waits.goal.is_none()) {
        let agent = waits.agent.as_deref();
        waits.goal = agent.and_then(|agent| work_of(root, teams, agent).0);
    }
    let (teams, goals) = teams_of(root, teams);
    let what = There {
        teams,
        goals,
        agents: all,
        pending,
    };
    Said::new(own, what)
}

#[cfg(test)]
#[path = "other_ruvis_join_tests.rs"]
mod tests;
