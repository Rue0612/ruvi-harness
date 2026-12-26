//! The agents of a team (decision `0032`): one thread for each goal opens an
//! agent for every task that is ready, up to the agent limit, and one for
//! each open agent gives it its task, has the test judge it and closes it.
//! No model takes part in any of this.
//!
//! Nobody watches these turns, so a tool that needs the user's yes is
//! refused, as in any turn without a client.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use collective::team::{AfterFailure, Failure, Why, brief, start_map, try_again};
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::json;

use crate::agents::AgentSlot;
use crate::models::ModelUse;
use crate::supervisor::{QUOTA_EXHAUSTED, RpcError, Supervisor, WORKTREE_ERROR, err_code};
use crate::supervisor_agent::{AgentPromptParams, STOP_CANCELLED};
use crate::worktrees::WorktreeStore;

/// Longest a thread here sleeps when nothing is told to change.
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// What an agent hears when its team goes on after a pause that cut its turn.
const GO_ON: &str = "Your last turn was cut short. Go on with your task from where you stopped.";
const NO_QUOTA: &str = "the provider has no quota left";
const CANCELLED_TURN: &str = "you cancelled the turn of one of its agents";

/// An agent at work on a task.
#[derive(Clone)]
struct Post {
    goal: String,
    task: String,
    agent: String,
    root: PathBuf,
}

/// How a turn of a team's agent ended.
enum Turn {
    /// The agent says it is done.
    Done,
    /// Cut short by something that is not the agent's fault.
    Cut(String),
    /// The agent can't go on.
    Over(Why),
}

/// What comes after a turn.
enum Next {
    Prompt(String),
    /// The test passed.
    Passed,
    Close,
}

