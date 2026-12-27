//! What the teams want from the user, in Ruvi's pending list and in the
//! chats of their agents (harness decision `0049`). It follows the daemon
//! while Ruvi runs, with one call at a time that waits for a change.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruvi_plugin_sdk::protocol::{METHOD_NOT_FOUND, UiPendingItem, UiPendingParams, methods};
use serde_json::Value;

use crate::agent_list_watcher::AgentListWatcher;
use crate::ai_plan::AiPlan;
use crate::chat::{Chats, one_line, team_place};
use crate::outcome::Agent;
use crate::team_asks::listed;
use crate::team_list::{Goal, GoalState, OnTeam, Task, TaskState, Teams};
use ruvi_plugin_sdk::tokio::host::Host;

/// Most items Ruvi takes.
const MAX_ITEMS: usize = 200;

/// One thing of a team that waits for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waits {
    pub item: UiPendingItem,
    pub about: OnTeam,
    /// Of the call that waits for a yes.
    pub hash: Option<String>,
    /// The plan of an AI that ran out, when it is about that.
    pub plan: Option<AiPlan>,
}

#[derive(Default)]
struct State {
    teams: Teams,
    sent: Vec<UiPendingItem>,
    /// This Ruvi lists only what is in the chats.
    old_ruvi: bool,
}

/// What the teams want, as the daemon said last.
#[derive(Clone, Default)]
pub struct TeamWaits {
    state: Arc<Mutex<State>>,
    watcher: AgentListWatcher,
}

impl TeamWaits {
    /// Creates team waits sharing `watcher` with other plugin views.
    pub fn with_watcher(watcher: AgentListWatcher) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            watcher,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows what the teams of the project `root` want, until Ruvi closes.
    pub async fn follow(self, host: Host, chats: Chats, root: PathBuf, socket: PathBuf) {
        let root = root.canonicalize().unwrap_or(root);
        let mut heard = chats.news().listen();
        let mut sub = self.watcher.subscribe(socket);
        if let Some(Ok(now)) = sub.borrow_and_mark() {
            self.lock().teams = now.teams;
        }
        loop {
            self.show(&host, &chats, &root).await;
            tokio::select! {
                changed = sub.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if let Some(Ok(now)) = sub.latest() {
                        self.lock().teams = now.teams;
                    }
                }
                _ = heard.changed() => {}
            }
        }
    }

    async fn show(&self, host: &Host, chats: &Chats, root: &Path) {
        let teams = self.show_in_chats(host, chats);
        let items = list(&teams, root, chats);
        let items: Vec<UiPendingItem> = items.into_iter().map(|waits| waits.item).collect();
        let params = {
            let mut state = self.lock();
            if state.old_ruvi || state.sent == items {
                return;
            }
            let params = UiPendingParams {
                items: items.clone(),
            };
            state.sent = items;
            params
        };
        let sent = host.request::<_, Value>(methods::UI_PENDING, &params).await;
        if let Err(err) = sent {
            self.lock().old_ruvi = err.code == METHOD_NOT_FOUND;
            eprintln!("ruvi-harness: cannot list what waits: {}", err.message);
        }
    }

    /// The thing with `id` in the pending list, while it waits.
    pub fn find(&self, id: &str) -> Option<Waits> {
        let state = self.lock();
        let teams = &state.teams;
        let of_goals = teams.goals.iter().flat_map(|goal| of_goal(teams, goal));
        let of_plans = teams.plans.iter().filter_map(|plan| of_plan(teams, plan));
        of_plans.chain(of_goals).find(|waits| waits.item.id == id)
    }

    /// The names of the goals that stopped for `plan`, on one line.
    pub fn goals_of(&self, plan: &AiPlan) -> String {
        let state = self.lock();
        let goals = state.teams.goals.iter();
        let stopped = goals.filter(|goal| plan.goals.contains(&goal.id));
        let lines: Vec<String> = stopped.map(|goal| one_line(&goal.name)).collect();
        lines.join(" · ")
    }

    /// What the card of `agent` is about.
    pub fn about(&self, agent: &Agent) -> Option<OnTeam> {
        let state = self.lock();
        let (goal, task) = state.teams.task_of(agent)?;
        Some(OnTeam::of(goal, Some(task)))
    }

    /// Asks the daemon now, and shows what it says in the open chats.
    pub async fn refresh(&self, host: &Host, chats: &Chats, socket: &Path) {
        if let Ok(now) = self.watcher.snapshot(socket.to_path_buf()).await {
            self.lock().teams = now.teams;
        }
        self.show_in_chats(host, chats);
    }

    fn show_in_chats(&self, host: &Host, chats: &Chats) -> Teams {
        let teams = self.lock().teams.clone();
        chats.show_team(host, &teams);
        teams
    }
}

