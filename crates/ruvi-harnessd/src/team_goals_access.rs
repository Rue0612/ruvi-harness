//! The requests for access of the agents of teams (decision `0102`). They
//! wait in the team, like the calls that need the user's yes.

use std::path::{Path, PathBuf};

use collective::team::Call;

use super::Goals;
use crate::team_asks::call_hash;

/// A request of an agent of a team.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeamRequest {
    /// The project's root.
    pub root: PathBuf,
    /// The goal's id.
    pub goal: String,
    /// The task's id.
    pub task: String,
    /// The agent that has the task.
    pub agent: String,
    /// What it asked.
    pub call: Call,
}

impl TeamRequest {
    /// Names it in the answer.
    #[must_use]
    pub fn id(&self) -> String {
        call_hash(&self.call)
    }
}

impl Goals {
    /// The requests that wait, of every goal that isn't over.
    #[must_use]
    pub fn access(&self) -> Vec<TeamRequest> {
        let kept = self.lock();
        let mut found = Vec::new();
        for (id, goal) in kept.goals.iter().filter(|(_, goal)| !goal.is_over()) {
            for task in &goal.team.plan().tasks {
                let work = goal.team.work(&task.id);
                let Some((work, agent)) = work.and_then(|work| Some((work, work.its_agent()?)))
                else {
                    continue;
                };
                found.extend(
                    work.asks()
                        .filter(|call| call.is_access())
                        .map(|call| TeamRequest {
                            root: goal.repo_root.clone(),
                            goal: id.clone(),
                            task: task.id.clone(),
                            agent: agent.to_owned(),
                            call: call.clone(),
                        }),
                );
            }
        }
        found
    }

    /// The request `id` of `agent` of the project at `root`, while it waits.
    #[must_use]
    pub fn access_of(&self, root: &Path, agent: &str, id: &str) -> Option<TeamRequest> {
        let is_it = |request: &TeamRequest| {
            request.root == root && request.agent == agent && request.id() == id
        };
        self.access().into_iter().find(is_it)
    }
}
