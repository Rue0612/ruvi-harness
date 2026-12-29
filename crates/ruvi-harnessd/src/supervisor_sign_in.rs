//! `sign_in/*`: who the agents of the config are signed in as, and signing
//! them in and out (harness ADR `0058`).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::backend::BackendError;
use crate::backend::driver;
use crate::config_backends::BackendConfig;
use crate::peer::PeerAsk;
use crate::sign_in::{SignIn, SignInError};
use crate::sign_in_start::StartError;
use crate::supervisor::end::restarting;
use crate::supervisor::{
    AGENT_ERROR, CANCELLED, METHOD_NOT_FOUND, NOT_SIGNED_IN, RpcError, RpcResult, Supervisor,
    parse_params,
};

/// What every method of the sign-in starts with.
pub(crate) const SIGN_IN_METHODS: &str = "sign_in/";

/// Everything that the harness keeps a login for, and who is signed in.
const LIST: &str = "sign_in/list";
/// The code that the sign-in page shows, for a `sign_in/start` with `paste`.
const CODE: &str = "sign_in/code";
/// The daemon's notification with the page where the user signs in, sent while
/// `sign_in/start` runs.
pub const SIGN_IN_OPEN: &str = "sign_in/open";

#[derive(Deserialize)]
struct SignInParams {
    /// Name of the agent in the config.
    agent: String,
    /// Sign in with a code that the page shows, sent with `sign_in/code`.
    #[serde(default)]
    paste: bool,
}

#[derive(Deserialize)]
struct CodeParams {
    agent: String,
    code: String,
}

impl Supervisor {
    pub(crate) fn dispatch_sign_in(
        &self,
        method: &str,
        params: Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        if method == LIST {
            return Ok(json!({ "signIns": self.sign_ins() }));
        }
        if method == CODE {
            // Sent while `sign_in/start` runs, so it asks the driver nothing.
            let req: CodeParams = parse_params(params)?;
            let given = self.signing_in.code(&req.agent, &req.code);
            given.map_err(|problem| (AGENT_ERROR, problem))?;
            return Ok(json!({}));
        }
        let req: SignInParams = parse_params(params)?;
        let config = self.agent_config(&req.agent)?;
        let fail = |problem: String| (AGENT_ERROR, problem);
        let sign_in = self.sign_in_of(&req.agent, &config).ok_or_else(|| {
            let agent = &req.agent;
            fail(format!("the harness keeps no login for agent `{agent}`"))
        })?;
        match method.strip_prefix(SIGN_IN_METHODS) {
            Some("status") => {
                let account = sign_in.account().map_err(refused)?;
                Ok(json!({ "account": account }))
            }
            Some("start") => {
                let peer = peer.ok_or_else(|| fail("no client to open the page".to_owned()))?;
                let account = sign_in
                    .start(&self.signing_in, req.paste, &mut |page| {
                        peer.notify(SIGN_IN_OPEN, &json!({ "url": page }));
                    })
                    .map_err(|err| match err {
                        StartError::Cancelled => (CANCELLED, "cancelled".to_owned()),
                        StartError::Leaves => restarting(),
                        StartError::Failed(problem) => fail(problem),
                    })?;
                Ok(json!({ "account": account }))
            }
            Some("cancel") => {
                self.signing_in.cancel();
                Ok(json!({}))
            }
            Some("end") => {
                sign_in.end().map_err(refused)?;
                Ok(json!({ "account": null }))
            }
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// The agents of the config with a login that the harness keeps. A driver
    /// that isn't installed yet can't say it has one.
    fn sign_ins(&self) -> Vec<Value> {
        let of = |id: &String| {
            let config = self.agent_config(id).ok()?;
            let place = config.sign_in.as_ref()?;
            let sign_in = self.sign_in_of(id, &config)?;
            let account = sign_in.account();
            // Who is signed in needs no new site to look at the account. The
            // sites come first otherwise: without them the driver fails too.
            let signed_in = matches!(account, Ok(Some(_)));
            let missing = config.sites_to_list().filter(|_| !signed_in);
            let problem = account.as_ref().err().filter(|_| missing.is_none());
            Some(json!({
                "agent": id,
                "name": place.name,
                "program": place.program,
                "account": account.as_ref().ok(),
                "problem": problem.map(ToString::to_string),
                "missing": missing,
                "keptIn": sign_in.kept(),
                "pasteCode": place.paste_code,
            }))
        };
        self.config.agents.keys().filter_map(of).collect()
    }

    /// Why a turn of an agent of `backend` failed. When its login ended, and
    /// the harness keeps that login, the user only has to sign in again.
    pub(crate) fn turn_error(&self, backend: &str, err: &BackendError) -> RpcError {
        let ended =
            matches!(err, BackendError::RpcError { code, .. } if *code == driver::NOT_SIGNED_IN);
        let config = self.agent_config(backend).ok().filter(|_| ended);
        if config.is_some_and(|config| self.sign_in_of(backend, &config).is_some()) {
            let what = "ended: choose Sign-ins in :Harness";
            return (
                NOT_SIGNED_IN,
                format!("the sign-in of agent `{backend}` {what}"),
            );
        }
        (AGENT_ERROR, err.to_string())
    }

    /// The login that the harness keeps for `agent`, if it keeps one.
    pub(crate) fn sign_in_of(&self, agent: &str, config: &BackendConfig) -> Option<SignIn> {
        let own_program = self.own_program.as_deref()?;
        let data_dir = self.collective.data_dir();
        let sign_in = SignIn::new(&self.shared, data_dir, agent, config, own_program)?;
        Some(sign_in.kept_alive_by(&self.life))
    }
}

fn refused(why: SignInError) -> RpcError {
    match why {
        SignInError::Leaves => restarting(),
        SignInError::Failed(why) => (AGENT_ERROR, why),
    }
}
