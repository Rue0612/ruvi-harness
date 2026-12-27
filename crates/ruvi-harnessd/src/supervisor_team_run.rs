//! The agents of a team (decision `0032`): one thread for each goal opens an
//! agent for every task that is ready, up to the agent limit, and one for
//! each open agent gives it its task, has the test judge it and closes it.
//! No model takes part in any of this.
//!
//! Nobody watches these turns, so a tool that needs the user's yes is kept
//! for them, and its agent closes until they answered (decision `0049`).

use std::thread;
use std::time::Duration;

use collective::plan::Task;
use collective::team::{
    AfterFailure, AfterTurn, Failure, GoesBack, Why, brief, keep_contracts, start_map, try_again,
};
use ruvi_harness_sandbox::ExecutionMode;
use serde_json::json;

use crate::agents::AgentSlot;
use crate::chats::ChatKey;
use crate::lifetime::{Busy, Kind};
use crate::models::ModelUse;
use crate::shared::say;
use crate::supervisor::{
    NOT_SIGNED_IN, QUOTA_EXHAUSTED, RESTARTING, RpcError, SHARED_BUSY, Supervisor, WORKTREE_ERROR,
    err_code,
};
use crate::supervisor_agent::{AgentPromptParams, STOP_CANCELLED};
use crate::supervisor_team_ask::KeptForUser;
use crate::supervisor_team_contracts::Starting;
use crate::supervisor_team_test::Verdict;
use crate::supervisor_team_wait::Post;
use crate::team_goals::Goal;
use crate::worktrees::WorktreeStore;

/// Longest a thread here sleeps when nothing is told to change.
pub(crate) const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// What an agent hears when its team goes on after a pause that cut its turn.
const GO_ON: &str = "Your last turn was cut short. Go on with your task from where you stopped.";
const NO_QUOTA: &str = "the provider has no quota left";
const CANCELLED_TURN: &str = "you cancelled the turn of one of its agents";

/// How a turn of a team's agent ended.
enum Turn {
    /// The agent says it is done.
    Done,
    /// Cut short by something that is not the agent's fault.
    Cut(String),
    /// The agent can't go on.
    Over(Why),
    /// It did not start: the daemon makes place for another one.
    Held,
}

/// An agent to open.
enum Opens {
    /// One that closed and has to go on.
    Again(GoesBack),
    /// A new one, for this task.
    New(String),
}

/// What comes after a turn.
enum Next {
    Prompt(String),
    /// The test passed.
    Passed,
    /// It waits for the answers of the user or of other agents.
    Wait,
    Close,
}

