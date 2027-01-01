//! Everything that waits for the user in a project or in one of its teams,
//! for the window that shows it (harness decision `0137`): the calls that are
//! answered there, and what opens somewhere else.

use std::path::PathBuf;
use std::time::Instant;

use ruvi_harnessd::hidden_chars::show_hidden;
use ruvi_plugin_sdk::protocol::UiPendingItem;
use serde_json::{Value, json};

use crate::access_waits::InChat;
use crate::agents_map_cards::SEPARATOR;
use crate::chat::{AGENT_ALLOW, TEAM_ALLOW, one_line};
use crate::chat_opened::OpenedAgent;
use crate::chat_output::name;
use crate::chat_questions::{About, Question};
use crate::outcome::Agent;
use crate::review_waits::ToReview;
use crate::team_list::{Access, Ask, Goal, Task, TaskState, Teams, uses};
use crate::team_waits::list;

/// What the window calls each kind of thing that opens somewhere else.
const REVIEW: &str = "Review";
const PLAN: &str = "Plan";
const STUCK: &str = "Stuck";
const LIMIT: &str = "Limit";
const CHAT: &str = "Chat";
const TEAM: &str = "Team";

/// What the window is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// The project, which is this Ruvi's own.
    pub root: PathBuf,
    /// The id of one of its teams. `None`: all of the project.
    pub team: Option<String>,
}

/// What this Ruvi knows of what waits.
pub struct Sources<'a> {
    pub teams: &'a Teams,
    pub opened: &'a [OpenedAgent],
    /// The reviews of chats with no tab.
    pub reviews: &'a [ToReview],
    /// What the agents of open chats need.
    pub chats: &'a [(Agent, String)],
    /// What open chats ask, the oldest first.
    pub questions: &'a [Question],
}

/// Who takes the answer to a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Takes {
    /// The daemon: its method, and what names the agent.
    Daemon(&'static str, Value),
    /// The open chat that asks question `number`, until no answer is a no.
    Chat { number: u64, until: Instant },
}

/// What an agent asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// To make this call.
    Call { ask: Ask, answer: Takes },
    /// A command, which the user writes, or one that changed since they
    /// allowed it.
    Access(Access),
}

/// Something of an agent that is answered in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// Its name, in the pending list too when it is there. It has the hash of
    /// the call, the id of the request or the number of the question, so
    /// another one never has it.
    pub id: String,
    /// The agent that asks.
    pub agent: String,
    /// `Team · agent · task`, as far as it has them.
    pub place: String,
    pub what: What,
    pub goes: Goes,
}

/// Where something opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Goes {
    /// Where the pending list opens it, by the same id.
    Pending,
    /// The chat of this agent.
    Chat(Agent),
}

/// Something that isn't answered in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opens {
    pub id: String,
    pub label: &'static str,
    pub text: String,
    pub place: String,
    pub goes: Goes,
}

/// All that waits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Everything {
    pub requests: Vec<Request>,
    pub opens: Vec<Opens>,
}

impl Everything {
    /// How many things wait.
    pub const fn len(&self) -> usize {
        self.requests.len() + self.opens.len()
    }

    /// Puts the teams that other projects share after the rest.
    pub fn add_offers(&mut self, items: Vec<UiPendingItem>) {
        self.opens.extend(items.into_iter().map(|item| Opens {
            id: item.id,
            label: TEAM,
            text: shown(&item.text),
            place: shown(&item.place),
            goes: Goes::Pending,
        }));
    }

    pub fn request(&self, id: &str) -> Option<&Request> {
        self.requests.iter().find(|one| one.id == id)
    }

    /// Where the thing `id` opens.
    pub fn goes(&self, id: &str) -> Option<Goes> {
        let opens = || self.opens.iter().find(|one| one.id == id);
        let request = self.request(id).map(|one| &one.goes);
        request.or_else(|| opens().map(|one| &one.goes)).cloned()
    }
}

