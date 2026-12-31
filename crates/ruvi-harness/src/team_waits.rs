//! What the teams want from the user, in Ruvi's pending list and in the
//! chats of their agents (harness decision `0049`). It follows the daemon
//! while Ruvi runs, with one call at a time that waits for a change.

use crate::daemon::Daemon;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_plugin_sdk::protocol::{METHOD_NOT_FOUND, UiPendingItem, UiPendingParams, methods};
use serde_json::Value;

use crate::access_waits::{self, InChat};
use crate::agents_map::{GROUPED, OnMap, RETRY, running, running_after};
use crate::ai_plan::AiPlan;
use crate::chat::{Chats, one_line, team_place};
use crate::home_facts::Place;
use crate::news::News;
use crate::notices::Told;
use crate::other_ruvis_join::{Elsewhere, pending, said};
use crate::other_ruvis_said::{self, Kind};
use crate::outcome::Agent;
use crate::review_waits::{ReviewWaits, ToReview};
use crate::team_asks::listed;
use crate::team_list::{Goal, GoalState, OnTeam, Task, TaskState, Teams};
use crate::waits_list::{Everything, Scope, Sources, everything};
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
    /// The daemon answered the last call.
    up: bool,
    /// The agents that run.
    agents: Vec<OnMap>,
    sent: Vec<UiPendingItem>,
    /// Ruvi did not take what was `sent`.
    refused: bool,
    /// What the list has of the other Ruvis, by id.
    elsewhere: HashMap<String, Elsewhere>,
    /// What agents ask in their chats.
    in_chats: Vec<(UiPendingItem, InChat)>,
    /// This Ruvi lists only what is in the chats.
    old_ruvi: bool,
}

/// What the teams want and which reviews wait, as the daemon said last.
#[derive(Clone, Default)]
pub struct TeamWaits {
    state: Arc<Mutex<State>>,
    reviews: ReviewWaits,
    changed: News,
}

impl TeamWaits {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the state usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reviews that wait in chats with no tab.
    pub const fn reviews(&self) -> &ReviewWaits {
        &self.reviews
    }

    /// Hears that something waits, or doesn't any more.
    pub const fn changed(&self) -> &News {
        &self.changed
    }

    /// Takes what the daemon said of the teams.
    pub fn told(&self, teams: Teams) {
        self.lock().teams = teams;
        self.changed.tell();
    }

    /// All that waits in `scope`, for the window that shows it.
    pub fn everything(&self, chats: &Chats, scope: &Scope) -> Everything {
        let teams = self.lock().teams.clone();
        let known = chats.opened.of(&scope.root);
        let mut reviews = self.reviews.list();
        // One that waits for a yes goes on with its work after it.
        reviews.retain(|its| !known.is_waiting(&its.id));
        let mut owed: Vec<_> = chats.needs().into_iter().collect();
        owed.sort();
        let from = Sources {
            teams: &teams,
            opened: &known.agents(),
            reviews: &reviews,
            chats: &owed,
        };
        everything(&from, scope)
    }

    /// Shows what the teams of the project at `place` want when `with_teams`,
    /// and what waits in the other Ruvis, which hear what this one has. Until
    /// Ruvi closes.
    pub async fn follow(self, host: Host, chats: Chats, mut place: Place, with_teams: bool) {
        let root = place.root.take();
        place.root = root.map(|root| root.canonicalize().unwrap_or(root));
        let reviews = self.reviews.clone();
        let reviews = reviews.follow(place.clone(), chats.news().clone());
        tokio::join!(reviews, self.follow_running(host, chats, place, with_teams));
    }

