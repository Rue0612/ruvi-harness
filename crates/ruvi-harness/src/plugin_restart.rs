//! `:harness restart`: ends the daemon now, so that an update or a change to
//! `config.toml` applies without waiting for the agents. Ruvi starts the next
//! one. It stops work in progress, so it asks first and says what stops.

use std::time::Duration;

use ruvi_plugin_sdk::protocol::{ConfirmChoice, Level, UiConfirmParams};
use serde_json::{Value, json};

use super::{Plugin, show};
use crate::confirm::{TITLE_LIMIT, choose};
use crate::daemon::{Daemon, DaemonClient};
use crate::usage::running_text;
use ruvi_plugin_sdk::tokio::host::Host;

const CANCEL: &str = "cancel";
const RESTART: &str = "restart";
/// The question stays until the user answers it.
const WAIT: Duration = Duration::from_secs(60 * 60);
const NOT_RUNNING: &str = "the harness's service is not running: it starts when you next use it";

impl Plugin {
    pub(super) fn restart(&self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let (daemon, host) = (session.daemon.clone(), self.host.clone());
        let runtime = tokio::runtime::Handle::current();
        tokio::spawn(async move {
            let asking = host.clone();
            let restarted =
                tokio::task::spawn_blocking(move || restart(&runtime, &asking, &daemon)).await;
            let told = restarted.unwrap_or_else(|err| Err(err.to_string()));
            match told {
                Ok(Some(done)) => show(&host, true, Level::Info, done).await,
                Ok(None) => {}
                Err(problem) => show(&host, true, Level::Warn, problem).await,
            }
        });
    }
}

/// Asks and restarts. Blocks on the daemon and on the user.
fn restart(
    runtime: &tokio::runtime::Handle,
    host: &Host,
    daemon: &Daemon,
) -> Result<Option<String>, String> {
    let client = DaemonClient::new(daemon).quiet();
    let listed = client
        .call("agent/list", &Value::Null)
        .map_err(|_| NOT_RUNNING.to_owned())?;
    let answer =
        choose(runtime, host, &question(&listed), WAIT).map_err(|problem| problem.status_text())?;
    if answer.choice.as_deref() != Some(RESTART) {
        return Ok(None);
    }
    // The daemon retires only with a Ruvi attached, which starts the next.
    daemon.attach();
    client
        .call("daemon/retire", &json!({ "now": true }))
        .map_err(|err| format!("the harness did not restart: {err}"))?;
    Ok(Some("restarting the harness".to_owned()))
}

/// Cancel is the answer of a stray key.
fn question(listed: &Value) -> UiConfirmParams {
    let none = listed["agents"].as_array().is_none_or(Vec::is_empty);
    let message = if none {
        "No agent is running.".to_owned()
    } else {
        format!(
            "This stops what these agents are doing right now:\n{}\n\n\
             Their worktrees and chats stay.",
            running_text(listed)
        )
    };
    let choice = |id: &str, label: &str, shortcut| ConfirmChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        shortcut,
    };
    UiConfirmParams {
        kind: ruvi_plugin_sdk::protocol::ConfirmKind::default(),
        title: ruvi_harnessd::backend::permission::cut_chars(
            "Restart the harness now?",
            TITLE_LIMIT,
        ),
        message,
        choices: vec![
            choice(CANCEL, "Cancel", Some('c')),
            choice(RESTART, "Restart now", None),
        ],
        cancel_id: Some(CANCEL.to_owned()),
        default_id: Some(CANCEL.to_owned()),
        approve_id: None,
        chat: None,
    }
}
