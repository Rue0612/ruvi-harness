//! Agents of a team that open again with their memory: after a restart, and
//! after their work failed with that of others.

use collective::team::GoesBack;
use serde_json::json;

use crate::lifetime::Kind;
use crate::shared::say;
use crate::supervisor::{NOT_NOW, QUOTA_EXHAUSTED, RESTARTING, RpcError, Supervisor};
use crate::supervisor_team_run::{GO_ON, LONGEST_WAIT};
use crate::supervisor_team_wait::Post;
use crate::team_goals::Goal;

impl Supervisor {
    /// Opens the agents again that a saved goal had at work, each with its
    /// memory, once the user goes on. A new goal has none.
    pub(crate) fn bring_back(&self, goal: &str) {
        let had = self
            .goals
            .look(goal, |goal| (goal.repo_root.clone(), goal.working()));
        let Some((root, working)) = had else {
            return;
        };
        for (task, agent) in working {
            let post = Post {
                goal: goal.to_owned(),
                task,
                agent,
                root: root.clone(),
            };
            self.reopen(&post);
        }
    }

    fn reopen(&self, post: &Post) {
        // What a run that was cut left.
        self.remove_test_tree(&post.root, &post.agent);
        while self.wait_to_go_on(post, |_| false) {
            let Some(busy) = self.life.wait_for_turn() else {
                return;
            };
            let seen = self.agents.changes().count();
            let chat = json!({ "repoPath": post.root, "id": post.agent });
            // The user may have its chat open.
            let open = self.agents.get(&post.root, &post.agent).is_some();
            let back = if open {
                Ok(())
            } else {
                self.handle_chat_continue(chat).map(drop)
            };
            match back {
                Ok(()) => {
                    let held = |goal: &Goal| goal.held(&post.task).map(str::to_owned);
                    let prompt = self.goals.look(&post.goal, held).flatten();
                    let prompt = prompt.unwrap_or_else(|| GO_ON.to_owned());
                    return self.work_on(&post.goal, &post.task, &post.agent, prompt, busy);
                }
                // Or it has the places itself, and the user has to end one.
                Err((NOT_NOW, why)) if self.quotas.may_get_a_place() => {
                    say(why);
                    drop(busy);
                    self.agents.changes().wait(seen, LONGEST_WAIT);
                }
                Err((RESTARTING, _)) => return,
                Err((NOT_NOW | QUOTA_EXHAUSTED, why)) => self.pause(&post.goal, &why),
                Err((_, why)) => {
                    eprintln!(
                        "ruvi-harnessd: agent `{}` does not come back: {why}",
                        post.agent
                    );
                    self.goals.change(&post.goal, |goal| {
                        // Refused when the user stopped it meanwhile.
                        let _ = goal.team.lost(&post.task, &post.agent);
                    });
                }
            }
        }
    }

    /// Opens an agent again that has to go on after its work failed with that
    /// of others. `false` when there is no place for it now.
    pub(crate) fn open_again(&self, goal: &str, back: &GoesBack) -> Result<bool, RpcError> {
        let GoesBack {
            task,
            agent,
            prompt,
        } = back;
        let known = self.goals.look(goal, |goal| goal.repo_root.clone());
        let Some(root) = known else {
            return Ok(false);
        };
        // The user may have its chat open.
        let was_open = self.agents.get(&root, agent).is_some();
        if !was_open && !self.has_free_place() {
            return self.check_session_budgets().map(|()| false);
        }
        let Some(busy) = self.life.enter(Kind::Turn) else {
            return Ok(false);
        };
        if !was_open {
            match self.handle_chat_continue(json!({ "repoPath": root, "id": agent })) {
                Ok(_) => {}
                Err((NOT_NOW | RESTARTING, _)) => return Ok(false),
                Err(refused @ (QUOTA_EXHAUSTED, _)) => return Err(refused),
                Err((_, why)) => {
                    eprintln!("ruvi-harnessd: agent `{agent}` does not come back: {why}");
                    self.goals.change(goal, |goal| {
                        // Refused when the goal changed meanwhile.
                        let _ = goal.team.went_back(task, agent);
                        let _ = goal.team.lost(task, agent);
                    });
                    return Ok(true);
                }
            }
        }
        let given = self.goals.change(goal, |goal| {
            let given = !goal.is_over()
                && goal.team.paused().is_none()
                && goal.team.went_back(task, agent).is_ok();
            if given {
                goal.hold(task, prompt);
            }
            given
        });
        if given == Some(true) {
            self.work_on(goal, task, agent, prompt.clone(), busy);
            return Ok(true);
        }
        if !was_open {
            self.close_agent(&root, agent);
        }
        Ok(false)
    }
}
