//! What a driver says about the agents' own sign-in, in the `[driver.sign_in]`
//! table of its `ruvi-sidecar.toml` (harness ADR `0058`).

use std::path::{Component, Path};

use ruvi_harness_sandbox::EgressHost;
use serde::{Deserialize, Serialize};

use crate::config_backends::{BackendConfig, BackendConfigError};

/// How the driver's program keeps the login it makes with `sign-in`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInConfig {
    /// Whose account it is, for the user, such as `Claude`.
    pub name: String,
    /// The program that signs in and keeps the login, such as `Claude Code`.
    pub program: String,
    /// Variable that tells the program the directory of its login.
    pub dir_env: String,
    /// File of that directory an agent needs, by name.
    pub file: String,
    /// Where the agent finds it, inside its home.
    pub target: String,
    /// Hosts that only the sign-in reaches, never an agent. They open
    /// nothing by themselves: the user lists them in the agent's table.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// The driver has the step `sign-in start-code`, which reads from its
    /// input the code that the sign-in page shows (harness ADR `0096`).
    #[serde(default)]
    pub paste_code: bool,
}

impl BackendConfig {
    /// Checks the driver's sign-in table, if it has one.
    pub(crate) fn validate_sign_in(&self, id: &str) -> Result<(), BackendConfigError> {
        let Some(sign_in) = &self.sign_in else {
            return Ok(());
        };
        if self.env.contains_key(&sign_in.dir_env) || !is_variable(&sign_in.dir_env) {
            return Err(BackendConfigError::ReservedEnv {
                id: id.to_owned(),
                key: sign_in.dir_env.clone(),
            });
        }
        let mut name = Path::new(&sign_in.file).components();
        if !matches!(
            (name.next(), name.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Err(BackendConfigError::BadTarget {
                id: id.to_owned(),
                target: sign_in.file.clone(),
            });
        }
        parse_hosts(id, &sign_in.hosts).map(drop)
    }

    /// The hosts an agent reaches: the listed ones, without those that only
    /// the sign-in uses.
    pub(crate) fn agent_hosts(&self, id: &str) -> Result<Vec<EgressHost>, BackendConfigError> {
        let mut hosts = self.parsed_sites(id)?;
        if let Some(sign_in) = &self.sign_in {
            let kept = parse_hosts(id, &sign_in.hosts)?;
            hosts.retain(|host| !kept.contains(host));
        }
        Ok(hosts)
    }

    /// Why the agent can't start, when the user doesn't list a site that its
    /// driver says it needs.
    pub(crate) fn check_agent_sites(&self, id: &str) -> Result<(), String> {
        match self.missing(&self.needed_sites).first() {
            Some(site) => Err(format!(
                "agent `{id}` can't work without the site `{site}`. {}",
                self.how_to_open(id, &self.missing(&self.needed_sites))
            )),
            None => Ok(()),
        }
    }

    /// Why nobody can sign in, when the user doesn't list a site for that.
    pub(crate) fn check_sign_in_sites(&self, id: &str) -> Result<(), String> {
        match self.missing(self.sign_in_sites()).first() {
            Some(site) => Err(format!(
                "agent `{id}` signs in at `{site}`. {}",
                self.how_to_open(id, &self.missing_sites())
            )),
            None => Ok(()),
        }
    }

    /// The value of `sites` that lets the user sign in and the agent work,
    /// when the one in the config doesn't.
    pub(crate) fn sites_to_list(&self) -> Option<Vec<&String>> {
        let missing = self.missing_sites();
        (!missing.is_empty()).then(|| self.sites.iter().chain(missing).collect())
    }

    fn sign_in_sites(&self) -> &[String] {
        self.sign_in.as_ref().map_or(&[], |sign_in| &sign_in.hosts)
    }

    fn missing_sites(&self) -> Vec<&String> {
        let mut missing = self.missing(&self.needed_sites);
        for site in self.missing(self.sign_in_sites()) {
            if !missing.contains(&site) {
                missing.push(site);
            }
        }
        missing
    }

    fn missing<'a>(&self, needed: &'a [String]) -> Vec<&'a String> {
        let missing = needed.iter().filter(|site| !self.sites.contains(site));
        missing.collect()
    }

    /// Ruvi reads the list only when it starts the harness.
    fn how_to_open(&self, id: &str, missing: &[&String]) -> String {
        let sites = self.sites.iter().chain(missing.iter().copied());
        let sites: Vec<String> = sites.map(|site| format!("\"{site}\"")).collect();
        format!(
            "To open it, write `sites = [{}]` in [plugin.ruvi-harness.config.agents.{id}] of \
             config.toml. The harness restarts by itself once no agent works; `:Harness restart` \
             does it now, and stops the agents at work",
            sites.join(", ")
        )
    }
}

/// Parses `hosts` of agent `id`.
pub(crate) fn parse_hosts(
    id: &str,
    hosts: &[String],
) -> Result<Vec<EgressHost>, BackendConfigError> {
    let parse = |host: &String| {
        EgressHost::parse(host).map_err(|err| BackendConfigError::BadHost {
            id: id.to_owned(),
            host: host.clone(),
            reason: err.to_string(),
        })
    };
    hosts.iter().map(parse).collect()
}

/// Whether the harness lets a driver name this variable: a plain name, and
/// none of those the harness or the loader of programs reads.
fn is_variable(name: &str) -> bool {
    let plain = |ch: char| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_';
    name.ends_with("_DIR") && !name.starts_with("LD_") && name.chars().all(plain)
}

#[cfg(test)]
#[path = "config_sign_in_tests.rs"]
mod tests;