/// `text` on one line, with what hides in it.
fn shown(text: &str) -> String {
    show_hidden(&one_line(text))
}

/// The id of the team that does `task` of `goal`.
fn team_id<'a>(goal: &'a Goal, task: &'a Task) -> Option<&'a str> {
    let only = goal.areas.first().filter(|_| goal.areas.len() == 1);
    task.area.as_deref().or_else(|| only.map(|area| &*area.id))
}

impl Scope {
    /// Whether the thing of `goal` or of its `task` is in here.
    fn has(&self, goal: &Goal, task: Option<&Task>) -> bool {
        let Some(team) = self.team.as_deref() else {
            return true;
        };
        task.map_or_else(
            || uses(goal, team),
            |task| team_id(goal, task) == Some(team),
        )
    }

    /// Whether `agent` is in here, whatever it does.
    fn has_agent(&self, teams: &Teams, agent: &Agent) -> bool {
        let of_team = teams.task_of(agent);
        agent.0 == self.root
            && of_team.map_or(self.team.is_none(), |(goal, task)| {
                self.has(goal, Some(task))
            })
    }
}

/// `Team · agent · task`, without what it doesn't have.
fn place(teams: &Teams, agent: &Agent) -> String {
    let of_team = teams.task_of(agent);
    let team = of_team.and_then(|(goal, task)| teams.team_of(goal, Some(task)));
    let task = of_team.map(|(_, task)| &*task.id);
    let steps = [team, Some(name(&agent.1)), task].into_iter().flatten();
    let steps: Vec<String> = steps.map(shown).collect();
    steps.join(SEPARATOR)
}

/// All that `from` has in `scope`: what becomes a no by itself first, then who
/// asks for a command, then what the teams want, then the other agents.
pub fn everything(from: &Sources<'_>, scope: &Scope) -> Everything {
    let mut all = Everything {
        requests: of_open_chats(from, scope),
        opens: Vec::new(),
    };
    all.requests.extend(access(from.teams, scope));
    of_teams(from.teams, scope, &mut all);
    if scope.team.is_none() {
        let here = from.opened.iter().filter(|one| one.repo_root == scope.root);
        all.requests.extend(here.flat_map(of_opened));
        all.opens.extend(from.reviews.iter().map(of_review));
    }
    all.opens.extend(only_in_chats(from, scope));
    all.opens.extend(of_chats(from, scope));
    all
}

/// The questions of the chats in `scope`.
fn in_scope<'a>(from: &'a Sources<'a>, scope: &'a Scope) -> impl Iterator<Item = &'a Question> {
    let all = from.questions.iter();
    all.filter(|one| scope.has_agent(from.teams, &one.agent))
}

fn question_id(one: &Question) -> String {
    one_line(&format!("question {} {}", one.number, one.agent.1))
}

/// The calls that open chats ask about.
fn of_open_chats(from: &Sources<'_>, scope: &Scope) -> Vec<Request> {
    let request = |one: &Question| {
        let About::Call { ask, until } = &one.about else {
            return None;
        };
        Some(Request {
            id: question_id(one),
            agent: one.agent.1.clone(),
            place: place(from.teams, &one.agent),
            what: What::Call {
                ask: ask.clone(),
                answer: Takes::Chat {
                    number: one.number,
                    until: *until,
                },
            },
            goes: Goes::Chat(one.agent.clone()),
        })
    };
    in_scope(from, scope).filter_map(request).collect()
}

/// What open chats ask and only they can answer.
fn only_in_chats(from: &Sources<'_>, scope: &Scope) -> Vec<Opens> {
    let line = |one: &Question| {
        let About::InChat(title) = &one.about else {
            return None;
        };
        Some(Opens {
            id: question_id(one),
            label: CHAT,
            text: shown(title),
            place: place(from.teams, &one.agent),
            goes: Goes::Chat(one.agent.clone()),
        })
    };
    in_scope(from, scope).filter_map(line).collect()
}

