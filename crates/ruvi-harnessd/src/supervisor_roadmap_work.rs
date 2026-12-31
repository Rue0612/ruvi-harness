//! Which task of the plan an agent or a team works on (decision `0119`).
//!
//! The link is kept with the agent's chat or the team's goal and goes away
//! with it, so the plan never says what an agent does. Work with no link, or
//! with one to a task that left the plan, is new: a client shows it as a task
//! that is not in the plan yet, and `roadmap/keep` puts it there.

use std::path::{Path, PathBuf};

use collective::roadmap::{State, Task};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{RoadmapFile, finished};
use crate::chats::{ChatKey, WorksFor};
use crate::supervisor::parse_params;
use crate::supervisor::{CHAT_ERROR, INVALID_PARAMS, RpcError, RpcResult, Supervisor, err_code};
use crate::supervisor_project_chat::is_project_chat;

/// Who works on a task.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Worker {
    /// An agent of no team, by its id.
    Agent(String),
    /// A team, by the id of its goal.
    Goal(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkParams {
    repo_path: PathBuf,
    worker: Worker,
    /// The task's id, or `None` for work outside the plan.
    #[serde(default)]
    task: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeepParams {
    repo_path: PathBuf,
    worker: Worker,
    /// What the new task is called.
    name: String,
    #[serde(default)]
    stage: Option<String>,
    /// The id of its team.
    #[serde(default)]
    team: Option<String>,
}

impl Supervisor {
    /// Says which task of the plan someone works on, or that it is none.
    pub(super) fn handle_roadmap_link(&self, params: Value) -> RpcResult {
        let req: LinkParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        self.plan_task_of(&root, &req.worker)?;
        self.check_plan_task(&root, req.task.as_deref())?;
        self.link(&root, &req.worker, req.task)?;
        Ok(json!({}))
    }

    /// Puts the work that someone does outside the plan in it, as a task.
    pub(super) fn handle_roadmap_keep(&self, params: Value) -> RpcResult {
        let req: KeepParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let areas = self.goals.areas(&root);
        if req.team.as_ref().is_some_and(|id| areas.get(id).is_none()) {
            return Err(refused("the project has no such team"));
        }
        let file = RoadmapFile::new(self.collective.data_dir(), &root);
        // Two windows may ask for it at the same time, so all of it is under
        // the plan's lock.
        let kept = file.update(|now| {
            let mut roadmap = file.parse_own(now)?;
            let its = self.plan_task_of(&root, &req.worker)?;
            if its.as_deref().is_some_and(|id| roadmap.has(id)) {
                return Err(refused("this work is in the plan already"));
            }
            roadmap.tasks.push(Task {
                stage: req.stage,
                team: req.team,
                state: Some(State::Doing),
                ..Task::new(req.name)
            });
            let (text, roadmap) = finished(roadmap)?;
            let kept = roadmap.tasks.last().and_then(|task| task.id.clone());
            // First the link: when it fails, nothing enters the plan. When
            // the plan can't be written, a link to no task is still new work.
            self.link(&root, &req.worker, kept)?;
            Ok((text, roadmap))
        })?;
        self.plan_changed();
        Ok(kept)
    }

    /// Refuses a task that is not in the plan of the project at `root`.
    pub(crate) fn check_plan_task(&self, root: &Path, task: Option<&str>) -> Result<(), RpcError> {
        let Some(task) = task else {
            return Ok(());
        };
        let (_, roadmap) = RoadmapFile::new(self.collective.data_dir(), root).load()?;
        if roadmap.has(task) {
            Ok(())
        } else {
            Err(refused("the task is not in the plan any more"))
        }
    }

    /// Notes the task of an agent that just started. The agent works also
    /// when that fails, and then its work shows as new.
    pub(crate) fn agent_has_task(&self, root: &Path, agent: &str, task: String) {
        let worker = Worker::Agent(agent.to_owned());
        if let Err((_, why)) = self.link(root, &worker, Some(task)) {
            eprintln!("ruvi-harnessd: the task of `{agent}` is not noted: {why}");
        }
    }

    /// The id of the task that `worker` has now.
    fn plan_task_of(&self, root: &Path, worker: &Worker) -> Result<Option<String>, RpcError> {
        match worker {
            Worker::Agent(id) if is_project_chat(id) => {
                Err(refused("the project's chat works on no task"))
            }
            Worker::Agent(id) => {
                let key = ChatKey::new(root, id).map_err(err_code(CHAT_ERROR))?;
                let chat = self.chats.load(&key).map_err(err_code(CHAT_ERROR))?;
                if chat.works_for == WorksFor::Team {
                    return Err(refused("the agent's team has the task, not the agent"));
                }
                Ok(chat.plan_task)
            }
            Worker::Goal(id) => {
                let its = self.goals.look(id, |goal| {
                    (goal.repo_root == root).then(|| goal.plan_task.clone())
                });
                its.flatten().ok_or_else(|| refused("no such goal"))
            }
        }
    }

    fn link(&self, root: &Path, worker: &Worker, task: Option<String>) -> Result<(), RpcError> {
        match worker {
            Worker::Agent(id) => {
                let key = ChatKey::new(root, id).map_err(err_code(CHAT_ERROR))?;
                let kept = self
                    .chats
                    .change(&key, |chat| chat.plan_task.clone_from(&task));
                kept.map_err(err_code(CHAT_ERROR))?;
                if let Some(slot) = self.agents.get(root, id) {
                    *slot.plan_task() = task;
                }
                self.agents.changes().tell();
            }
            Worker::Goal(id) => {
                let linked = self.goals.change(id, |goal| goal.plan_task = task);
                linked.ok_or_else(|| refused("no such goal"))?;
            }
        }
        Ok(())
    }
}

fn refused(why: &str) -> RpcError {
    (INVALID_PARAMS, why.to_owned())
}

#[cfg(test)]
#[path = "supervisor_roadmap_work_tests.rs"]
mod tests;
