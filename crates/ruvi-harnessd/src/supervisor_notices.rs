//! `notice/*` on [`Supervisor`]: what the user wants to be told of (decision
//! `0097`). Only the user reaches the daemon's socket.

use serde_json::{Value, json};

use super::limits::not_changed;
use super::{INVALID_PARAMS, NOT_NOW, RpcResult, Supervisor, parse_params};
use crate::notices::Choice;

impl Supervisor {
    /// What the user is told of. Without teams there is nothing to tell.
    pub(crate) fn handle_notice_list(&self) -> RpcResult {
        if !self.config.teams {
            return Err((NOT_NOW, "teams are off".to_owned()));
        }
        Ok(json!(self.notices.get()))
    }

    /// Takes one choice. It counts at once, in every project.
    pub(crate) fn handle_notice_set(&self, params: Value) -> RpcResult {
        let choice: Choice = parse_params(params)?;
        if choice == (Choice::Failing { after: Some(0) }) {
            return Err((INVALID_PARAMS, "a test that never failed".to_owned()));
        }
        let set = self.notices.change(|saved| saved.choose(choice));
        set.map_err(|err| not_changed(&err))?;
        self.handle_notice_list()
    }
}
