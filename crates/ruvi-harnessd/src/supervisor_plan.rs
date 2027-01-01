//! What happens when the plan of a provider runs out (decision `0075`): the
//! turn stops where it is, the user is asked once for all agents that use
//! the plan, and only their answer lets anything go on.

use std::thread;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::backend::{QuotaExhaustedEvent, TurnReport};
use crate::chats::now;
use crate::computer;
use crate::lifetime::Kind;
use crate::plan_limits::Answer;
use crate::spend::TurnUsage;
use crate::supervisor::leases::TurnOutcome;
use crate::supervisor::{
    INVALID_PARAMS, QUOTA_EXHAUSTED, RpcError, RpcResult, Supervisor, parse_params,
};
use crate::supervisor_agent::STOP_CANCELLED;
use crate::supervisor_team_run::LONGEST_WAIT;

/// Stop reason of a turn that the end of the plan cut, in both protocols.
const STOP_QUOTA: &str = "quota_exhausted";
/// Tells a time in the user's own zone.
const DATE_PROGRAM: &str = "date";
/// How `date` writes a time of the next hours, and a later one.
const TODAY: &str = "+at %H:%M";
const THIS_WEEK: &str = "+%a at %H:%M";
const CLOCK: &str = "+%H:%M";
const ANOTHER_DAY: &str = "+on %a %-d %b at %H:%M";
/// A time is told with its day from here on.
const DAY_SECS: u64 = 24 * 60 * 60;
/// From here on a day of the week could be the wrong one.
const WEEK_SECS: u64 = 7 * DAY_SECS;
const HOUR_SECS: u64 = 60 * 60;

#[derive(Deserialize)]
struct PlanAnswerParams {
    /// Name of the agent in the config.
    agent: String,
    answer: Answer,
}

/// A turn that may start.
pub(crate) struct MayStart {
    /// The user agreed to usage that costs money.
    extra_usage: bool,
    began: u64,
}

impl MayStart {
    pub(crate) const fn agreed(&self) -> bool {
        self.extra_usage
    }
}

impl Supervisor {
    /// The plans that ran out, for `agent/list`.
    pub(crate) fn list_plans(&self) -> Vec<Value> {
        let now = now();
        let plans = self.plans.all().into_iter();
        let listed = plans.map(|(agent, plan)| {
            let renewed = plan.has_renewed(now);
            json!({
                "name": self.plan_name(&agent),
                "agent": agent,
                "renews": plan.renews,
                "renewed": renewed,
                "reason": plan.reason,
                "extraUsage": plan.extra_usage && !renewed,
                "answer": plan.answer,
                "goals": plan.goals,
            })
        });
        listed.collect()
    }

    /// The goals, for `agent/list`. Those that wait for a plan say when they
    /// go on, short enough for a card of the map.
    pub(crate) fn list_goals(&self) -> Vec<Value> {
        let mut goals = self.goals.list();
        for (agent, plan) in self.plans.all() {
            let waits = plan.answer == Some(Answer::Wait);
            let Some(renews) = plan.renews.filter(|_| waits) else {
                continue;
            };
            let (words, name) = (self.pause_words(&agent), self.plan_name(&agent));
            let of_plan = |goal: &&mut Value| goal["paused"] == words.as_str();
            for goal in goals.iter_mut().filter(of_plan) {
                goal["paused"] = json!(format!("goes on {renews} ({name} plan)"));
            }
        }
        goals
    }

    /// What the driver of `agent` calls its AI, or else its name in the config.
    fn plan_name(&self, agent: &str) -> String {
        let place = self.agent_config(agent).ok().and_then(|c| c.sign_in);
        place.map_or_else(|| agent.to_owned(), |place| place.name)
    }

    /// The user says what to do about a plan that ran out.
    pub(crate) fn handle_plan_answer(&self, params: Value) -> RpcResult {
        let req: PlanAnswerParams = parse_params(params)?;
        let goals = self
            .plans
            .answer(&req.agent, req.answer, now())
            .map_err(|why| (INVALID_PARAMS, why.to_owned()))?;
        for goal in goals {
            self.go_on_after_plan(&goal, &req.agent);
        }
        if req.answer == Answer::Wait {
            self.await_plans();
        }
        self.agents.changes().tell();
        Ok(json!({}))
    }

    /// Whether a turn of `slot` may start. Otherwise what it ends with: going
    /// on would cost money, and the user did not agree to that.
    pub(crate) fn may_start(&self, slot: &AgentSlot) -> Result<MayStart, Box<TurnOutcome>> {
        let refused = |event| {
            Box::new(TurnOutcome {
                report: TurnReport {
                    session_id: slot.session(),
                    events: Vec::new(),
                    quota_exhausted: Some(event),
                    stop_reason: Some(STOP_QUOTA.to_owned()),
                },
                usage: TurnUsage::default(),
                quota_problem: None,
                images: Vec::new(),
                plan_is_out: true,
            })
        };
        self.plan_allows(&slot.info.backend).map_err(refused)
    }

    /// Whether the plan of the agent `backend` lets a turn start, or else what
    /// the provider said when it ran out.
    pub(crate) fn plan_allows(&self, backend: &str) -> Result<MayStart, QuotaExhaustedEvent> {
        let now = now();
        let Some(event) = self.plans.refusal(backend, now) else {
            return Ok(MayStart {
                extra_usage: self.plans.allows_extra(backend, now),
                began: now,
            });
        };
        self.agents.changes().tell();
        Err(event)
    }