/// What the teams of `root` want and no open chat lists already.
fn list(teams: &Teams, root: &Path, chats: &Chats) -> Vec<Waits> {
    let open: HashSet<Agent> = chats.agents().into_iter().collect();
    let owed = chats.needs();
    let in_chat = |waits: &Waits| {
        let task = waits.about.task.as_ref();
        let Some(agent) = task.and_then(|task| task.agent.clone()) else {
            return false;
        };
        let agent = (waits.about.root.clone(), agent);
        if waits.hash.is_some() {
            open.contains(&agent)
        } else {
            open.contains(&agent) && owed.contains_key(&agent)
        }
    };
    let of_plans = teams.plans.iter().filter_map(|plan| of_plan(teams, plan));
    let goals = teams.goals.iter().filter(|goal| goal.repo_root == root);
    let of_goals = goals.flat_map(|goal| of_goal(teams, goal));
    // One plan stops teams of any project, and is asked about first.
    let all = of_plans.chain(of_goals);
    all.filter(|waits| !in_chat(waits))
        .take(MAX_ITEMS)
        .collect()
}

/// The question about `plan`, once for all the goals that stopped for it.
fn of_plan(teams: &Teams, plan: &AiPlan) -> Option<Waits> {
    if plan.answer.is_some() {
        return None;
    }
    let mut goals = teams.goals.iter();
    let first = goals.find(|goal| plan.goals.contains(&goal.id))?;
    let many = plan.goals.len();
    let what = if many == 1 {
        "goal waits"
    } else {
        "goals wait"
    };
    Some(Waits {
        item: UiPendingItem {
            id: one_line(&format!("plan of {}", plan.agent)),
            kind: "limit".to_owned(),
            text: one_line(&format!("{}: {many} {what}", plan.title())),
            place: String::new(),
        },
        about: OnTeam::of(first, None),
        hash: None,
        plan: Some(plan.clone()),
    })
}

fn of_goal(teams: &Teams, goal: &Goal) -> Vec<Waits> {
    let item =
        |id: String, kind: &'static str, text: String, place: Option<String>| UiPendingItem {
            id: one_line(&id),
            kind: kind.to_owned(),
            text: one_line(&text),
            place: one_line(&place.unwrap_or_default()),
        };
    if goal.state == GoalState::Draft {
        let tasks = goal.tasks.len();
        let what = if tasks == 1 { "task" } else { "tasks" };
        let text = format!("{}: {tasks} {what} to approve", goal.name);
        let team = teams.team_of(goal, None).map(str::to_owned);
        return vec![Waits {
            item: item(goal.id.clone(), "plan", text, team),
            about: OnTeam::of(goal, None),
            hash: None,
            plan: None,
        }];
    }
    let of_task = |task: &Task| of_task(teams, goal, task, &item);
    goal.tasks.iter().flat_map(of_task).collect()
}

fn of_task(
    teams: &Teams,
    goal: &Goal,
    task: &Task,
    item: &dyn Fn(String, &'static str, String, Option<String>) -> UiPendingItem,
) -> Vec<Waits> {
    let team = teams.team_of(goal, Some(task));
    let its = |agent: Option<&String>| match agent {
        Some(agent) => Some(team_place(team, agent)),
        None => team.map(str::to_owned),
    };
    let id = format!("{}/{}", goal.id, task.id);
    let waits = |item, hash| Waits {
        item,
        about: OnTeam::of(goal, Some(task)),
        hash,
        plan: None,
    };
    match task.state {
        TaskState::NeedsYes => {
            let asks = task.asks().iter().map(|ask| {
                let id = format!("{id}/{}", ask.hash);
                let text = listed(ask);
                let item = item(id, "permission", text, its(task.agent.as_ref()));
                waits(item, Some(ask.hash.clone()))
            });
            asks.collect()
        }
        TaskState::NeedsReview => {
            let text = format!("{}: its work to review", task.id);
            vec![waits(
                item(id, "review", text, its(task.agent.as_ref())),
                None,
            )]
        }
        TaskState::Stuck => {
            let text = match task.closed().len() {
                0 | 1 => format!("{}: its agent gave up", task.id),
                many => format!("{}: {many} agents gave up", task.id),
            };
            vec![waits(item(id, "stuck", text, its(None)), None)]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
#[path = "team_waits_tests.rs"]
mod tests;
