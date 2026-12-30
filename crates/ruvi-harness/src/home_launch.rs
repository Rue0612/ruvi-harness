//! The text written in the home, on its way to a new agent and its chat
//! (harness decision `0022`).

use std::path::PathBuf;

use ruvi_harnessd::client::ClientError;

use crate::daemon::DaemonClient;
use ruvi_harnessd::supervisor::NOT_SIGNED_IN;
use ruvi_plugin_sdk::protocol::{InputRef, Level, UiInputRestoreParams, methods};
use serde_json::{Value, json};

use crate::chat::{self, Chats, Start, Target};
use crate::home::{Home, NO_AGENT_ERROR};
use crate::home_facts::{Place, told};
use ruvi_plugin_sdk::tokio::host::Host;

/// One text on its way to a new agent.
pub(crate) struct Launch {
    pub(crate) home: Home,
    pub(crate) host: Host,
    pub(crate) chats: Chats,
    pub(crate) tab: u64,
    pub(crate) input: u64,
    pub(crate) text: String,
}

impl Launch {
    /// Starts `agent`, or the one the daemon names now when it didn't answer
    /// before: it may be running since.
    pub(crate) async fn run(
        self,
        agent: Option<String>,
        root: PathBuf,
        place: Place,
        start: Start,
    ) {
        let socket = place.socket.clone();
        let agent = match agent {
            Some(agent) => agent,
            None => match self.home.ask(self.tab, place).await {
                Ok(Some(agent)) => agent,
                Ok(None) => return self.fail(NO_AGENT_ERROR.to_owned()),
                Err(problem) => return self.fail(problem),
            },
        };
        let (ask, daemon) = (
            json!({ "repoPath": root, "backend": agent }),
            socket.clone(),
        );
        let started = tokio::task::spawn_blocking(move || {
            DaemonClient::new(daemon)
                .call("agent/start", &ask)
                .map_err(|err| (told(&err), signed_out(&err)))
        })
        .await
        .unwrap_or_else(|err| Err((err.to_string(), false)));
        let info = match started {
            Ok(mut answer) => answer["agent"].take(),
            Err((problem, signed_out)) => {
                let (window, host) = (self.home.sign_ins.clone(), self.host.clone());
                self.fail(format!("{agent} did not start: {problem}"));
                if signed_out {
                    window.show(&host, socket, Some(&agent)).await;
                }
                return;
            }
        };
        let id = info["id"].as_str().unwrap_or_default().to_owned();
        let worktree = PathBuf::from(info["worktree"].as_str().unwrap_or_default());
        let target = Target {
            id: id.clone(),
            project_root: root,
            socket,
        };
        match chat::open(&self.host, &self.chats, target, worktree, start).await {
            Ok(chat) => self.send(chat).await,
            Err(err) => self.fail(format!(
                "{id} started, but its chat did not open: {}. Try :harness chat",
                err.message
            )),
        }
    }

    /// Sends the text in the box of the new `chat`, and closes the home.
    pub(crate) async fn send(self, chat: u64) {
        self.chats.send(&self.host, chat, &self.text, &[]);
        let close = json!({ "tab": self.tab });
        let _ = self
            .host
            .request::<_, Value>(methods::HOME_CLOSE, &close)
            .await;
    }

    /// Says why the text wasn't used, and puts it back in the box. With the
    /// home closed meanwhile, the reason is a message.
    pub(crate) fn fail(self, problem: String) {
        let shown = self.home.change(self.tab, |state| {
            state.did_not_start(&problem);
        });
        if shown {
            return self.give_back();
        }
        let host = self.host;
        tokio::spawn(async move {
            crate::plugin::show(&host, true, Level::Error, problem).await;
        });
    }

    pub(crate) fn give_back(self) {
        let params = UiInputRestoreParams {
            input: InputRef(self.input),
            text: self.text,
        };
        let host = self.host;
        tokio::spawn(async move {
            let _ = host
                .request::<_, Value>(methods::UI_INPUT_RESTORE, &params)
                .await;
        });
    }
}

/// Whether an agent only needs the user to sign in.
pub(crate) const fn signed_out(err: &ClientError) -> bool {
    matches!(err, ClientError::DaemonError { code, .. } if *code == NOT_SIGNED_IN)
}