    async fn follow_running(self, host: Host, chats: Chats, place: Place, with_teams: bool) {
        let mut heard = chats.news().listen();
        let (mut seen, mut pause) = (None, Duration::ZERO);
        let mut told = Told::default();
        loop {
            let next = running_after(pause, &place.socket, seen);
            tokio::pin!(next);
            let answer = loop {
                self.show(&host, &chats, &place).await;
                self.changed.tell();
                tokio::select! {
                    answer = &mut next => break answer,
                    _ = heard.changed() => {}
                }
            };
            pause = if let Ok(now) = answer {
                seen = Some(now.seen);
                chats.opened.set(now.opened);
                chats.opened.set_plans(now.teams.goals.clone(), now.woken);
                {
                    let mut state = self.lock();
                    state.up = true;
                    state.agents = now.agents;
                    state.teams = if with_teams {
                        now.teams
                    } else {
                        // Any chat can ask for access.
                        Teams {
                            access: now.teams.access,
                            ..Teams::default()
                        }
                    };
                }
                if with_teams {
                    self.tell(&host, &chats, &place, &mut told).await;
                }
                tokio::time::sleep(GROUPED).await;
                Duration::ZERO
            } else {
                // They went with their daemon.
                {
                    let mut state = self.lock();
                    state.up = false;
                    state.agents.clear();
                }
                // A daemon that starts again counts from the start.
                seen = None;
                RETRY
            };
        }
    }

    /// Tells the user what happened to the teams since the last time.
    async fn tell(&self, host: &Host, chats: &Chats, place: &Place, told: &mut Told) {
        let Some(root) = place.root.as_deref() else {
            return;
        };
        let teams = self.lock().teams.clone();
        let (mut happened, snapshot) = told.diff(&teams, root, list(&teams, root));
        // An open chat shows what its agent wants.
        happened.waits = not_in_chats(happened.waits, chats);
        if happened.tell(host, &place.socket).await
            && let Some(snapshot) = snapshot
        {
            told.commit(snapshot);
        }
    }

    async fn show(&self, host: &Host, chats: &Chats, place: &Place) {
        let teams = self.show_in_chats(host, chats);
        let own = place.root.as_deref();
        let all = own.map_or_else(Vec::new, |root| list(&teams, root));
        let access = own.map_or_else(Vec::new, |root| {
            access_waits::listed(&teams, &chats.opened, root)
        });
        let reviews = self.to_review(chats, own);
        self.tell_others(&all, &access, &reviews, chats, place);
        self.lock().in_chats.clone_from(&access);
        let (elsewhere, whose): (Vec<_>, HashMap<_, _>) = pending(&place.others.projects(own))
            .into_iter()
            .map(|(item, it)| (item.clone(), (item.id, it)))
            .unzip();
        let open: HashSet<Agent> = chats.agents().into_iter().collect();
        // The project's chat asks what the agents it opened want.
        let is_shown = |(root, id): &Agent| {
            let project = (root.clone(), PROJECT_CHAT.to_owned());
            open.contains(&(root.clone(), id.clone()))
                || chats.opened.of(root).has(id) && open.contains(&project)
        };
        let not_open = |(_, asks): &(_, InChat)| !is_shown(&asks.agent);
        // The project's chat lists the work of the agents that it opened.
        let in_line =
            |item: &UiPendingItem| own.is_some_and(|root| chats.has_line_of(root, &item.place));
        let mut items: Vec<UiPendingItem> = not_in_chats(all, chats)
            .into_iter()
            .map(|waits| waits.item)
            .chain(access.into_iter().filter(not_open).map(|(item, _)| item))
            .chain(reviews.into_iter().filter(|item| !in_line(item)))
            .chain(elsewhere)
            .collect();
        items.truncate(MAX_ITEMS);
        let (params, known) = {
            let mut state = self.lock();
            state.elsewhere = whose;
            let known = state.sent == items;
            if state.old_ruvi || (known && !state.refused) {
                return;
            }
            let params = UiPendingParams {
                items: items.clone(),
            };
            state.sent = items;
            (params, known)
        };
        let sent = host.request::<_, Value>(methods::UI_PENDING, &params).await;
        // A refused list goes again with the next news.
        self.lock().refused = sent.is_err();
        if let Err(err) = sent {
            self.lock().old_ruvi = err.code == METHOD_NOT_FOUND;
            if !known {
                eprintln!("ruvi-harness: cannot list what waits: {}", err.message);
            }
        }
    }

