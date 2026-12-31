//! `team/*` JSON-RPC handlers on [`Supervisor`]: the user starts a team on a
//! plan and decides about its tasks (decision `0032`). Only a client of the
//! daemon's socket can send them, and no sandbox has that socket: an agent
//! can't approve a plan, accept work or ask for another agent.
//!
//! `supervisor_team_run` opens the agents and `supervisor_team_test` runs
//! the tests that judge them. `supervisor_team_decide` has what the user does
//! with a stuck task, and `supervisor_team_steer` with one agent.

use std::collections::BTreeMap;
use std::path::PathBuf;

use collective::plan::Plan;
use collective::team::areas::WantedArea;
use collective::team::{Team, TeamError, Why};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::hidden_chars::{show_hidden, show_hidden_lines};
use crate::lifetime::Kind;
use crate::supervisor::end::restarting;
use crate::supervisor::{
    INVALID_PARAMS, METHOD_NOT_FOUND, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::team_areas::areas_json;
use crate::team_goals::{Goal, NewGoal};
use crate::worktrees::WorktreeStore;

/// How every method here starts.
pub(crate) const TEAM_METHODS: &str = "team/";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamStartParams {
    repo_path: PathBuf,
    /// The agent of the config that every task gets.
    backend: String,
    /// The whole text of the plan the user approved.
    plan: String,
    #[serde(default)]
    max_tokens: Option<u64>,
    /// The area the user puts it in. The files of the tasks add others.
    #[serde(default)]
    area: Option<String>,
    /// The id of the task of the project's plan that it does.
    #[serde(default)]
    task: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AreasParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetAreasParams {
    repo_path: PathBuf,
    /// All of them: one that is not here goes.
    areas: Vec<WantedArea>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetPlacesParams {
    repo_path: PathBuf,
    /// The number of the place of each team, by its id.
    #[serde(default)]
    teams: BTreeMap<String, u32>,
    /// The same for goals.
    #[serde(default)]
    goals: BTreeMap<String, u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoalParams {
    goal: String,
    #[serde(default)]
    max_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ReadParams {
    #[serde(default)]
    goal: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TaskParams {
    pub goal: String,
    pub task: String,
}

#[derive(Deserialize)]
struct AnswerParams {
    goal: String,
    task: String,
    prompt: String,
}

impl Supervisor {
    pub(crate) fn dispatch_team(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "team/start" => self.handle_team_start(params),
            "team/plan" => self.handle_team_plan(params),
            "team/change" => self.handle_team_change(params),
            "team/undo" => self.handle_team_undo(params),
            "team/approve" => self.handle_team_approve(params),
            "team/refuse" => self.handle_team_refuse(params),
            "team/pause" => self.handle_team_pause(params),
            "team/go_on" => self.handle_team_go_on(params),
            "team/stop" => self.handle_team_stop(params),
            "team/read" => self.handle_team_read(params),
            "team/accept" => self.handle_team_accept(params),
            "team/pause_agent" => self.handle_team_pause_agent(params),
            "team/go_on_agent" => self.handle_team_go_on_agent(params),
            "team/stop_agent" => self.handle_team_stop_agent(params),
            "team/replace_agent" => self.handle_team_replace_agent(params),
            "team/write" => self.handle_team_write(params),
            "team/retry" => self.handle_team_retry(params),
            "team/change_task" => self.handle_team_change_task(params),
            "team/leave_out" => self.handle_team_leave_out(params),
            "team/use_fix" => self.handle_team_use_fix(params),
            "team/allow" => self.handle_team_allow(params),
            "team/answer" => self.handle_team_answer(params),
            "team/areas" => self.handle_team_areas(params),
            "team/suggest_areas" => self.handle_team_suggest_areas(params),
            "team/count_files" => self.handle_team_count_files(params),
            "team/set_areas" => self.handle_team_set_areas(params),
            "team/set_places" => self.handle_team_set_places(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// Checks the approved plan and starts its first tasks.
    fn handle_team_start(&self, params: Value) -> RpcResult {
        let req: TeamStartParams = parse_params(params)?;
        let refuse = |why: String| (INVALID_PARAMS, why);
        // The parser quotes the plan's own lines.
        let plan = Plan::from_toml(&req.plan)
            .map_err(|err| refuse(show_hidden_lines(&err.to_string())))?;
        let team = Team::new(plan).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
            refuse(lines.join("\n"))
        })?;
        self.agent_config(&req.backend)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        self.check_new_tests(&store, team.plan())?;
        self.check_stubs(&store, team.plan())?;
        self.check_plan_task(store.repo_root(), req.task.as_deref())?;
        let goal = self.goals.add(NewGoal {
            repo_root: store.repo_root().to_path_buf(),
            backend: req.backend,
            team,
            max_tokens: req.max_tokens,
            area: req.area,
        });
        let goal = goal.map_err(|err| refuse(err.to_string()))?;
        if req.task.is_some() {
            self.goals.change(&goal, |goal| goal.plan_task = req.task);
        }
        self.run_goal(&goal);
        Ok(json!({ "goal": goal }))
    }

    /// The areas of a project.
    fn handle_team_areas(&self, params: Value) -> RpcResult {
        let req: AreasParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        Ok(json!({ "areas": areas_json(&root, &self.goals.areas(&root)) }))
    }

    /// Ruvi picked the places of new cards on the project's map.
    fn handle_team_set_places(&self, params: Value) -> RpcResult {
        let req: SetPlacesParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let set = self.goals.set_places(&root, &req.teams, &req.goals);
        set.map_err(|why| (INVALID_PARAMS, why))?;
        Ok(json!({}))
    }

    /// The areas its code suggests. Nothing changes: the user has to send
    /// those they want.
    fn handle_team_suggest_areas(&self, params: Value) -> RpcResult {
        let req: AreasParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let suggestion = self.suggest_areas(&store);
        let suggestion = suggestion.map_err(|why| (WORKTREE_ERROR, show_hidden_lines(&why)))?;
        Ok(json!(suggestion))
    }

    /// Checks areas the user is still changing, and counts their files.
    /// Nothing changes.
    fn handle_team_count_files(&self, params: Value) -> RpcResult {
        let req: SetAreasParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let counts = self.count_area_files(&store, &req.areas);
        let counts = counts.map_err(|why| (WORKTREE_ERROR, show_hidden_lines(&why)))?;
        let counts =
            counts.map_err(|wrong| (INVALID_PARAMS, show_hidden_lines(&wrong.to_string())))?;
        Ok(json!(counts))
    }

    /// The user writes the areas of a project, or accepts suggested ones.
    fn handle_team_set_areas(&self, params: Value) -> RpcResult {
        let req: SetAreasParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let areas = self.goals.set_areas(&root, req.areas);
        let areas = areas.map_err(|why| (INVALID_PARAMS, show_hidden_lines(&why)))?;
        Ok(json!({ "areas": areas_json(&root, &areas) }))
    }

    /// Takes the teams back that the last daemon had. No agent works before
    /// the user goes on, unless this daemon takes the place of one that just
    /// retired.
    pub fn bring_teams_back(&self) {
        match self.goals.load(self.take_restart()) {
            Ok(goals) => goals.iter().for_each(|goal| self.run_goal(goal)),
            Err(err) => eprintln!("ruvi-harnessd: the saved teams are not read: {err}"),
        }
        self.await_plans();
    }

    /// Deletes the teams that did not change for `saved_chats_days`.
    pub fn tidy_teams(&self) {
        if let Err(err) = self.goals.tidy() {
            eprintln!("ruvi-harnessd: old teams are not deleted: {err}");
        }
    }

    pub(crate) fn change_goal<T>(
        &self,
        goal: &str,
        change: impl FnOnce(&mut Goal) -> T,
    ) -> Result<T, RpcError> {
        let changed = self.goals.change(goal, |goal| {
            if goal.is_over() {
                None
            } else {
                Some(change(goal))
            }
        });
        changed.flatten().ok_or_else(|| no_goal(goal))
    }

    fn handle_team_pause(&self, params: Value) -> RpcResult {
        const BY_THE_USER: &str = "you paused it";
        let req: GoalParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| goal.team.pause(BY_THE_USER))?;
        Ok(json!({}))
    }

    fn handle_team_go_on(&self, params: Value) -> RpcResult {
        let req: GoalParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| goal.go_on(req.max_tokens))?;
        Ok(json!({}))
    }

    /// Ends the goal and its agents. Their work stays for the user.
    fn handle_team_stop(&self, params: Value) -> RpcResult {
        let req: GoalParams = parse_params(params)?;
        let (root, agents) = self.change_goal(&req.goal, |goal| {
            goal.stop();
            let working = goal.working();
            for (task, agent) in &working {
                // Each has its task, so this cannot be refused.
                let _ = goal.team.close(task, agent, Why::Stopped);
            }
            (goal.repo_root.clone(), working)
        })?;
        for (_, agent) in agents {
            self.close_agent(&root, &agent);
        }
        Ok(json!({}))
    }

    /// Takes a finished goal, or all of them, off the list.
    fn handle_team_read(&self, params: Value) -> RpcResult {
        let req: ReadParams = parse_params(params)?;
        Ok(json!({ "read": self.goals.read(req.goal.as_deref()) }))
    }

    fn handle_team_accept(&self, params: Value) -> RpcResult {
        let req: TaskParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| goal.accept(&req.task))?
            .map_err(refused)?;
        Ok(json!({}))
    }

    /// The user asks for changes in a task under review: its agent opens
    /// again with its memory, and its test judges it again.
    fn handle_team_answer(&self, params: Value) -> RpcResult {
        let req: AnswerParams = parse_params(params)?;
        let look = |goal: &Goal| {
            let agent = goal.team.work(&req.task)?.in_review()?.to_owned();
            Some((goal.repo_root.clone(), agent))
        };
        let (root, agent) = self
            .goals
            .look(&req.goal, look)
            .ok_or_else(|| no_goal(&req.goal))?
            .ok_or_else(|| refused(TeamError::NotInReview))?;
        let busy = self.life.enter(Kind::Turn).ok_or_else(restarting)?;
        // The user may have its chat open.
        if self.agents.get(&root, &agent).is_none() {
            self.handle_chat_continue(json!({ "repoPath": root, "id": agent }))?;
        }
        let back = self.change_goal(&req.goal, |goal| {
            let back = goal.team.answer_review(&req.task).map(str::to_owned);
            back.inspect(|_| goal.hold(&req.task, &req.prompt))
        });
        match back {
            Ok(Ok(_)) => {
                self.work_on(&req.goal, &req.task, &agent, req.prompt, busy);
                Ok(json!({ "agent": agent }))
            }
            Ok(Err(err)) => Err(refused(err)),
            Err(err) => {
                self.close_agent(&root, &agent);
                Err(err)
            }
        }
    }
}

pub(crate) fn no_goal(id: &str) -> RpcError {
    let id = show_hidden(id);
    (INVALID_PARAMS, format!("no goal `{id}` that still runs"))
}

pub(crate) fn refused(err: TeamError) -> RpcError {
    (INVALID_PARAMS, err.to_string())
}