    /// Keeps what a turn tells about the plan. Returns whether the end of the
    /// plan cut it.
    pub(crate) fn note_plan(&self, backend: &str, report: &TurnReport, started: &MayStart) -> bool {
        let stop = report.stop_reason.as_deref();
        let Some(event) = &report.quota_exhausted else {
            if stop != Some(STOP_CANCELLED) {
                self.plans.worked(backend, started.began, now());
                self.agents.changes().tell();
            }
            return false;
        };
        let now = now();
        let renews = event.retry_after_secs.map(|secs| renews(now, secs));
        let had_extra = started.extra_usage;
        self.plans.ran_out(backend, event, (now, renews), had_extra);
        self.agents.changes().tell();
        was_cut(event, stop)
    }

    /// Pauses the team of `goal` until the user answers for the plan of
    /// `agent`, which every goal on that plan shares.
    pub(crate) fn pause_for_plan(&self, goal: &str, agent: &str) {
        let words = self.pause_words(agent);
        self.goals.change(goal, |goal| {
            // One that the user paused stays theirs.
            if goal.team.paused().is_none() {
                goal.team.pause(&words);
            }
        });
        if !self.plans.holds(agent, goal) {
            self.go_on_after_plan(goal, agent);
        }
        self.agents.changes().tell();
    }

    /// Fails for a `turn` that the end of the plan cut: what it says is not
    /// whole.
    pub(crate) fn refuse_cut(&self, slot: &AgentSlot, turn: &TurnOutcome) -> Result<(), RpcError> {
        if turn.plan_is_out {
            return Err((QUOTA_EXHAUSTED, self.pause_words(&slot.info.backend)));
        }
        Ok(())
    }

    pub(crate) fn pause_words(&self, agent: &str) -> String {
        format!("{} has no usage left", self.plan_name(agent))
    }

    /// Lets the team of `goal` go on, unless something else paused it.
    fn go_on_after_plan(&self, goal: &str, agent: &str) {
        let words = self.pause_words(agent);
        self.goals.change(goal, |goal| {
            if goal.team.paused() == Some(words.as_str()) {
                goal.go_on(None);
            }
        });
    }

    fn go_on_when_renewed(&self, now: u64) {
        // Looked at first: work would keep a daemon that nobody uses.
        if !self.plans.all().values().any(|plan| plan.is_due(now)) {
            return;
        }
        // A daemon that leaves changes no goal, so the next one does it.
        let Some(_busy) = self.life.enter(Kind::Quick) else {
            return;
        };
        for (agent, goals) in self.plans.renewed(now) {
            for goal in goals {
                self.go_on_after_plan(&goal, &agent);
            }
            self.agents.changes().tell();
        }
    }

    /// Lets agents go on once the plan renews that they wait for. The clock on
    /// the wall counts, so a computer that slept is not late.
    pub(crate) fn await_plans(&self) {
        if !self.plans.start_awaiting() {
            return;
        }
        let supervisor = self.clone();
        thread::spawn(move || {
            let changes = supervisor.agents.changes();
            while supervisor.plans.keep_awaiting() {
                let seen = changes.count();
                supervisor.go_on_when_renewed(now());
                changes.wait(seen, LONGEST_WAIT);
            }
        });
    }
}

/// Whether the plan's end cut the turn that told `event`. One that only came
/// close to costing money may have ended well.
fn was_cut(event: &QuotaExhaustedEvent, stop: Option<&str>) -> bool {
    match stop {
        Some(STOP_QUOTA) => true,
        Some(STOP_CANCELLED) => false,
        _ => !event.extra_usage,
    }
}

/// The time `secs` after `now` in the user's zone.
fn renews(now: u64, secs: u64) -> String {
    let format = if secs < DAY_SECS { TODAY } else { ANOTHER_DAY };
    renews_as(now, secs, format)
}

/// Like [`renews`], in fewer words: for a time in the next days.
pub(crate) fn renews_this_week(now: u64, at: u64) -> String {
    let secs = at.saturating_sub(now);
    let format = match secs {
        ..DAY_SECS => TODAY,
        DAY_SECS..WEEK_SECS => THIS_WEEK,
        _ => ANOTHER_DAY,
    };
    renews_as(now, secs, format)
}

/// The time `at` on the user's clock.
pub(crate) fn clock(at: u64) -> Option<String> {
    local_time(DATE_PROGRAM, at, CLOCK)
}

fn renews_as(now: u64, secs: u64, format: &str) -> String {
    local_time(DATE_PROGRAM, now.saturating_add(secs), format).unwrap_or_else(|| {
        let hours = secs.div_ceil(HOUR_SECS);
        format!("in about {hours} h")
    })
}

/// The time `at`, in seconds since 1970, as `date` writes it. The standard
/// library doesn't know the user's zone.
fn local_time(date: &str, at: u64, format: &str) -> Option<String> {
    let mut command = computer::program(date).ok()?;
    if cfg!(target_os = "linux") {
        command.arg("-d").arg(format!("@{at}"));
    } else {
        command.arg("-r").arg(at.to_string());
    }
    let out = command.arg(format).env("LC_ALL", "C").output().ok()?;
    let time = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !time.is_empty()).then_some(time)
}

#[cfg(test)]
#[path = "supervisor_plan_tests.rs"]
mod tests;