    /// What the list says of the reviews that wait in chats with no tab.
    fn to_review(&self, chats: &Chats, own: Option<&Path>) -> Vec<UiPendingItem> {
        let Some(root) = own else {
            return Vec::new();
        };
        let open = chats.agents().into_iter().filter(|(project, _)| {
            project == root || project.canonicalize().is_ok_and(|project| project == root)
        });
        let open = open.map(|(_, id)| id).collect();
        {
            let state = self.lock();
            let here = |agent: &&OnMap| {
                let its = (agent.repo_root.clone(), agent.id.clone());
                // Its goal says what waits.
                agent.repo_root == root && state.teams.task_of(&its).is_none()
            };
            let agents = state.up.then(|| state.agents.iter().filter(here));
            self.reviews.saw(agents, open);
        }
        let waiting = self.reviews.list();
        // One that waits for a yes goes on with its work after it.
        let known = chats.opened.of(root);
        let rests = waiting.iter().filter(|its| !known.is_waiting(&its.id));
        rests.map(ToReview::item).collect()
    }

    /// Tells the other Ruvis about the teams and agents here and `all` that
    /// the teams want: they don't see the chats of this one.
    fn tell_others(
        &self,
        all: &[Waits],
        access: &[(UiPendingItem, InChat)],
        reviews: &[UiPendingItem],
        chats: &Chats,
        place: &Place,
    ) {
        let of_teams = all.iter().map(|waits| {
            let task = waits.about.task.as_ref();
            let agent = task.and_then(|task| task.agent.clone());
            // A plan of an AI that ran out is about no goal alone.
            let goal = waits.plan.is_none().then(|| waits.about.goal.clone());
            (&waits.item, agent, goal)
        });
        let of_access = access
            .iter()
            .map(|(item, one)| (item, Some(one.agent.1.clone()), None));
        let of_reviews = reviews
            .iter()
            .map(|item| (item, Some(item.place.clone()), None));
        let pending =
            of_teams
                .chain(of_access)
                .chain(of_reviews)
                .filter_map(|(item, agent, goal)| {
                    Some(other_ruvis_said::Waits {
                        kind: Kind::named(&item.kind)?,
                        text: item.text.clone(),
                        place: item.place.clone(),
                        agent,
                        goal,
                    })
                });
        let (own, needs) = (place.root.as_deref(), chats.needs());
        let said = {
            let state = self.lock();
            let (agents, teams) = (&state.agents, &state.teams);
            said(own, agents, teams, &needs, pending.collect())
        };
        place.others.say(said);
    }

    /// Where the thing with `id` in the pending list is, when that is another
    /// Ruvi.
    pub fn find_elsewhere(&self, id: &str) -> Option<Elsewhere> {
        self.lock().elsewhere.get(id).cloned()
    }

    /// What a chat asks with `id` in the pending list, while it waits.
    pub fn find_in_chat(&self, id: &str) -> Option<InChat> {
        let state = self.lock();
        let mut all = state.in_chats.iter();
        let (_, found) = all.find(|(item, _)| item.id == id)?;
        Some(found.clone())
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
    pub async fn refresh(&self, host: &Host, chats: &Chats, socket: &Daemon) {
        if let Ok(now) = running(socket, None).await {
            chats.opened.set(now.opened);
            chats.opened.set_plans(now.teams.goals.clone(), now.woken);
            self.told(now.teams);
        }
        self.show_in_chats(host, chats);
    }

    fn show_in_chats(&self, host: &Host, chats: &Chats) -> Teams {
        let teams = self.lock().teams.clone();
        chats.show_team(host, &teams);
        chats.show_access(host, &teams);
        chats.show_opened(host);
        teams
    }
}

/// What the teams of `root` want.
pub fn list(teams: &Teams, root: &Path) -> Vec<Waits> {
    let of_plans = teams.plans.iter().filter_map(|plan| of_plan(teams, plan));
    let goals = teams.goals.iter().filter(|goal| goal.repo_root == root);
    let of_goals = goals.flat_map(|goal| of_goal(teams, goal));
    // One plan stops teams of any project, and is asked about first.
    of_plans.chain(of_goals).collect()
}

/// Those of `all` that no open chat lists already.
fn not_in_chats(mut all: Vec<Waits>, chats: &Chats) -> Vec<Waits> {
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
    all.retain(|waits| !in_chat(waits));
    all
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
            let asks = task.asks().iter().filter(|ask| !ask.is_access());
            let asks = asks.map(|ask| {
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
                _ if task.fix.is_some() => format!("{}: a new text to read", task.id),
                _ if task.is_stopped() => format!("{}: you stopped its agent", task.id),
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
