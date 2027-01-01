//! `review/explain` and `review/explain_cancel`: an on-demand explanation of
//! one walkthrough node, answered by the agent that made the change
//! (`docs/walkthrough-design.md` §5 and §6).
//!
//! The question waits for the agent's current turn to end (Rue, 2026-12-19:
//! no second session), and can be cancelled until then. It runs in Plan
//! mode with every tool ask denied, its answer is checked before anyone sees
//! it, and a plain explanation is cached on disk by what it depends on.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::graph::{EdgeKind, NodeId, SymbolGraph};
use collective::cartography::symbol::SymbolKind;
use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agents::AgentSlot;
use crate::chats::ChatKey;
use crate::explain::{
    ExplanationStore, KeyParts, PendingExplain, Question, StoredExplanation, cache_key, lines_of,
    prompt, sanitize,
};
use crate::git_reader::{BlobRead, ObjectId, ObjectReader};
use crate::registry::RepoIdentity;
use crate::review::hex;
use crate::supervisor::leases::turn_text;
use crate::supervisor::{
    INVALID_PARAMS, REVIEW_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::supervisor_agent::AgentPromptParams;
use crate::walkthrough::node_of;
use crate::worktrees::WorktreeStore;

/// Why the agent can't explain the test that judged its work.
const HIDDEN_TEST: &str = "this test judged the agent's work, and the agent must not see it";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExplainParams {
    repo_path: PathBuf,
    /// The agent that made the change.
    id: String,
    base: String,
    head: String,
    path: String,
    qualname: String,
    kind: SymbolKind,
    /// The node's title and facts, as the walkthrough shows them.
    title: String,
    facts: String,
    /// The user's question; `None` asks for a plain explanation.
    #[serde(default)]
    question: Option<String>,
    /// The caller's id for this request, for `review/explain_cancel`.
    request: String,
}

#[derive(Deserialize)]
struct CancelParams {
    request: String,
}

/// One side of the explained symbol.
struct Side {
    hash: String,
    text: String,
}

impl Supervisor {
    /// Answers `{ text, cached }`, or fails with `CANCELLED` when the user
    /// cancelled the question before the agent's turn ended.
    pub(crate) fn handle_review_explain(&self, params: Value) -> RpcResult {
        let req: ExplainParams = parse_params(params)?;
        // Registered before the slow preparation (Zone C reads, indexing), so
        // a cancel that arrives during it is not lost.
        let pending = self.explains.register(&req.request);
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let judged_by = self.goals.judged_by(store.repo_root(), &req.id);
        if judged_by.is_some_and(|test| test.file.path() == req.path) {
            return Err((REVIEW_ERROR, HIDDEN_TEST.to_owned()));
        }
        let (slot, woken) = self.slot_to_explain(&store, &req.repo_path, &req.id)?;
        let answer = self.explain(&req, &store, &slot, pending);
        if woken {
            self.close_if_idle(&slot);
        }
        answer
    }

    /// The running agent `id`, or that of its saved chat started again for
    /// the question, which `true` tells.
    pub(crate) fn slot_to_explain(
        &self,
        store: &WorktreeStore,
        repo_path: &Path,
        id: &str,
    ) -> Result<(Arc<AgentSlot>, bool), RpcError> {
        let running = self.agent_slot(repo_path, id);
        let saved = || {
            ChatKey::new(store.repo_root(), id)
                .and_then(|key| self.chats.load(&key))
                .is_ok()
        };
        match running {
            Ok(slot) => Ok((slot, false)),
            Err(_) if saved() => {
                self.handle_chat_continue(json!({ "repoPath": repo_path, "id": id }))?;
                Ok((self.agent_slot(repo_path, id)?, true))
            }
            Err(err) => Err(err),
        }
    }

    fn explain(
        &self,
        req: &ExplainParams,
        store: &WorktreeStore,
        slot: &AgentSlot,
        pending: PendingExplain,
    ) -> RpcResult {
        let parse = |id: &str| ObjectId::parse(id).map_err(|e| (INVALID_PARAMS, e.to_string()));
        let (base, head) = (parse(&req.base)?, parse(&req.head)?);
        let symbol = SymbolKey {
            path: req.path.clone(),
            qualname: req.qualname.clone(),
            kind: req.kind,
        };
        let mut reader = self.shared_store_reader(store);
        let trees = [
            reader.tree_of(base).map_err(err_code(REVIEW_ERROR))?,
            reader.tree_of(head).map_err(err_code(REVIEW_ERROR))?,
        ];
        let objects = store.objects();
        let [old_graph, new_graph] = self
            .graphs(&objects[0], &mut reader, trees)
            .map_err(|why| (REVIEW_ERROR, why))?;
        let before = side(&mut reader, trees[0], &old_graph, &symbol)?;
        let after = side(&mut reader, trees[1], &new_graph, &symbol)?;
        let neighbors = neighbor_hashes(&new_graph, &old_graph, &symbol);
        let model = self.agent_fingerprint(slot);
        let key = cache_key(&KeyParts {
            agent: &slot.info.backend,
            model: &model,
            symbol: &symbol,
            before: before.as_ref().map(|s| s.hash.as_str()),
            after: after.as_ref().map(|s| s.hash.as_str()),
            neighbors: neighbors.iter().map(String::as_str).collect(),
        });
        let repo = RepoIdentity::resolve(store.repo_root()).map_err(err_code(REVIEW_ERROR))?;
        let cache = ExplanationStore::new(self.collective.data_dir(), &repo.repo_id);
        if req.question.is_none()
            && let Some(hit) = cache.get(&key)
        {
            return Ok(json!({ "text": hit.text, "cached": true }));
        }
        let text = prompt(&Question {
            title: &req.title,
            facts: &req.facts,
            before: before.as_ref().map(|s| s.text.as_str()),
            after: after.as_ref().map(|s| s.text.as_str()),
            asked: req.question.as_deref(),
        });
        let turn = self.run_turn(
            slot,
            AgentPromptParams {
                images: Vec::new(),
                repo_path: req.repo_path.clone(),
                id: req.id.clone(),
                prompt: text,
                mode: Some(ExecutionMode::Plan),
                // Every tool ask is denied: an explanation reads, never acts.
                confirm: false,
                keep: false,
                cancelled: Some(pending.flag()),
                message: None,
                // No editor read stands behind this turn, so the agent is told
                // none are available rather than shown the last prompt's.
                diagnostics: None,
                // The user marked nothing for this turn.
                marked: Vec::new(),
                goal: None,
            },
            None,
        );
        drop(pending);
        let turn = turn?;
        self.refuse_cut(slot, &turn)?;
        let report = turn.report;
        let answer = sanitize(&turn_text(&report), &slot.secrets)
            .map_err(|refused| (REVIEW_ERROR, format!("no answer: {refused}")))?;
        if req.question.is_none() {
            let entry = StoredExplanation {
                text: answer.clone(),
                agent_id: slot.info.id.clone(),
                session_id: slot.session(),
            };
            if let Err(err) = cache.put(&key, &entry) {
                eprintln!("ruvi-harnessd: explanation not cached: {err}");
            }
        }
        Ok(json!({ "text": answer, "cached": false }))
    }

    /// Cancels a question still waiting for its agent's turn: `{ cancelled }`
    /// is `false` when it already ran or never existed.
    pub(crate) fn handle_review_explain_cancel(&self, params: &Value) -> RpcResult {
        let req: CancelParams = parse_params(params.clone())?;
        Ok(json!({ "cancelled": self.explains.cancel(&req.request) }))
    }

    /// Hex SHA-256 of the agent's configuration and model: a changed command,
    /// model or environment never serves answers given under the old one.
    fn agent_fingerprint(&self, slot: &AgentSlot) -> String {
        let config = self
            .config
            .agents
            .get(&slot.info.backend)
            .and_then(|config| serde_json::to_string(config).ok())
            .unwrap_or_default();
        let model = slot.model().next.clone().unwrap_or_default();
        hex(&Sha256::digest(format!("{config}\n{model}")))
    }
}

/// The symbol's hash and text in one tree, or `None` when it is not there.
fn side(
    reader: &mut impl ObjectReader,
    tree: ObjectId,
    graph: &SymbolGraph,
    symbol: &SymbolKey,
) -> Result<Option<Side>, RpcError> {
    let Some(node) = node_of(graph, symbol) else {
        return Ok(None);
    };
    let Some((_, record)) = graph.symbol(node) else {
        return Ok(None);
    };
    let listing = reader.list_tree(tree).map_err(err_code(REVIEW_ERROR))?;
    let Some(file) = listing.files.iter().find(|f| f.path == symbol.path) else {
        return Ok(None);
    };
    let text = match reader
        .read_blob(file.blob)
        .map_err(err_code(REVIEW_ERROR))?
    {
        BlobRead::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        BlobRead::TooLarge { .. } => return Ok(None),
    };
    Ok(Some(Side {
        hash: record.hash.as_str().to_owned(),
        text: lines_of(&text, record.lines.start, record.lines.end),
    }))
}

/// `ast1` hashes of the symbols one edge away from `symbol`, in the head,
/// or in the base when the head no longer has it.
fn neighbor_hashes(head: &SymbolGraph, base: &SymbolGraph, symbol: &SymbolKey) -> Vec<String> {
    let (graph, node) = match node_of(head, symbol) {
        Some(node) => (head, node),
        None => match node_of(base, symbol) {
            Some(node) => (base, node),
            None => return Vec::new(),
        },
    };
    let others: Vec<NodeId> = graph
        .edges()
        .iter()
        .filter(|e| e.kind != EdgeKind::Contains)
        .filter_map(|e| match (e.from == node, e.to == node) {
            (true, false) => Some(e.to),
            (false, true) => Some(e.from),
            _ => None,
        })
        .collect();
    others
        .into_iter()
        .filter_map(|n| graph.symbol(n).map(|(_, s)| s.hash.as_str().to_owned()))
        .collect()
}
