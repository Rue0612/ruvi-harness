//! `review/words`: the agent that did the work explains every node of its
//! walkthrough, in one turn, and in one more what it left out (`docs/walkthrough-design.md` §5).

use std::collections::BTreeMap;
use std::path::PathBuf;

use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agents::AgentSlot;
use crate::explain::words::{Node, question, question_again, unexplained, words_of};
use crate::explain::{ExplanationStore, StoredExplanation};
use crate::registry::RepoIdentity;
use crate::review::hex;
use crate::spend::TurnUsage;
use crate::supervisor::leases::{TurnOutcome, turn_text};
use crate::supervisor::{
    REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_agent::{AgentPromptParams, ended_normally};
use crate::worktrees::WorktreeStore;

/// Versions the cache key: raised when what is stored under it changes.
const CACHE_SCHEME: &str = "words2";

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
    /// the turns cost, `null` without one.
    pub(crate) fn handle_review_words(&self, params: Value) -> RpcResult {
        let mut req: WordsParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        // The agent must not learn of the test that judged its work.
        if let Some(test) = self.goals.judged_by(store.repo_root(), &req.id) {
            req.nodes.retain(|node| !node.names(test.file.path()));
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
        let explained = self.explain_all(&slot, &req, prompt);
        self.close_if_idle(&slot);
        let (words, usage) = explained?;
        if !words.is_empty() && self.config.saved_chats_days > 0 {
            let entry = StoredExplanation {
                text: json!(words).to_string(),
                agent_id: slot.info.id.clone(),
                session_id: slot.session(),
            };
            if let Err(err) = cache.put(&key, &entry) {
                eprintln!("ruvi-harnessd: explanations not cached: {err}");
            }
        }
        Ok(json!({ "words": words, "turnUsage": usage.summary() }))
    }

    /// Asks `prompt`, and then once more about the nodes that got no text. What
    /// fails then loses nothing of the first answer.
    fn explain_all(
        &self,
        slot: &AgentSlot,
        req: &WordsParams,
        prompt: String,
    ) -> Result<(BTreeMap<String, String>, TurnUsage), RpcError> {
        let first = self.ask_for_words(slot, req, prompt)?;
        let mut usage = first.usage;
        let mut words = words_of(&turn_text(&first.report), &req.nodes, &slot.secrets);
        let missing = unexplained(&req.nodes, &words);
        // A turn that you cancelled, or that reached a limit, is the last one.
        let goes_on = ended_normally(&first.report) && first.quota_problem.is_none();
        if missing.is_empty() || !goes_on {
            return Ok((words, usage));
        }
        match self.ask_for_words(slot, req, question_again(&missing)) {
            Ok(again) => {
                usage.add_turn(&again.usage);
                let found = words_of(&turn_text(&again.report), &missing, &slot.secrets);
                words.extend(found);
            }
            Err((_, why)) => {
                eprintln!(
                    "ruvi-harnessd: {} parts not explained: {why}",
                    missing.len()
                );
            }
        }
        Ok((words, usage))
    }

    /// One turn in Plan mode, with every ask denied.
    fn ask_for_words(
        &self,
        slot: &AgentSlot,
        req: &WordsParams,
        prompt: String,
    ) -> Result<TurnOutcome, RpcError> {
        let turn = self.run_turn(
            slot,
            AgentPromptParams {
                repo_path: req.repo_path.clone(),
                id: req.id.clone(),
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
        )?;
        self.refuse_cut(slot, &turn)?;
        Ok(turn)
    }
}

/// The cache key of the answer to `prompt` about a review.
fn key(req: &WordsParams, prompt: &str) -> String {
    let parts = json!([CACHE_SCHEME, req.id, req.base, req.head, prompt]);
    hex(&Sha256::digest(parts.to_string()))
}
