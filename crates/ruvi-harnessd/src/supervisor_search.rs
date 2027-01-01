//! `review/search_plan` and `review/search`: another AI looks for problems
//! in an agent's work, only when the user asks (`docs/reviewer-design.md`
//! §4, decisions 0010 and 0135).
//!
//! **Safest:** the code can carry instructions, so the AI gets text and
//! nothing else: a new session in an empty zone, with no worktree and no
//! tools of the harness, every ask denied, and only its own sites. Its answer
//! accepts and rejects nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruvi_harness_sandbox::{
    CanaryRegistry, ExecutionMode, ScanVerdict, SecretScanner, watch_env, watch_envrc,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agents_launch::{LaunchError, egress_policy};
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{PromptRequest, SessionOpenRequest, TurnHooks, TurnReport};
use crate::bare_agent::BareAgent;
use crate::bare_zone::BareZone;
use crate::cartography::TreeReader;
use crate::chats::{Chat, ChatKey};
use crate::config_backends::BackendConfig;
use crate::explain::{ExplanationStore, StoredExplanation};
use crate::git_reader::{BlobRead, ObjectId, ObjectReader};
use crate::registry::RepoIdentity;
use crate::review::hex;
use crate::search::{
    Change, FileText, Finding, Piece, answer_of, findings_of, pieces_of, question,
};
use crate::spend::{Metered, TurnUsage};
use crate::supervisor::leases::turn_text;
use crate::supervisor::{
    AGENT_ERROR, INVALID_PARAMS, NOT_SIGNED_IN, QUOTA_EXHAUSTED, REVIEW_ERROR, RpcError, RpcResult,
    Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_models::check_name;
use crate::supervisor_search_cache::{
    CachedSearchEntry, ScannedReading, SearchCacheKey, SecretFileStamps,
};
use crate::worktrees::WorktreeStore;
use crate::worktrees::closed::delete;

/// Where the searches run, under the data directory: a zone for each lease.
const SEARCH_DIR: &str = "search";
/// Versions the cache key: raised when what is stored under it changes.
const CACHE_SCHEME: &str = "search2";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchParams {
    pub(crate) repo_path: PathBuf,
    /// The agent that did the work.
    pub(crate) id: String,
    /// The commits of the review.
    pub(crate) base: String,
    pub(crate) head: String,
    /// How many parts of the change earlier searches read.
    #[serde(default)]
    pub(crate) from: usize,
}

#[derive(Deserialize)]
struct Chosen {
    /// The agent of the config that looks.
    agent: String,
    /// Its model, or `None` for the one it uses by itself.
    #[serde(default)]
    model: Option<String>,
}

/// What one search reads.
pub(crate) struct Reading {
    pub(crate) pieces: Vec<Piece>,
    pub(crate) tokens: usize,
    /// All parts of the change that can be read.
    pub(crate) total: usize,
    /// Parts left out because they look like they hold a secret.
    pub(crate) secret: usize,
    /// What no part may hold.
    pub(crate) secrets: Arc<CanaryRegistry>,
}

/// Every ask of the AI gets a no: all it may use is what it was told.
struct DenyAll;

impl TurnHooks for DenyAll {
    fn permission(&mut self, _: &PermissionRequest) -> PermissionDecision {
        PermissionDecision::Deny
    }
}

impl Supervisor {
    /// Answers `{ read, total, tokens, secret, agents }` for the question that
    /// comes before a search: how much it reads, and for each agent its sites,
    /// its models and whether it did the work. It costs nothing.
    pub(crate) fn handle_search_plan(&self, params: Value) -> RpcResult {
        let req: SearchParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let reading = self.reading(&store, &req)?;
        let author = self.author(&store, &req.id);
        let known = self.config.agents.keys().filter(|id| self.can_start(id));
        let agents = known.filter_map(|id| {
            let config = self.agent_config(id).ok()?;
            let hosts = config.agent_hosts(id).ok()?;
            let sites: Vec<String> = hosts.iter().map(ToString::to_string).collect();
            let wrote = author.as_ref().filter(|chat| chat.backend == *id);
            Some(json!({
                "id": id,
                "sites": sites,
                "models": self.models.seen(id),
                "wrote": wrote.is_some(),
                "wroteWith": wrote.and_then(|chat| chat.model.clone()),
            }))
        });
        Ok(json!({
            "read": reading.pieces.len(),
            "total": reading.total,
            "tokens": reading.tokens,
            "secret": reading.secret,
            "agents": agents.collect::<Vec<_>>(),
        }))
    }

    /// Answers `{ findings, read, total, turnUsage }`: what the chosen AI says
    /// may be wrong, and how many parts of the change were read, with those of
    /// the searches before. `turnUsage` is `null` for a kept answer.
    pub(crate) fn handle_search(&self, params: Value) -> RpcResult {
        let chosen: Chosen = parse_params(params.clone())?;
        let req: SearchParams = parse_params(params)?;
        check_name(chosen.model.as_deref())?;
        let config = self.agent_config(&chosen.agent)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let reading = self.reading(&store, &req)?;
        let answer = |findings: Vec<Finding>, usage: Option<TurnUsage>| {
            json!({
                "findings": findings,
                "read": req.from + reading.pieces.len(),
                "total": reading.total,
                "turnUsage": usage.map(|usage| usage.summary()),
            })
        };
        if reading.pieces.is_empty() {
            return Ok(answer(Vec::new(), None));
        }
        let scanner = SecretScanner::new(&reading.secrets);
        let request = self.author(&store, &req.id).and_then(|chat| chat.title);
        let request = request.filter(|text| scanner.scan_str(text) == ScanVerdict::Clean);
        let prompt = question(&reading.pieces, request.as_deref());
        let repo = RepoIdentity::resolve(&req.repo_path).map_err(err_code(REVIEW_ERROR))?;
        let cache = ExplanationStore::new(self.collective.data_dir(), &repo.repo_id);
        let key = json!([CACHE_SCHEME, chosen.agent, chosen.model, prompt]);
        let key = hex(&Sha256::digest(key.to_string()));
        let parse = |text: &str| findings_of(text, &reading.pieces, &reading.secrets);
        if let Some(findings) = cache.get(&key).and_then(|kept| parse(&kept.text)) {
            return Ok(answer(findings, None));
        }
        let (report, usage) = self.ask_apart(&chosen, &config, prompt)?;
        let text = turn_text(&report);
        let findings = parse(&text).ok_or_else(|| {
            let what = "its answer says neither a problem nor that there is none";
            (REVIEW_ERROR, format!("{}: {what}", chosen.agent))
        })?;
        if self.config.saved_chats_days > 0 {
            // Only what was checked is kept, and it reads the same again.
            let entry = StoredExplanation {
                text: answer_of(&findings),
                agent_id: chosen.agent.clone(),
                session_id: report.session_id.clone(),
            };
            if let Err(err) = cache.put(&key, &entry) {
                eprintln!("ruvi-harnessd: a search for problems is not kept: {err}");
            }
        }
        Ok(answer(findings, Some(usage)))
    }

    fn author(&self, store: &WorktreeStore, id: &str) -> Option<Chat> {
        let key = ChatKey::new(store.repo_root(), id).ok()?;
        self.chats.load(&key).ok()
    }

    /// The secrets in the `.env` and the `.envrc` of the project and of the
    /// worktree of the agent `id`, which no other AI gets. One that can't be
    /// read stops the search.
    fn project_secrets(&self, dirs: &[PathBuf]) -> Result<CanaryRegistry, RpcError> {
        let mut secrets = CanaryRegistry::new();
        for dir in dirs {
            let max = self.config.max_env_secrets;
            watch_env(dir, &mut secrets, max)
                .and_then(|()| watch_envrc(dir, &mut secrets, max))
                .map_err(|err| {
                    let why = format!("can't tell which texts are secrets: {err}");
                    (REVIEW_ERROR, why)
                })?;
        }
        Ok(secrets)
    }

    /// What the search `req` reads of the change.
    fn reading(&self, store: &WorktreeStore, req: &SearchParams) -> Result<Reading, RpcError> {
        let objects = store.objects();
        let mut reader = self.shared_store_reader(store);
        self.reading_with(store, &objects[0], &mut reader, req)
    }

    /// What the search `req` reads of the change using `reader`, reusing
    /// cached raw pieces and stamped secret scans when valid.
    pub(crate) fn reading_with<R: ObjectReader + TreeReader>(
        &self,
        store: &WorktreeStore,
        objects_dir: &Path,
        reader: &mut R,
        req: &SearchParams,
    ) -> Result<Reading, RpcError> {
        let parse = |id: &str| ObjectId::parse(id).map_err(|e| (INVALID_PARAMS, e.to_string()));
        let base_commit = parse(&req.base)?;
        let head_commit = parse(&req.head)?;
        let trees = [
            self.resolve_tree_id(objects_dir, reader, base_commit)?,
            self.resolve_tree_id(objects_dir, reader, head_commit)?,
        ];
        // The test that judged the work isn't told to anyone.
        let judged_by = self.goals.judged_by(store.repo_root(), &req.id);
        let hidden_path = judged_by.as_ref().map(|test| test.file.path().to_owned());
        let key = SearchCacheKey {
            objects_dir: objects_dir.to_path_buf(),
            base_tree: trees[0],
            head_tree: trees[1],
            hidden_path,
        };
        let max_tokens = self.config.max_search_tokens;

        if let Some(entry) = self.search_cache.get(&key) {
            if let Some(scanned) = &entry.scanned
                && scanned.is_fresh_for(store.repo_root(), store.base(), &req.id, max_tokens)
            {
                #[cfg(test)]
                self.search_cache.record_cache_hit();
                return Ok(slice_reading(scanned, req.from, max_tokens));
            }
            let (scanned, cacheable) = self.scan_and_split(store, &req.id, &entry.raw_pieces)?;
            let updated = CachedSearchEntry {
                raw_pieces: entry.raw_pieces,
                scanned: cacheable.then(|| Arc::clone(&scanned)),
            };
            self.search_cache.insert(key, updated);
            return Ok(slice_reading(&scanned, req.from, max_tokens));
        }

        let raw_pieces =
            self.prepare_raw_pieces(objects_dir, reader, trees, key.hidden_path.as_deref())?;
        match self.scan_and_split(store, &req.id, &raw_pieces) {
            Ok((scanned, cacheable)) => {
                self.search_cache.insert(
                    key,
                    CachedSearchEntry {
                        raw_pieces,
                        scanned: cacheable.then(|| Arc::clone(&scanned)),
                    },
                );
                Ok(slice_reading(&scanned, req.from, max_tokens))
            }
            Err(err) => {
                self.search_cache.insert(
                    key,
                    CachedSearchEntry {
                        raw_pieces,
                        scanned: None,
                    },
                );
                Err(err)
            }
        }
    }

    /// Resolves `commit` to its tree ID, reusing the per-repository committed
    /// links cache when available.
    fn resolve_tree_id(
        &self,
        objects_dir: &Path,
        reader: &mut impl ObjectReader,
        commit: ObjectId,
    ) -> Result<ObjectId, RpcError> {
        let links_cache = self.cartography.links.for_repo(objects_dir);
        if let Some(links) = links_cache.get_by_commit(&commit) {
            return Ok(links.index.tree);
        }
        let tree = reader.tree_of(commit).map_err(err_code(REVIEW_ERROR))?;
        links_cache.record_commit_tree(commit, tree);
        Ok(tree)
    }

    /// Builds the raw [`Piece`] list for `trees` (excluding `hidden`) from
    /// symbol graphs, tree diffs, and calling files.
    fn prepare_raw_pieces<R: ObjectReader + TreeReader>(
        &self,
        objects_dir: &Path,
        reader: &mut R,
        trees: [ObjectId; 2],
        hidden: Option<&str>,
    ) -> Result<Arc<[Piece]>, RpcError> {
        let [base, head] = self
            .graphs(objects_dir, reader, trees)
            .map_err(|why| (REVIEW_ERROR, why))?;
        let diff = reader
            .changed_files(trees[0], trees[1])
            .map_err(err_code(REVIEW_ERROR))?;
        let mut files = Vec::new();
        for change in &diff.changes {
            if Some(change.path.as_str()) == hidden {
                continue;
            }
            let (Some(old), Some(new)) = (text_of(reader, change.old), text_of(reader, change.new))
            else {
                continue;
            };
            files.push(FileText {
                path: change.path.clone(),
                old,
                new,
            });
        }
        let changed: BTreeSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
        let file_of = |node| Some(head.symbol(node)?.0.path.as_str());
        let calls = head.edges().iter();
        let calling: BTreeSet<&str> = calls
            .filter(|edge| file_of(edge.to).is_some_and(|path| changed.contains(path)))
            .filter_map(|edge| file_of(edge.from))
            .collect();
        let listing = ObjectReader::list_tree(reader, trees[1]).map_err(err_code(REVIEW_ERROR))?;
        let callers: BTreeMap<String, String> = listing
            .files
            .iter()
            .filter(|file| calling.contains(file.path.as_str()))
            .filter_map(|file| Some((file.path.clone(), text_of(reader, Some(file.blob))?)))
            .collect();
        #[cfg(test)]
        self.search_cache.record_raw_build();
        Ok(pieces_of(&Change {
            base: &base,
            head: &head,
            files: &files,
            callers: &callers,
        })
        .into())
    }

    /// Loads project and worktree secrets, filters `raw_pieces`, and splits
    /// them for `max_search_tokens`.
    fn scan_and_split(
        &self,
        store: &WorktreeStore,
        id: &str,
        raw_pieces: &[Piece],
    ) -> Result<(Arc<ScannedReading>, bool), RpcError> {
        let worktree = store.get(id).ok().map(|agent| agent.path);
        let mut secret_dirs = vec![store.repo_root().to_path_buf()];
        if let Some(ref dir) = worktree {
            secret_dirs.push(dir.clone());
        }
        let stamps_before = SecretFileStamps::capture(&secret_dirs);
        let secrets = Arc::new(self.project_secrets(&secret_dirs)?);
        let stamps_after = SecretFileStamps::capture(&secret_dirs);
        #[cfg(test)]
        self.search_cache.record_secret_scan();
        let (stamps, cacheable) = match (stamps_before, stamps_after) {
            (Some(before), Some(after)) if before == after => (before, true),
            _ => (SecretFileStamps::empty(), false),
        };
        let scanned = ScannedReading::build(
            raw_pieces,
            secrets,
            self.config.max_search_tokens,
            store.repo_root().to_path_buf(),
            id.to_owned(),
            worktree,
            stamps,
        );
        Ok((scanned, cacheable))
    }

    /// Asks the agent `chosen` in a session of its own, in an empty zone.
    fn ask_apart(
        &self,
        chosen: &Chosen,
        config: &BackendConfig,
        prompt: String,
    ) -> Result<(TurnReport, TurnUsage), RpcError> {
        let id = &chosen.agent;
        self.check_session_budgets()?;
        let plan = self
            .plan_allows(id)
            .map_err(|_| (QUOTA_EXHAUSTED, self.pause_words(id)))?;
        let lease = self.acquire_agent_lease(id)?;
        let dir = self.collective.data_dir().join(SEARCH_DIR);
        let dir = dir.join(lease.to_string());
        let answered = self.ask_in(&dir, chosen, config, prompt, plan.agreed());
        let _ = delete(&dir);
        self.release_lease(lease);
        let (report, usage) = answered?;
        if self.note_plan(id, &report, &plan) {
            return Err((QUOTA_EXHAUSTED, self.pause_words(id)));
        }
        Ok((report, usage))
    }

    fn ask_in(
        &self,
        dir: &std::path::Path,
        chosen: &Chosen,
        config: &BackendConfig,
        prompt: String,
        extra_usage: bool,
    ) -> Result<(TurnReport, TurnUsage), RpcError> {
        let id = chosen.agent.as_str();
        let own_program = self.own_program.as_deref();
        let own_program = own_program
            .ok_or_else(|| (AGENT_ERROR, "there is no sandbox to start it in".to_owned()))?;
        let failed = |err: LaunchError| match err {
            LaunchError::NotSignedIn(_) => (NOT_SIGNED_IN, err.to_string()),
            _ => (AGENT_ERROR, err.to_string()),
        };
        let sign_in = self.sign_in_of(id, config);
        let (policy, secrets) = egress_policy(id, config).map_err(failed)?;
        let zone = BareZone::watched(dir, policy, secrets.into()).map_err(failed)?;
        let agent = BareAgent::start((id, config), (dir, zone), sign_in.as_ref(), own_program);
        let mut agent = agent.map_err(failed)?;
        let turn_error = |err| self.turn_error(id, &err);
        agent.backend.initialize().map_err(turn_error)?;
        let cwd = agent.work_dir().to_path_buf();
        let session = agent
            .backend
            .open_session(&SessionOpenRequest {
                task_id: SEARCH_DIR.to_owned(),
                cwd,
                model: chosen.model.clone(),
                resume_session_id: None,
                capsule_context: None,
                mcp_servers: Vec::new(),
            })
            .map_err(turn_error)?;
        let mut hooks = Metered::new(DenyAll, |amount| {
            // A tripped cap is told by the next check, as for any turn.
            let _ = self.record_usage(amount);
        });
        let report = agent.backend.send_prompt_hooked(
            &PromptRequest {
                session_id: session.session_id,
                prompt,
                mode: ExecutionMode::Plan,
                images: Vec::new(),
                extra_usage,
            },
            &mut hooks,
        );
        let usage = hooks.usage();
        Ok((report.map_err(turn_error)?, usage))
    }
}

/// Slices one page starting at `from` from `scanned`.
fn slice_reading(scanned: &ScannedReading, from: usize, max_search_tokens: usize) -> Reading {
    let (pieces, tokens) = scanned.slice_page(from, max_search_tokens);
    Reading {
        pieces,
        tokens,
        total: scanned.clean_pieces.len(),
        secret: scanned.secret_count,
        secrets: Arc::clone(&scanned.secrets),
    }
}

/// The text of `blob`, empty without one; `None` when it is no text.
fn text_of(reader: &mut impl ObjectReader, blob: Option<ObjectId>) -> Option<String> {
    let Some(blob) = blob else {
        return Some(String::new());
    };
    match reader.read_blob(blob) {
        Ok(BlobRead::Bytes(bytes)) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

#[cfg(test)]
#[path = "supervisor_search_tests.rs"]
mod tests;