impl Supervisor {
    /// Opens the agents of `goal` until it is over.
    pub(crate) fn run_goal(&self, goal: &str) {
        self.test_goal_together(goal);
        self.test_goal_with_others(goal);
        let (supervisor, goal) = (self.clone(), goal.to_owned());
        thread::spawn(move || {
            supervisor.bring_back(&goal);
            loop {
                // Counted first: a change while opening is seen again.
                let seen = supervisor.agents.changes().count();
                let Some(ready) = supervisor.goals.ready(&goal) else {
                    return;
                };
                let back = supervisor.goals.look(&goal, |goal| goal.team.going_back());
                let back = back.unwrap_or_default().into_iter().map(Opens::Again);
                for opens in back.chain(ready.into_iter().map(Opens::New)) {
                    let opened = match opens {
                        Opens::Again(back) => supervisor.open_again(&goal, &back),
                        Opens::New(task) => supervisor.open(&goal, &task),
                    };
                    match opened {
                        Ok(true) => {}
                        Ok(false) => break,
                        // It tries again after the wait.
                        Err((SHARED_BUSY, why)) => {
                            say(why);
                            break;
                        }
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
            let Some(busy) = self.life.wait_for_turn() else {
                return;
            };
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
                Err((SHARED_BUSY, why)) => say(why),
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
            let starting = Starting::of(&goal.team, task)?;
            let mut prompt = brief(&starting.plan, task)?;
            prompt.extend(goal.team.handed_over(task));
            let (root, backend) = (goal.repo_root.clone(), goal.backend.clone());
            Some((root, backend, starting, prompt))
        });
        let Some((root, backend, starting, prompt)) = known.flatten() else {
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
        // Only with a place: each entry keeps the daemon a while longer.
        let Some(busy) = self.life.enter(Kind::Turn) else {
            self.release_lease(lease_id);
            return Ok(false);
        };
        let mut code = None;
        let prepare = |worktree: &_| {
            code = Some(self.write_stubs(&store, worktree, &starting)?);
            self.leave_empty_test(&store, worktree, &starting.task.test.file)
        };
        let started = self.start_new(&store, (&backend, &config, model), lease_id, prepare);
        let (info, _) = started.inspect_err(|_| self.release_lease(lease_id))?;
        if let Ok(key) = ChatKey::new(store.repo_root(), &info.id) {
            self.mark_team(&key);
        }
        // It did nothing yet.
        let forget = || {
            self.close_agent(&root, &info.id);
            let _ = store.remove(&info.id, true);
        };
        let reviewed = code.as_ref().map_or(Ok(()), |code| {
            self.review_after_stubs(&store, &info.id, code)
        });
        reviewed.inspect_err(|_| forget())?;
        let prompt = prompt + &self.map_around(&store, &info.id, goal, task);
        let given = self.goals.start(goal, task, |goal| {
            // A contract may have changed after its stubs were written.
            let same = goal.team.plan().contracts == starting.plan.contracts;
            if !same || goal.team.start(task, &info.id).is_err() {
                return false;
            }
            goal.hold(task, &prompt);
            code.is_none_or(|code| goal.team.started_from(task, &info.id, code).is_ok())
        });
        if !given {
            // Paused or stopped meanwhile, or another goal took its turn.
            forget();
            return Ok(false);
        }
        self.work_on(goal, task, &info.id, prompt, busy);
        Ok(true)
    }

    /// Opens an agent again that has to go on after its work failed with that
    /// of others. `false` when there is no place for it now.
    fn open_again(&self, goal: &str, back: &GoesBack) -> Result<bool, RpcError> {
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
                Err((SHARED_BUSY, _)) => return Ok(false),
                Err((QUOTA_EXHAUSTED, _)) => {
                    return self.check_session_budgets().map(|()| false);
                }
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
    /// the task passes or the agent closes. `busy` keeps the daemon meanwhile.
    pub(crate) fn work_on(&self, goal: &str, task: &str, agent: &str, prompt: String, busy: Busy) {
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
            let mut busy = Some(busy);
            let mut next = Next::Prompt(prompt);
            while let Next::Prompt(prompt) = next {
                next = supervisor.turn_and_judge(&post, prompt, &mut busy);
            }
            supervisor.remove_test_tree(&post.root, &post.agent);
            supervisor.close_agent(&post.root, &post.agent);
            // Told once it closed: the user may ask for it again at once.
            supervisor.goals.change(&post.goal, |goal| match next {
                Next::Passed => {
                    // Refused when the user stopped it meanwhile.
                    let _ = goal.team.passed(&post.task, &post.agent);
                }
                Next::Wait => goal.team.park(&post.task, &post.agent),
                Next::Close | Next::Prompt(_) => {}
            });
        });
    }

    fn turn_and_judge(&self, post: &Post, prompt: String, busy: &mut Option<Busy>) -> Next {
        // Kept first: the daemon may end before the turn starts.
        self.goals
            .change(&post.goal, |goal| goal.hold(&post.task, &prompt));
        // A paused team starts no turn, so its limits hold.
        if !self.wait_while_paused(post, busy) {
            return Next::Close;
        }
        let Some(slot) = self.agents.get(&post.root, &post.agent) else {
            return self.give_up(post, Why::Stopped);
        };
        let brought = self.bring_contracts(&post.goal, &post.task, &post.root, &post.agent);
        if let Err(why) = brought {
            self.pause(&post.goal, &why);
            return Next::Prompt(prompt);
        }
        // Cut before it closed, or the daemon ended.
        let waits = |goal: &Goal| goal.team.waits_for_user(&post.task);
        if self.goals.look(&post.goal, waits) == Some(true) {
            return Next::Wait;
        }
        let letters = self.goals.change(&post.goal, |goal| {
            goal.team.starts_turn(&post.agent);
            goal.give_held(&post.task);
            goal.team.take_letters(&post.agent)
        });
        let prompt = match letters.flatten() {
            Some(letters) => format!("{letters}\n\n{prompt}"),
            None => prompt,
        };
        match self.team_turn(post, &slot, prompt.clone()) {
            Turn::Held => Next::Prompt(prompt),
            Turn::Over(why) => self.give_up(post, why),
            Turn::Cut(why) => {
                self.pause(&post.goal, &why);
                Next::Prompt(GO_ON.to_owned())
            }
            Turn::Done => self.after_turn(post, &slot, busy),
        }
    }

    /// What an agent does that says it is done: its test runs, unless
    /// something between the agents comes first.
    fn after_turn(&self, post: &Post, slot: &AgentSlot, busy: &mut Option<Busy>) -> Next {
        let after = self
            .goals
            .look(&post.goal, |goal| goal.team.after_turn(&post.task));
        match after.unwrap_or(AfterTurn::Judge) {
            AfterTurn::Judge => self.judge(post, slot, busy),
            AfterTurn::GoOn(prompt) => Next::Prompt(prompt),
            AfterTurn::Wait => Next::Wait,
            AfterTurn::Leave(why) => self.give_up(post, why),
            AfterTurn::Unanswered(failure, question) => self.failed(post, failure, |_, _| question),
        }
    }

    /// Runs one turn and counts what it spent.
    fn team_turn(&self, post: &Post, slot: &AgentSlot, prompt: String) -> Turn {
        let before = slot.spend().tokens();
        let turn = AgentPromptParams {
            images: Vec::new(),
            repo_path: post.root.clone(),
            id: post.agent.clone(),
            prompt,
            mode: Some(ExecutionMode::Build),
            confirm: true,
            cancelled: None,
            diagnostics: None,
            marked: Vec::new(),
        };
        let mut user = KeptForUser {
            goals: &self.goals,
            goal: &post.goal,
            agent: &post.agent,
        };
        let ended = self.run_turn(slot, turn, Some(&mut user));
        let spent = slot.spend().tokens().saturating_sub(before);
        self.goals.spent(&post.goal, &post.task, spent);
        if slot.proxy_killed() {
            return Turn::Over(Why::Unsafe);
        }
        if slot.is_stopped() {
            return Turn::Over(Why::Stopped);
        }
        match ended {
            Ok(out) if out.report.quota_exhausted.is_some() => Turn::Cut(NO_QUOTA.to_owned()),
            Ok(out) if out.report.stop_reason.as_deref() == Some(STOP_CANCELLED) => {
                Turn::Cut(CANCELLED_TURN.to_owned())
            }
            Ok(_) => Turn::Done,
            Err((RESTARTING, _)) => Turn::Held,
            Err(_) if slot.spend().refusal().is_some() => Turn::Over(Why::Limit),
            // The team goes on once the user signed in.
            Err((NOT_SIGNED_IN, why)) => Turn::Cut(why),
            Err((_, why)) if self.check_session_budgets().is_err() => Turn::Cut(why),
            Err(_) => Turn::Over(Why::Ended),
        }
    }

    /// Runs the test of the task, and tells the team how it went.
    fn judge(&self, post: &Post, slot: &AgentSlot, busy: &mut Option<Busy>) -> Next {
        let (failure, again): (_, fn(&Task, &Failure) -> String) = loop {
            match self.run_task_test(&post.goal, &post.task, slot) {
                Ok(Verdict::Passed) => return Next::Passed,
                Ok(Verdict::Failed(failure)) => break (failure, try_again),
                Ok(Verdict::Broken(failure)) => break (failure, keep_contracts),
                Err(_) if slot.is_stopped() => return self.give_up(post, Why::Stopped),
                Err(why) => {
                    self.pause(&post.goal, &why);
                    if !self.wait_while_paused(post, busy) {
                        return Next::Close;
                    }
                }
            }
        };
        self.failed(post, failure, again)
    }

    /// Counts a try. The agent goes on with what `again` says, unless it was
    /// the last one.
    fn failed(
        &self,
        post: &Post,
        failure: Failure,
        again: impl FnOnce(&Task, &Failure) -> String,
    ) -> Next {
        let after = self.goals.change(&post.goal, |goal| {
            let task = goal.team.plan().task(&post.task);
            let text = task.map(|task| again(task, &failure));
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
}
