//! `home/facts` JSON-RPC handler on [`Supervisor`]: returns everything the
//! Harness home screen needs in one call, using `repo_cache` and server-side
//! count queries.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::code_organize::ORGANIZER;
use crate::models::{ModelChoice, ModelUse};
use crate::supervisor::{RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params};
use crate::supervisor_project_chat::is_project_chat;
use crate::worktrees::WorktreeStore;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeFactsParams {
    #[serde(default)]
    repo_path: Option<PathBuf>,
    #[serde(default)]
    include_project_ai: bool,
}

#[derive(Default)]
struct RepoFacts {
    worktrees: Option<usize>,
    commands: Option<usize>,
    notes: Option<usize>,
    chats: Option<usize>,
    project_ai: Option<ModelChoice>,
}

impl Supervisor {
    /// Returns all home screen facts in one RPC: configured backends, last
    /// agent, running agents (`repoRoot` only), model choices (`default` and
    /// `chats`), global spend limits (`all.cost`), notices, optional
    /// `projectAi`, and repository-scoped counts (`worktrees`, `commands`,
    /// `notes`, `chats`).
    pub(crate) fn handle_home_facts(&self, params: Value) -> RpcResult {
        let req: HomeFactsParams = if params.is_null() {
            HomeFactsParams::default()
        } else {
            parse_params(params)?
        };
        let backends = self.handle_backend_list();
        let agents: Vec<Value> = self
            .agents
            .list()
            .into_iter()
            .map(|agent| json!({ "repoRoot": agent.info.repo_root }))
            .collect();
        let models = self.home_models();
        let limits = self.home_limits();
        let notices = self.config.teams.then(|| self.notices.get());
        let repo = req
            .repo_path
            .as_deref()
            .and_then(|path| self.cached_worktree_store(path).ok())
            .map_or_else(RepoFacts::default, |store| {
                self.repo_home_facts(&store, req.include_project_ai)
            });
        Ok(json!({
            "backends": backends["backends"],
            "last": backends["last"],
            "agents": agents,
            "models": models,
            "limits": limits,
            "notices": notices,
            "projectAi": repo.project_ai,
            "worktrees": repo.worktrees,
            "commands": repo.commands,
            "notes": repo.notes,
            "chats": repo.chats,
        }))
    }

    fn home_models(&self) -> Value {
        let own = |for_what| {
            self.models
                .own(for_what)
                .filter(|choice| self.can_start(&choice.agent))
        };
        json!({
            "default": own(ModelUse::Default),
            "chats": own(ModelUse::Chats),
        })
    }

    fn home_limits(&self) -> Value {
        let snapshot = self.quota_snapshot();
        json!({
            "all": {
                "cost": {
                    "used": snapshot.usage.cost_micros_used,
                    "cap": snapshot.limits.max_session_cost_micros,
                },
            },
        })
    }

    fn repo_home_facts(&self, store: &WorktreeStore, include_project_ai: bool) -> RepoFacts {
        let root = store.repo_root();
        let worktrees = store
            .count_matching(|id| !is_project_chat(id) && id != ORGANIZER)
            .ok();
        let commands = self.allowed.list(root).ok().map(|list| list.len());
        let notes = Some(
            self.memories
                .of(root, &self.config.memory)
                .and_then(|memory| memory.with(|memory| Ok(memory.kept().len())))
                .unwrap_or(0),
        );
        let chats = self.chats.count(root).ok();
        let project_ai = include_project_ai.then(|| self.project_chat_ai()).flatten();
        RepoFacts {
            worktrees,
            commands,
            notes,
            chats,
            project_ai,
        }
    }

    /// Resolves `repo_path` via `repo_cache`, avoiding `WorktreeStore::open`
    /// Git subprocesses when the cached fingerprint and own git dir are valid.
    fn cached_worktree_store(&self, repo_path: &Path) -> Result<WorktreeStore, RpcError> {
        let data_dir = self.collective.data_dir();
        if let Some((root, project_dir)) = self.repo_cache.get_with_project_dir(repo_path)
            && let Some(store) = WorktreeStore::from_cached(root, project_dir, data_dir)
        {
            return Ok(store);
        }
        #[cfg(test)]
        self.repo_cache.record_open();
        match WorktreeStore::open(repo_path, data_dir) {
            Ok(store) => {
                self.repo_cache.insert(repo_path, &store);
                Ok(store)
            }
            Err(err) => {
                self.repo_cache.evict(repo_path);
                Err(err_code(WORKTREE_ERROR)(err))
            }
        }
    }
}

#[cfg(test)]
#[path = "supervisor_home_tests.rs"]
mod tests;
