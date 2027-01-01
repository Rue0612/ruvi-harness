//! What the agents used: the logs of their chats, and `stats/list` (flight
//! recorder design).

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use collective::stats::log::{STATS_DIR, replay};
use serde_json::{Value, json};

use crate::agent_stats::AgentStats;
use crate::chat_stats::ChatStats;
use crate::chats::ChatKey;
use crate::supervisor::{CHAT_ERROR, RpcResult, Supervisor, err_code, parse_params};
use crate::supervisor_chats::ChatListParams;

impl Supervisor {
    /// The recorder of the agent of the chat `key`. It keeps nothing when
    /// chats are not saved.
    pub(crate) fn agent_stats(&self, key: &ChatKey) -> AgentStats {
        if self.config.saved_chats_days == 0 {
            return AgentStats::disabled();
        }
        AgentStats::open(&self.chats.stats_home(key), key.id())
    }

    /// The numbers of the project's chats, the one used last first.
    pub(crate) fn handle_stats_list(&self, params: Value) -> RpcResult {
        let req: ChatListParams = parse_params(params)?;
        let root = self.chat_root(&req.repo_path)?;
        let chats = self.chats.list(&root).map_err(err_code(CHAT_ERROR))?;
        let stats = chats.into_iter().filter_map(|chat| {
            let key = ChatKey::new(&root, &chat.id).ok()?;
            match replay(&self.chats.stats_home(&key), &chat.id) {
                Ok(log) => ChatStats::of(chat, &log),
                // One that can't be read must not hide the others.
                Err(err) => {
                    eprintln!("ruvi-harnessd: no numbers of chat `{}`: {err}", chat.id);
                    None
                }
            }
        });
        Ok(json!({ "chats": stats.collect::<Vec<_>>() }))
    }
}

/// Deletes the logs of versions that kept them apart from the chats, where
/// an id that came again went on with an old one. Nobody reads them, and they
/// go at the same age as chats.
pub(crate) fn forget_old_logs(data_dir: &Path, unused: Duration) {
    let Some(oldest) = SystemTime::now().checked_sub(unused) else {
        return;
    };
    let logs = fs::read_dir(data_dir.join(STATS_DIR)).into_iter().flatten();
    for log in logs.filter_map(Result::ok) {
        let used = log.metadata().and_then(|meta| meta.modified());
        if used.is_ok_and(|used| used < oldest) {
            let _ = fs::remove_file(log.path());
        }
    }
}

#[cfg(test)]
#[path = "supervisor_stats_tests.rs"]
mod tests;
