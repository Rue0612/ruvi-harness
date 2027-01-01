//! `plan/left`: how much is left of the user's plans (decision `0158`).
//!
//! **Safest:** each driver is asked in an empty zone, with no worktree and no
//! tools of the harness, its own sites and the agents' login. No turn runs.
//! The harness never reads the login: the provider's own program uses it.

use serde_json::{Value, json};

use crate::agents_launch::{LaunchError, egress_policy};
use crate::backend::BackendKind;
use crate::backend::plan_usage::PlanUsage;
use crate::bare_agent::BareAgent;
use crate::bare_zone::BareZone;
use crate::chats::now;
use crate::plan_left::PlanLeft;
use crate::supervisor::Supervisor;
use crate::supervisor_plan::{clock, renews_this_week};
use crate::worktrees::closed::delete;

/// Where the drivers are asked, under the data directory.
const PLAN_DIR: &str = "plan-left";

impl Supervisor {
    /// Answers `{ plans }`, one for each agent of the config whose provider
    /// has a plan. An agent nobody signed in for has none.
    pub(crate) fn handle_plan_left(&self) -> Value {
        let plans = self.last_plans.get(|| self.ask_for_plans());
        json!({ "plans": plans })
    }

    fn ask_for_plans(&self) -> Vec<PlanLeft> {
        let drivers = self.config.agents.iter();
        let drivers = drivers.filter(|(_, config)| config.kind == BackendKind::Driver);
        drivers
            .filter_map(|(id, _)| match self.plan_usage_of(id) {
                Ok(plan) => {
                    let now = now();
                    let renews = |at| renews_this_week(now, at);
                    Some(PlanLeft::of(id, &plan?, (now, clock(now)), renews))
                }
                Err(problem) => {
                    eprintln!("ruvi-harnessd: what is left of the plan of `{id}`: {problem}");
                    // Said as not known: silence would look like no plan.
                    let limits = Vec::new();
                    let name = id.clone();
                    let unknown = PlanUsage { name, limits };
                    Some(PlanLeft::of(id, &unknown, (now(), None), |_| String::new()))
                }
            })
            .collect()
    }

    fn plan_usage_of(&self, id: &str) -> Result<Option<PlanUsage>, String> {
        let config = self.agent_config(id).map_err(|(_, problem)| problem)?;
        let own_program = self.own_program.as_deref();
        let own_program = own_program.ok_or("there is no sandbox to start it in")?;
        let dir = self.collective.data_dir().join(PLAN_DIR);
        let sign_in = self.sign_in_of(id, &config);
        let asked = || {
            let (policy, secrets) = egress_policy(id, &config)?;
            let zone = BareZone::watched(&dir, policy, secrets.into())?;
            let mut agent =
                BareAgent::start((id, &config), (&dir, zone), sign_in.as_ref(), own_program)?;
            agent.backend.initialize()?;
            Ok(agent.backend.plan_usage()?)
        };
        let plan = match asked() {
            Err(LaunchError::NotSignedIn(_)) => Ok(None),
            asked => asked.map_err(|err| err.to_string()),
        };
        let _ = delete(&dir);
        plan
    }
}
