//! The contracts of a team in the daemon (decisions `0035` and `0036`):
//! their stubs go into an agent's worktree before it opens, and its work is
//! checked against them after its test passed.

use std::path::Path;
use std::time::Duration;

use collective::cartography::contracts::{ContractsAsk, Finding};
use collective::plan::{Contract, Plan, Task};
use collective::team::contracts::{Files, Side, StubError, broken, files_to_read, with_stubs};
use collective::team::{Code, Failure, Team};

use crate::cartography::stubs::contract_findings;
use crate::chats::ChatKey;
use crate::git_reader::{BlobRead, GitReader, TreeListing};
use crate::hidden_chars::show_hidden;
use crate::supervisor::{
    CHAT_ERROR, INVALID_PARAMS, REVIEW_ERROR, RpcError, Supervisor, WORKTREE_ERROR, err_code,
};
use crate::supervisor_team_test::files_of;
use crate::worktrees::{AgentWorktree, WorktreeError, WorktreeStore};

/// Longest the parser helper may take for one file.
const ASK_TIMEOUT: Duration = Duration::from_secs(5);
/// Added to a worktree's id to name the stub git copies into it.
const STUB_SUFFIX: &str = ".stub";

/// A task that is about to start, and what it needs of its team.
pub(crate) struct Starting {
    pub plan: Plan,
    pub task: Task,
    /// The tasks that write what it uses and that the user did not accept.
    pub unfinished: Vec<String>,
}

impl Starting {
    pub(crate) fn of(team: &Team, task: &str) -> Option<Self> {
        Some(Self {
            plan: team.plan().clone(),
            task: team.plan().task(task)?.clone(),
            unfinished: team.unfinished_providers(task),
        })
    }
}

impl Supervisor {
    /// Asks the confined parser helper.
    pub(crate) fn contract_asker(
        &self,
    ) -> Result<impl Fn(&ContractsAsk) -> Option<Vec<Finding>> + use<>, String> {
        let sandbox = self.indexer_sandbox()?;
        Ok(move |ask: &ContractsAsk| {
            contract_findings(sandbox.contracts_command(), ask, ASK_TIMEOUT)
        })
    }

    /// Refuses a plan whose contracts can't have stubs in the project.
    pub(crate) fn check_stubs(&self, store: &WorktreeStore, plan: &Plan) -> Result<(), RpcError> {
        if plan.contracts.is_empty() {
            return Ok(());
        }
        let contracts: Vec<&Contract> = plan.contracts.iter().collect();
        let head = store.head().map_err(err_code(WORKTREE_ERROR))?;
        let files = self
            .contract_files(store, &head, &contracts)
            .map_err(review_error)?;
        let ask = self.contract_asker().map_err(review_error)?;
        with_stubs(&contracts, &files, ask)
            .map(drop)
            .map_err(|err| stub_error(&err))
    }

    /// Puts the stubs of what the task uses in the new `worktree` as a
    /// commit, so they are no part of the agent's work, and the stubs of what
    /// it provides as changes the agent goes on with.
    pub(crate) fn write_stubs(
        &self,
        store: &WorktreeStore,
        worktree: &AgentWorktree,
        starting: &Starting,
    ) -> Result<Code, RpcError> {
        let git = |err: WorktreeError| err_code(WORKTREE_ERROR)(err);
        let Starting { plan, task, .. } = starting;
        let tip = || store.review_range(&worktree.id).map(|range| range.tip);
        let head = tip().map_err(git)?;
        let mut code = Code {
            base: head.clone(),
            head,
            tip: None,
            with: Vec::new(),
        };
        let needs = plan.contracts_called(&task.needs);
        let provides = plan.contracts_called(&task.provides);
        let both: Vec<&Contract> = needs.iter().chain(&provides).copied().collect();
        if both.is_empty() {
            return Ok(code);
        }
        let mut files = self
            .contract_files(store, &code.head, &both)
            .map_err(review_error)?;
        let ask = self.contract_asker().map_err(review_error)?;
        code.with = tested_with(starting, &files, &ask).map_err(|err| stub_error(&err))?;
        let staging = self
            .agents_dir(store)
            .join(format!("{}{STUB_SUFFIX}", worktree.id));
        for (contracts, commit) in [(needs, true), (provides, false)] {
            let stubs = with_stubs(&contracts, &files, &ask).map_err(|err| stub_error(&err))?;
            let written = write_all(store, &worktree.path, &stubs, &staging);
            let _ = std::fs::remove_file(&staging);
            written.map_err(git)?;
            if commit && !stubs.is_empty() {
                let message = &self.config.checkpoint_message;
                store
                    .checkpoint(&worktree.id, message, &self.config.identity())
                    .map_err(git)?;
                code.base = tip().map_err(git)?;
            }
            files.extend(stubs);
        }
        Ok(code)
    }

