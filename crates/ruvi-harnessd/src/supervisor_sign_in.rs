//! `sign_in/*`: who the agents of the config are signed in as, and signing
//! them in and out (harness ADR `0058`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::backend::BackendError;
use crate::backend::driver;
use crate::config_backends::BackendConfig;
use crate::peer::PeerAsk;
use crate::sign_in::{Account, SignIn, SignInError};
use crate::sign_in_start::StartError;
use crate::supervisor::end::restarting;
use crate::supervisor::{
    AGENT_ERROR, CANCELLED, CONVERSATION_LOST, METHOD_NOT_FOUND, NOT_SIGNED_IN, RpcError,
    RpcResult, Supervisor, parse_params,
};

/// What every method of the sign-in starts with.
pub(crate) const SIGN_IN_METHODS: &str = "sign_in/";

/// Why a turn failed whose conversation the provider no longer has.
const LOST: &str = "the AI no longer has this conversation";
/// Everything that the harness keeps a login for, and who is signed in.
const LIST: &str = "sign_in/list";
/// The code that the sign-in page shows, for a `sign_in/start` with `paste`.
const CODE: &str = "sign_in/code";
/// Maximum number of agent sign-in probes run concurrently during `sign_in/list`.
const MAX_CONCURRENT_SIGN_IN_PROBES: usize = 4;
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
        self.sign_ins_with(SignIn::account)
    }

    fn sign_ins_with<F>(&self, probe: F) -> Vec<Value>
    where
        F: Fn(&SignIn) -> ProbeResult + Sync,
    {
        let entries: Vec<SignInEntry<'_>> = self
            .config
            .agents
            .keys()
            .filter_map(|id| self.resolve_sign_in_entry(id))
            .collect();
        let accounts = probe_entries(&entries, &probe);
        entries
            .into_iter()
            .zip(accounts)
            .map(|(entry, account)| {
                // Who is signed in needs no new site to look at the account. The
                // sites come first otherwise: without them the driver fails too.
                let signed_in = matches!(account, Ok(Some(_)));
                let missing = entry.missing.filter(|_| !signed_in);
                let problem = account.as_ref().err().filter(|_| missing.is_none());
                json!({
                    "agent": entry.id,
                    "name": entry.name,
                    "program": entry.program,
                    "account": account.as_ref().ok(),
                    "problem": problem.map(ToString::to_string),
                    "missing": missing,
                    "keptIn": entry.sign_in.kept(),
                    "pasteCode": entry.paste_code,
                })
            })
            .collect()
    }

    fn resolve_sign_in_entry<'a>(&self, id: &'a str) -> Option<SignInEntry<'a>> {
        let config = self.agent_config(id).ok()?;
        let place = config.sign_in.as_ref()?;
        let sign_in = self.sign_in_of(id, &config)?;
        let missing = config
            .sites_to_list()
            .map(|sites| sites.into_iter().cloned().collect());
        Some(SignInEntry {
            id,
            name: place.name.clone(),
            program: place.program.clone(),
            paste_code: place.paste_code,
            sign_in,
            missing,
        })
    }

    /// Why a turn of an agent of `backend` failed. When its login ended, and
    /// the harness keeps that login, the user only has to sign in again.
    pub(crate) fn turn_error(&self, backend: &str, err: &BackendError) -> RpcError {
        if matches!(err, BackendError::ConversationLost(_)) {
            return (CONVERSATION_LOST, LOST.to_owned());
        }
        let ended =
            matches!(err, BackendError::RpcError { code, .. } if *code == driver::NOT_SIGNED_IN);
        let config = self.agent_config(backend).ok().filter(|_| ended);
        if config.is_some_and(|config| self.sign_in_of(backend, &config).is_some()) {
            let what = "ended: run :Harness sign-in";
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

struct SignInEntry<'a> {
    id: &'a str,
    name: String,
    program: String,
    paste_code: bool,
    sign_in: SignIn,
    missing: Option<Vec<String>>,
}

type ProbeResult = Result<Option<Account>, SignInError>;

/// Probes resolved sign-in entries in parallel up to [`MAX_CONCURRENT_SIGN_IN_PROBES`],
/// preserving input order.
fn probe_entries<F>(entries: &[SignInEntry<'_>], probe: &F) -> Vec<ProbeResult>
where
    F: Fn(&SignIn) -> ProbeResult + Sync,
{
    if entries.len() <= 1 {
        return entries.iter().map(|entry| probe(&entry.sign_in)).collect();
    }
    let mut accounts: Vec<ProbeResult> = (0..entries.len()).map(|_| Ok(None)).collect();
    let workers = entries.len().min(MAX_CONCURRENT_SIGN_IN_PROBES);
    let next = AtomicUsize::new(0);
    let batches: Vec<Vec<(usize, ProbeResult)>> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(entry) = entries.get(index) else {
                            break;
                        };
                        done.push((index, probe(&entry.sign_in)));
                    }
                    done
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    for batch in batches {
        for (index, account) in batch {
            accounts[index] = account;
        }
    }
    accounts
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::config::HarnessConfig;
    use crate::config_agents::AgentConfig;
    use crate::trusted_config::HARNESS_PLUGIN_NAME;

    const LOGIN_HOST: &str = "login.example.com";
    /// Longest anything here may take on a busy machine.
    const LONGEST: Duration = Duration::from_secs(60);

    fn install_sidecar(sidecars: &Path, id: &str, url: &str) {
        let dir = sidecars.join(HARNESS_PLUGIN_NAME).join(id);
        fs::create_dir_all(dir.join("source")).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(
            dir.join("installed.toml"),
            format!("url = \"{url}\"\nexecutable = \"driver\"\n"),
        )
        .unwrap();
        fs::write(
            dir.join("source/ruvi-sidecar.toml"),
            format!(
                "[driver.sign_in]\n\
                 name = \"{id} Account\"\n\
                 program = \"{id} CLI\"\n\
                 dir_env = \"TOOL_DIR\"\n\
                 file = \"login\"\n\
                 target = \".tool/login\"\n\
                 hosts = [\"{LOGIN_HOST}\"]\n"
            ),
        )
        .unwrap();
        fs::write(dir.join("bin/driver"), "#!/bin/sh\n").unwrap();
    }

    fn supervisor_with_agents(tmp: &Path, agents: &[(&str, bool)]) -> Supervisor {
        let sidecars = tmp.join("sidecars");
        let mut config = HarnessConfig::default();
        for &(id, has_host) in agents {
            let url = format!("https://example.invalid/{id}");
            install_sidecar(&sidecars, id, &url);
            let hosts: Vec<&str> = if has_host { vec![LOGIN_HOST] } else { vec![] };
            let agent: AgentConfig = serde_json::from_value(json!({
                "kind": "driver",
                "url": url,
                "version": "0.1",
                "sites": hosts,
            }))
            .unwrap();
            config.agents.insert(id.to_owned(), agent);
        }
        Supervisor::with_config(tmp.join("data"), config).with_sidecars_dir(sidecars)
    }

    #[test]
    fn sign_ins_probes_in_parallel_preserves_order_and_reports_missing_sites() {
        let tmp = tempfile::tempdir().unwrap();
        let supervisor = supervisor_with_agents(
            tmp.path(),
            &[
                ("gamma", true),
                ("alpha", true),
                ("missing-site", false),
                ("beta", true),
            ],
        );
        let (probed, all_there) = (Mutex::new(0), Condvar::new());
        let list = supervisor.sign_ins_with(|sign_in| {
            // Each waits for the others, which one after another never come.
            let mut there = probed.lock().unwrap();
            *there += 1;
            all_there.notify_all();
            let wait = all_there.wait_timeout_while(there, LONGEST, |there| *there < 4);
            assert!(!wait.unwrap().1.timed_out(), "not in parallel");
            let name = sign_in
                .dir()
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            if name == "agent-missing-site" {
                return Err(SignInError::Failed("site not allowed".to_owned()));
            }
            Ok(Some(Account {
                name: Some(name),
                plan: Some("pro".to_owned()),
                ends_at: None,
            }))
        });
        assert_eq!(probed.into_inner().unwrap(), 4);

        let ids: Vec<&str> = list
            .iter()
            .map(|item| item["agent"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["alpha", "beta", "gamma", "missing-site"]);
        assert_eq!(list[0]["account"]["name"], "agent-alpha");
        assert_eq!(list[1]["account"]["name"], "agent-beta");
        assert_eq!(list[2]["account"]["name"], "agent-gamma");
        assert!(list[3]["account"].is_null());
        assert!(list[3]["problem"].is_null());
        assert_eq!(list[3]["missing"], json!([LOGIN_HOST]));
    }

    #[test]
    fn sign_ins_bounds_concurrent_probes() {
        let tmp = tempfile::tempdir().unwrap();
        let supervisor = supervisor_with_agents(
            tmp.path(),
            &[
                ("a1", true),
                ("a2", true),
                ("a3", true),
                ("a4", true),
                ("a5", true),
                ("a6", true),
            ],
        );
        let in_flight = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);

        let list = supervisor.sign_ins_with(|_| {
            let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(80));
            in_flight.fetch_sub(1, Ordering::SeqCst);
            Ok(None)
        });

        assert_eq!(list.len(), 6);
        let max_seen = peak.load(Ordering::SeqCst);
        assert!(
            (2..=MAX_CONCURRENT_SIGN_IN_PROBES).contains(&max_seen),
            "expected 2..={MAX_CONCURRENT_SIGN_IN_PROBES} concurrent probes, saw {max_seen}"
        );
    }
}