fn access(teams: &Teams, scope: &Scope) -> Vec<Request> {
    let request = |one: &Access| {
        let agent = (one.repo_root.clone(), one.id.clone());
        scope.has_agent(teams, &agent).then(|| Request {
            place: place(teams, &agent),
            id: InChat {
                agent,
                about: one.request.clone(),
            }
            .id(),
            agent: one.id.clone(),
            what: What::Access(one.clone()),
            goes: Goes::Pending,
        })
    };
    teams.access.iter().filter_map(request).collect()
}

fn of_teams(teams: &Teams, scope: &Scope, all: &mut Everything) {
    for waits in list(teams, &scope.root) {
        let task = waits.about.task.as_ref();
        let mut goals = teams.goals.iter();
        let goal = goals.find(|goal| goal.id == waits.about.goal);
        let is_in = goal.is_some_and(|goal| scope.has(goal, task));
        // A plan of an AI is of no team.
        if !is_in || (waits.plan.is_some() && scope.team.is_some()) {
            continue;
        }
        let asked = waits.hash.as_ref().zip(task).and_then(|(hash, task)| {
            let ask = task.asks().iter().find(|ask| ask.hash == *hash)?;
            Some((ask.clone(), task, task.agent.clone()?))
        });
        let id = waits.item.id.clone();
        if let Some((ask, task, agent)) = asked {
            let goal = &waits.about.goal;
            all.requests.push(Request {
                id,
                place: place(teams, &(scope.root.clone(), agent.clone())),
                agent,
                what: What::Call {
                    ask,
                    answer: Takes::Daemon(TEAM_ALLOW, json!({ "goal": goal, "task": task.id })),
                },
                goes: Goes::Pending,
            });
            continue;
        }
        let label = match task.map(|task| task.state) {
            _ if waits.plan.is_some() => LIMIT,
            None => PLAN,
            Some(TaskState::Stuck) => STUCK,
            Some(_) => REVIEW,
        };
        let place = waits.item.place.replace(crate::chat::STEP, SEPARATOR);
        all.opens.push(Opens {
            id,
            label,
            text: shown(&waits.item.text),
            place: shown(&place),
            goes: Goes::Pending,
        });
    }
}

fn of_opened(agent: &OpenedAgent) -> impl Iterator<Item = Request> {
    let its = (agent.repo_root.clone(), agent.id.clone());
    let one = move |ask: &Ask| Request {
        id: InChat {
            agent: its.clone(),
            about: ask.hash.clone(),
        }
        .id(),
        agent: its.1.clone(),
        place: shown(&its.1),
        what: What::Call {
            ask: ask.clone(),
            answer: Takes::Daemon(AGENT_ALLOW, json!({ "repoPath": its.0, "id": its.1 })),
        },
        goes: Goes::Pending,
    };
    agent.asks.iter().map(one)
}

fn of_review(review: &ToReview) -> Opens {
    let item = review.item();
    Opens {
        id: item.id,
        label: REVIEW,
        text: shown(&item.text),
        place: shown(&item.place),
        goes: Goes::Pending,
    }
}

/// What open chats need, but for what a task or a request says already.
fn of_chats(from: &Sources<'_>, scope: &Scope) -> Vec<Opens> {
    let teams = from.teams;
    let is_said = |agent: &Agent| {
        let task = teams.task_of(agent);
        task.is_some_and(|(_, task)| task.needs_user())
    };
    let chats = from.chats.iter();
    let here = chats.filter(|(agent, _)| scope.has_agent(teams, agent) && !is_said(agent));
    let line = |(agent, what): &(Agent, String)| Opens {
        id: one_line(&format!("chat {}", agent.1)),
        label: CHAT,
        text: shown(what),
        place: place(teams, agent),
        goes: Goes::Chat(agent.clone()),
    };
    here.map(line).collect()
}

#[cfg(test)]
#[path = "waits_list_tests.rs"]
mod tests;
