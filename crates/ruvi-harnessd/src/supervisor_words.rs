//! `review/words`: the agent that did the work explains every node of its
//! walkthrough, in one turn (`docs/walkthrough-design.md` §5).

use std::collections::BTreeMap;
use std::path::PathBuf;

use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::explain::words::{Node, question, words_of};
use crate::explain::{ExplanationStore, StoredExplanation};
use crate::registry::RepoIdentity;
use crate::review::hex;
use crate::supervisor::leases::turn_text;
use crate::supervisor::{
    REVIEW_ERROR, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_agent::AgentPromptParams;
use crate::worktrees::WorktreeStore;

/// Versions the cache key: raised when what is stored under it changes.
const CACHE_SCHEME: &str = "words1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WordsParams {
    repo_path: PathBuf,
    /// The agent that did the work: only its session knows why it changed
    /// what it did, so a saved chat goes on for this.
    id: String,
    /// The commits of the review.
    base: String,
    head: String,
    nodes: Vec<Node>,
    /// Answers only from the cache, so it costs nothing.
    #[serde(default)]
    kept_only: bool,
}

impl Supervisor {
    /// Answers `{ words, turnUsage }`: the text of each node by id, and what
    /// the turn cost, `null` without one. The turn is in Plan mode, with
    /// every ask denied.
    pub(crate) fn handle_review_words(&self, params: Value) -> RpcResult {
        let mut req: WordsParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // The agent must not learn of the test that judged its work. A node
        // without a file may still have its path in the id.
        if let Some(test) = self.goals.judged_by(store.repo_root(), &req.id) {
            let test = test.file.path();
            req.nodes.retain(|node| {
                node.path.as_deref() != Some(test)
                    && !node.id.contains(test)
                    && !node.title.contains(test)
            });
        }
        let repo = RepoIdentity::resolve(&req.repo_path).map_err(err_code(REVIEW_ERROR))?;
        let cache = ExplanationStore::new(self.collective.data_dir(), &repo.repo_id);
        let prompt = question(&req.nodes);
        let key = key(&req, &prompt);
        let kept = cache
            .get(&key)
            .and_then(|kept| serde_json::from_str::<BTreeMap<String, String>>(&kept.text).ok());
        if let Some(words) = kept {
            return Ok(json!({ "words": words, "turnUsage": null }));
        }
        if req.kept_only || req.nodes.is_empty() {
            return Ok(json!({ "words": {}, "turnUsage": null }));
        }
        let (slot, _) = self.slot_to_explain(&store, &req.repo_path, &req.id)?;
        let turn = self.run_turn(
            &slot,
            AgentPromptParams {
                repo_path: req.repo_path,
                id: req.id,
                prompt,
                mode: Some(ExecutionMode::Plan),
                confirm: false,
                keep: false,
                cancelled: None,
                message: None,
                diagnostics: None,
                marked: Vec::new(),
                goal: None,
                images: Vec::new(),
            },
            None,
        );
        self.close_if_idle(&slot);
        let turn = turn?;
        self.refuse_cut(&slot, &turn)?;
        let words = words_of(&turn_text(&turn.report), &req.nodes, &slot.secrets);
        if !words.is_empty() && self.config.saved_chats_days > 0 {
            let entry = StoredExplanation {
                text: json!(words).to_string(),
                agent_id: slot.info.id.clone(),
                session_id: slot.info.session_id.clone(),
            };
            if let Err(err) = cache.put(&key, &entry) {
                eprintln!("ruvi-harnessd: explanations not cached: {err}");
            }
        }
        Ok(json!({ "words": words, "turnUsage": turn.usage.summary() }))
    }
}

/// The cache key of the answer to `prompt` about a review.
fn key(req: &WordsParams, prompt: &str) -> String {
    let parts = json!([CACHE_SCHEME, req.id, req.base, req.head, prompt]);
    hex(&Sha256::digest(parts.to_string()))
}