impl Supervisor {
    /// Opens the agents of `goal` until it is over.
    pub(crate) fn run_goal(&self, goal: &str) {
        let (supervisor, goal) = (self.clone(), goal.to_owned());
        thread::spawn(move || {
            supervisor.bring_back(&goal);
            loop {
                // Counted first: a change while opening is seen again.
                let seen = supervisor.agents.changes().count();
                let ready = supervisor.goals.look(&goal, |goal| {
                    let ready = goal.team.ready().into_iter().map(str::to_owned);
                    (!goal.is_over()).then(|| ready.collect::<Vec<_>>())
                });
                let Some(ready) = ready.flatten() else {
                    return;
                };
                for task in ready {
                    match supervisor.open(&goal, &task) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err((_, why)) => {
                            supervisor.pause(&goal, &why);
                            break;
                        }
                    }
                }
                supervisor.agents.changes().wait(seen, LONGEST_WAIT);
            }
        });
    }

    /// Opens the agents again that a saved goal had at work, each with its
    /// memory, once the user goes on. A new goal has none.
    fn bring_back(&self, goal: &str) {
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
                    return self.work_on(&post.goal, &post.task, &post.agent, GO_ON.to_owned());
                }
                Err((QUOTA_EXHAUSTED, why)) => self.pause(&post.goal, &why),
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

    fn pause(&self, goal: &str, why: &str) {
        self.goals.change(goal, |goal| goal.team.pause(why));
    }

    /// Opens an agent for `task`. `false` when there is no place for one now.
    fn open(&self, goal: &str, task: &str) -> Result<bool, RpcError> {
        let known = self.goals.look(goal, |goal| {
            let plan = goal.team.plan();
            let file = plan.tasks.iter().find(|t| t.id == task)?.test.file.clone();
            let prompt = brief(plan, task)?;
            Some((goal.repo_root.clone(), goal.backend.clone(), file, prompt))
        });
        let Some((root, backend, file, prompt)) = known.flatten() else {
            return Ok(false);
        };
        let (backend, model) = self
            .chosen_model(ModelUse::Team)
            .map_or((backend, None), |choice| (choice.agent, choice.model));
        let config = self.agent_config(&backend)?;
        let store = WorktreeStore::open(&root, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let Some(lease_id) = self.free_agent_lease(&backend)? else {
            return Ok(false);
        };
        let prepare = |worktree: &_| self.leave_empty_test(&store, worktree, &file);
        let started = self.start_new(&store, (&backend, &config, model), lease_id, prepare);
        let (info, _) = started.inspect_err(|_| self.release_lease(lease_id))?;
        let map = self.map_around(&store, &info.id, goal, task);
        let given = self.goals.change(goal, |goal| {
            !goal.is_over() && goal.team.start(task, &info.id).is_ok()
        });
        if given != Some(true) {
            // Paused or stopped meanwhile: it did nothing yet.
            self.close_agent(&root, &info.id);
            let _ = store.remove(&info.id, true);
            return Ok(false);
        }
        self.work_on(goal, task, &info.id, prompt + &map);
        Ok(true)
    }

    /// What the new `agent` is told about the code around `task`. Nothing
    /// when it can't be read: the agent still has its tools.
    fn map_around(&self, store: &WorktreeStore, agent: &str, goal: &str, task: &str) -> String {
        let symbols = match self.agent_symbols(store, agent) {
            Ok(symbols) => symbols,
            Err(why) => {
                eprintln!("ruvi-harnessd: agent `{agent}` starts without the map: {why}");
                return String::new();
            }
        };
        let map = self.goals.look(goal, |goal| {
            start_map(goal.team.plan(), task, symbols.files.values())
        });
        map.flatten().unwrap_or_default()
    }

    /// Has `agent`, which has `task`, do what `prompt` says until the test of
    /// the task passes or the agent closes.
    pub(crate) fn work_on(&self, goal: &str, task: &str, agent: &str, prompt: String) {
        let Some(root) = self.goals.look(goal, |goal| goal.repo_root.clone()) else {
            return;
        };
        let post = Post {
            goal: goal.to_owned(),
            task: task.to_owned(),
            agent: agent.to_owned(),
            root,
        };
        let supervisor = self.clone();
        thread::spawn(move || {
            let mut next = Next::Prompt(prompt);
            while let Next::Prompt(prompt) = next {
                next = supervisor.turn_and_judge(&post, prompt);
            }
            supervisor.remove_test_tree(&post.root, &post.agent);
            supervisor.close_agent(&post.root, &post.agent);
            // Told once it closed: the user may ask for it again at once.
            if matches!(next, Next::Passed) {
                supervisor.goals.change(&post.goal, |goal| {
                    // Refused when the user stopped it meanwhile.
                    let _ = goal.team.passed(&post.task, &post.agent);
                });
            }
        });
    }

    fn turn_and_judge(&self, post: &Post, prompt: String) -> Next {
        // A paused team starts no turn, so its limits hold.
        if !self.wait_while_paused(post) {
            return Next::Close;
        }
        let Some(slot) = self.agents.get(&post.root, &post.agent) else {
            return self.give_up(post, Why::Stopped);
        };
        match self.team_turn(post, &slot, prompt) {
            Turn::Over(why) => self.give_up(post, why),
            Turn::Cut(why) => {
                self.pause(&post.goal, &why);
                Next::Prompt(GO_ON.to_owned())
            }
            Turn::Done => self.judge(post, &slot),
        }
    }

    /// Runs one turn and counts what it spent.
    fn team_turn(&self, post: &Post, slot: &AgentSlot, prompt: String) -> Turn {
        let before = slot.spend().tokens();
        let turn = AgentPromptParams {
            repo_path: post.root.clone(),
            id: post.agent.clone(),
            prompt,
            mode: Some(ExecutionMode::Build),
            confirm: false,
            cancelled: None,
            diagnostics: None,
            marked: Vec::new(),
        };
        let ended = self.run_turn(slot, turn, None);
        let spent = slot.spend().tokens().saturating_sub(before);
        self.goals
            .change(&post.goal, |goal| goal.spent(&post.task, spent));
        if slot.proxy_killed() {
            return Turn::Over(Why::Unsafe);
        }
        if slot.is_stopped() {
            return Turn::Over(Why::Stopped);
        }
        match ended {
            Ok((report, _)) if report.quota_exhausted.is_some() => Turn::Cut(NO_QUOTA.to_owned()),
            Ok((report, _)) if report.stop_reason.as_deref() == Some(STOP_CANCELLED) => {
                Turn::Cut(CANCELLED_TURN.to_owned())
            }
            Ok(_) => Turn::Done,
            Err(_) if slot.spend().refusal().is_some() => Turn::Over(Why::Limit),
            Err((_, why)) if self.check_session_budgets().is_err() => Turn::Cut(why),
            Err(_) => Turn::Over(Why::Ended),
        }
    }

    /// Runs the test of the task, and tells the team how it went.
    fn judge(&self, post: &Post, slot: &AgentSlot) -> Next {
        let failure = loop {
            match self.run_task_test(&post.goal, &post.task, slot) {
                Ok(None) => return Next::Passed,
                Ok(Some(failure)) => break failure,
                Err(_) if slot.is_stopped() => return self.give_up(post, Why::Stopped),
                Err(why) => {
                    self.pause(&post.goal, &why);
                    if !self.wait_while_paused(post) {
                        return Next::Close;
                    }
                }
            }
        };
        let after = self.goals.change(&post.goal, |goal| {
            let text = again(goal.team.plan(), &post.task, &failure);
            let after = goal.team.failed(&post.task, &post.agent, failure);
            (after == Ok(AfterFailure::TryAgain)).then_some(text)
        });
        match after.flatten().flatten() {
            Some(prompt) => Next::Prompt(prompt),
            None => Next::Close,
        }
    }

    fn give_up(&self, post: &Post, why: Why) -> Next {
        self.goals.change(&post.goal, |goal| {
            // Refused when the goal was stopped, which closed it already.
            let _ = goal.team.close(&post.task, &post.agent, why);
        });
        Next::Close
    }

    /// Waits until the team is not paused. `false` when the goal is over or
    /// the agent has no task any more.
    fn wait_while_paused(&self, post: &Post) -> bool {
        // Its next turn finds out that it was stopped.
        self.wait_to_go_on(post, |post| {
            self.agents.get(&post.root, &post.agent).is_none()
        })
    }

    /// The same, but also ends once `enough`.
    fn wait_to_go_on(&self, post: &Post, enough: impl Fn(&Post) -> bool) -> bool {
        loop {
            let seen = self.agents.changes().count();
            let state = self.goals.look(&post.goal, |goal| {
                let its = goal.team.work(&post.task).and_then(|work| work.agent());
                (its == Some(&post.agent), goal.team.paused().is_some())
            });
            match state {
                Some((true, paused)) if !paused || enough(post) => return true,
                Some((true, _)) => self.agents.changes().wait(seen, LONGEST_WAIT),
                _ => return false,
            }
        }
    }
}

fn again(plan: &collective::plan::Plan, task: &str, failure: &Failure) -> Option<String> {
    let task = plan.tasks.iter().find(|t| t.id == task)?;
    Some(try_again(task, failure))
}