    /// Has the reviews of agent `id` start after the stubs it was given.
    pub(crate) fn review_after_stubs(
        &self,
        store: &WorktreeStore,
        id: &str,
        code: &Code,
    ) -> Result<(), RpcError> {
        if code.base == code.head {
            return Ok(());
        }
        ChatKey::new(store.repo_root(), id)
            .and_then(|key| {
                self.chats
                    .change(&key, |chat| chat.reviewed = Some(code.base.clone()))
            })
            .map_err(err_code(CHAT_ERROR))
    }

    /// The contracts that the work of `task` at `commit` does not keep, told
    /// to its agent.
    ///
    /// # Errors
    /// When it can't be known, which says nothing about the agent.
    pub(crate) fn broken_contracts(
        &self,
        store: &WorktreeStore,
        commit: &str,
        plan: &Plan,
        task: &Task,
    ) -> Result<Option<Failure>, String> {
        let owned = plan.contracts_called(&task.provides);
        let used = plan.contracts_called(&task.needs);
        let sides: Vec<(Side, &Contract)> = owned
            .into_iter()
            .map(|contract| (Side::Owner, contract))
            .chain(used.into_iter().map(|contract| (Side::User, contract)))
            .collect();
        if sides.is_empty() {
            return Ok(None);
        }
        let contracts: Vec<&Contract> = sides.iter().map(|(_, contract)| *contract).collect();
        let files = self.contract_files(store, commit, &contracts)?;
        broken(&sides, &files, self.contract_asker()?).map_err(|err| err.to_string())
    }

    /// The files of `commit` that `contracts` are about.
    pub(crate) fn contract_files(
        &self,
        store: &WorktreeStore,
        commit: &str,
        contracts: &[&Contract],
    ) -> Result<Files, String> {
        let mut reader = self.object_reader(store).map_err(|(_, err)| err)?;
        let listing = files_of(&mut reader, commit)?;
        read_files(&mut reader, &listing, contracts)
    }
}

/// The tasks whose work the test of the task needs: those that write what it
/// uses, unless you accepted them and the project already has it.
fn tested_with(
    starting: &Starting,
    files: &Files,
    ask: impl Fn(&ContractsAsk) -> Option<Vec<Finding>>,
) -> Result<Vec<String>, StubError> {
    let Starting {
        plan,
        task,
        unfinished,
    } = starting;
    let mut with = Vec::new();
    for other in &plan.tasks {
        let used = |name: &&String| other.id != task.id && task.needs.contains(name);
        let names: Vec<String> = other.provides.iter().filter(used).cloned().collect();
        if names.is_empty() {
            continue;
        }
        let missing = || with_stubs(&plan.contracts_called(&names), files, &ask);
        if unfinished.contains(&other.id) || !missing()?.is_empty() {
            with.push(other.id.clone());
        }
    }
    Ok(with)
}

fn write_all(
    store: &WorktreeStore,
    dir: &Path,
    files: &Files,
    staging: &Path,
) -> Result<(), WorktreeError> {
    if let Some(parent) = staging.parent() {
        collective::private_fs::create_private_dir(parent)?;
    }
    files
        .iter()
        .try_for_each(|(path, text)| store.write_scratch(dir, path, text, staging))
}

fn read_files(
    reader: &mut GitReader,
    listing: &TreeListing,
    contracts: &[&Contract],
) -> Result<Files, String> {
    let wanted = files_to_read(contracts);
    let mut files = Files::new();
    for file in listing.files.iter().filter(|f| wanted.contains(&f.path)) {
        let bytes = match reader.read_blob(file.blob).map_err(|err| err.to_string())? {
            BlobRead::Bytes(bytes) => bytes,
            BlobRead::TooLarge { .. } => {
                return Err(format!(
                    "`{}` is too large to look for contracts",
                    file.path
                ));
            }
        };
        // What is not UTF-8 does not parse either way.
        let text = String::from_utf8_lossy(&bytes).into_owned();
        files.insert(file.path.clone(), text);
    }
    Ok(files)
}

fn review_error(why: String) -> RpcError {
    (REVIEW_ERROR, why)
}

fn stub_error(err: &StubError) -> RpcError {
    let code = match err {
        StubError::NoAnswer => REVIEW_ERROR,
        _ => INVALID_PARAMS,
    };
    (code, show_hidden(&err.to_string()))
}
