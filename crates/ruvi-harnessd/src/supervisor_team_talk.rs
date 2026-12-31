//! The forms between agents of a team, in the daemon (decision `0043`): it
//! checks a new signature against the user's code and the parser helper, and
//! puts a contract that changed into the files of the agents that use it.

use std::collections::BTreeSet;
use std::path::PathBuf;

use collective::plan::{Contract, Plan};
use collective::team::contracts::with_stubs;
use collective::team::names::{Signature, drop_declared, plan_names};
use collective::team::{Answer, Asked, Call, FormError, Question, Team};

use crate::agent_accepted::AcceptedFile;
use crate::agent_team_forms::{Form, TOOL_TEAM_FORM, TeamTalk};
use crate::cartography::RUST_SOURCE_SUFFIX;
use crate::git_reader::{BlobRead, GitReader, TreeListing};
use crate::hidden_chars::show_hidden;
use crate::supervisor::Supervisor;
use crate::supervisor_team_test::{files_of, open};
use crate::worktrees::tree_draft::TreeDraft;
use crate::worktrees::{WorktreeError, WorktreeStore};

/// Added to an agent's id to name the index its new start is put together in.
const INDEX_SUFFIX: &str = ".contract-index";
/// Message of the commits here. No one sees them.
const MESSAGE: &str = "contracts";
const GONE: &str = "the goal is gone";

/// What the agent hears while the user has not said yes to a new name.
const NAME_ASKED: &str = "A new name needs the user's yes, and they were asked. It waits as long \
    as it takes, and nothing changed yet. Do what does not depend on it, then end your turn: you \
    are told the answer. After a yes, send the same form again.";
const TOO_MANY_ASKS: &str = "too many of your calls wait for the user already. Use names that \
    exist, and call a parameter `_`";

/// A signature an agent wrote, when it can be used now.
enum Written {
    Known(Signature),
    /// The user has to say yes to a name in it first. What the agent hears.
    Waits(&'static str),
}

/// The forms of one agent.
#[derive(Clone)]
pub(crate) struct AgentTalk {
    pub supervisor: Supervisor,
    pub root: PathBuf,
    pub agent: String,
}

impl AgentTalk {
    fn goal(&self) -> Option<String> {
        self.supervisor.goals.of_agent(&self.root, &self.agent)
    }

    fn look<T>(&self, look: impl FnOnce(&Team) -> Result<T, FormError>) -> Result<T, String> {
        let goal = self.goal().ok_or_else(|| FormError::NoTask.to_string())?;
        let seen = self.supervisor.goals.look(&goal, |goal| look(&goal.team));
        seen.ok_or(GONE)?.map_err(|err| err.to_string())
    }

    fn change<T, E: std::fmt::Display>(
        &self,
        change: impl FnOnce(&mut Team) -> Result<T, E>,
    ) -> Result<T, String> {
        let goal = self.goal().ok_or_else(|| FormError::NoTask.to_string())?;
        let changed = self
            .supervisor
            .goals
            .change(&goal, |goal| change(&mut goal.team));
        changed.ok_or(GONE)?.map_err(|err| err.to_string())
    }

    /// A signature the agent wrote for `contract` in the form `form`, once
    /// it can be one and the user knows each name in it.
    fn signature(
        &self,
        form: &str,
        contract: &str,
        text: &str,
        reason: String,
    ) -> Result<Written, String> {
        let signature = Signature::read(text).map_err(|err| err.to_string())?;
        let (plan, head) = self.look(|team| {
            let task = team.task_of(&self.agent).ok_or(FormError::NoTask)?;
            let code = team.work(task).and_then(|work| work.code());
            let head = code.map(|code| code.head.clone());
            Ok((team.plan().clone(), head.ok_or(FormError::NoContract)?))
        })?;
        let store = open(&self.supervisor, &self.root)?;
        // First, so the user is never asked about one that can't be used.
        self.supervisor
            .check_new_signature(&store, &head, &plan, (contract, &signature))?;
        let new = self
            .supervisor
            .new_names(&store, &head, &plan, &signature)?;
        if new.is_empty() {
            return Ok(Written::Known(signature));
        }
        let its = plan.contracts.iter().find(|c| c.name == contract);
        let now = &its
            .ok_or_else(|| FormError::NoContract.to_string())?
            .signature;
        let call = Call::new_name(form, contract, signature.as_str(), &new, &show_hidden(now))
            .because(reason);
        match self.change(|team| team.ask_name(&self.agent, call))? {
            Asked::Allowed => Ok(Written::Known(signature)),
            Asked::Waits => Ok(Written::Waits(NAME_ASKED)),
            Asked::TooMany => Err(TOO_MANY_ASKS.to_owned()),
        }
    }

    fn answer(&self, contract: &str, answer: &Answer) -> Result<String, String> {
        let said = self.change(|team| team.answer_change(&self.agent, contract, answer))?;
        Ok(said.to_owned())
    }
}

impl TeamTalk for AgentTalk {
    fn has_task(&self) -> bool {
        self.goal().is_some()
    }

    fn reason(&self) -> String {
        let slot = self.supervisor.agents.get(&self.root, &self.agent);
        slot.map(|slot| slot.activity.reason_of_tool(TOOL_TEAM_FORM))
            .unwrap_or_default()
    }

    fn send(&self, form: Form, reason: String) -> Result<String, String> {
        let agent = &self.agent;
        let ask = |question: Question| self.look(|team| team.ask(agent, &question));
        match form {
            Form::ChangeContract {
                contract,
                signature,
            } => {
                self.change(|team| {
                    team.count_form(agent)?;
                    team.may_change(agent, &contract)
                })?;
                match self.signature("change_contract", &contract, &signature, reason)? {
                    Written::Known(signature) => {
                        self.change(|team| team.change_contract(agent, &contract, &signature))
                    }
                    Written::Waits(said) => Ok(said.to_owned()),
                }
            }
            Form::Counter {
                contract,
                signature,
            } => {
                self.change(|team| {
                    team.count_form(agent)?;
                    team.may_answer(agent, &contract, true)
                })?;
                match self.signature("counter", &contract, &signature, reason)? {
                    Written::Known(signature) => {
                        self.answer(&contract, &Answer::Counter(signature))
                    }
                    Written::Waits(said) => Ok(said.to_owned()),
                }
            }
            Form::Accept { contract } => self.answer(&contract, &Answer::Accept),
            Form::Refuse { contract, test } => self.answer(&contract, &Answer::Refuse(test)),
            Form::AskReady { contract } => ask(Question::Ready(contract)),
            Form::AskOwner { of } => ask(Question::WhoOwns(of)),
            Form::AskTest { test } => ask(Question::TestFails(test)),
            Form::RefuseWork { task, test } => self
                .change(|team| team.refuse_work(agent, &task, &test))
                .map(str::to_owned),
            Form::Help { reason } => self
                .change(|team| team.help(agent, reason))
                .map(str::to_owned),
        }
    }

    fn letters(&self) -> Option<String> {
        let goals = &self.supervisor.goals;
        let goal = self.goal()?;
        // Looked at first: a change is written to disk, and most calls have
        // no letter.
        let some = goals.look(&goal, |goal| goal.team.has_letters(&self.agent))?;
        some.then(|| goals.change(&goal, |goal| goal.team.take_letters(&self.agent)))??
    }
}

impl Supervisor {
    /// The names in `signature` that are neither in the plan nor in the code
    /// of the user at `head`: a new name can carry an order, so it needs the
    /// user's yes. The code of agents never counts.
    fn new_names(
        &self,
        store: &WorktreeStore,
        head: &str,
        plan: &Plan,
        signature: &Signature,
    ) -> Result<Vec<String>, String> {
        let mut new = signature.new_names(&plan_names(plan));
        if !new.is_empty() {
            let mut reader = self.object_reader(store).map_err(|(_, err)| err)?;
            let listing = files_of(&mut reader, head)?;
            drop_known(&mut new, &mut reader, &listing)?;
        }
        Ok(new.into_iter().collect())
    }

    /// Refuses a signature that can't be that of `contract`, or that is the
    /// one it has.
    fn check_new_signature(
        &self,
        store: &WorktreeStore,
        head: &str,
        plan: &Plan,
        (name, signature): (&str, &Signature),
    ) -> Result<(), String> {
        let its = plan.contracts.iter().find(|c| c.name == name);
        let old = its.ok_or_else(|| FormError::NoContract.to_string())?;
        let new = Contract {
            signature: signature.as_str().to_owned(),
            ..old.clone()
        };
        let mut files = self.contract_files(store, head, &[old])?;
        let ask = self.contract_asker()?;
        let shown = |err: collective::team::contracts::StubError| show_hidden(&err.to_string());
        files.extend(with_stubs(&[old], &files, &ask).map_err(shown)?);
        if with_stubs(&[&new], &files, &ask).map_err(shown)?.is_empty() {
            return Err("the contract has these names and types already".to_owned());
        }
        Ok(())
    }

    /// Puts the contracts that changed into the files of `agent`, between two
    /// of its turns. They are no part of its work, as its stubs were not.
    ///
    /// # Errors
    /// When it can't be done now, which says nothing about the agent.
    pub(crate) fn bring_contracts(
        &self,
        goal: &str,
        task: &str,
        root: &std::path::Path,
        agent: &str,
    ) -> Result<(), String> {
        let known = self.goals.look(goal, |goal| {
            let outdated = goal.team.outdated(task);
            let code = goal.team.work(task)?.code()?.clone();
            (!outdated.is_empty()).then(|| (goal.team.plan().clone(), code, outdated))
        });
        let Some((plan, code, outdated)) = known.flatten() else {
            return Ok(());
        };
        let Some(slot) = self.agents.get(root, agent) else {
            // Its next turn finds out that it was stopped.
            return Ok(());
        };
        let store = open(self, root)?;
        let names: Vec<String> = outdated.keys().cloned().collect();
        let contracts = plan.contracts_called(&names);
        let old = self.contract_files(&store, &code.base, &contracts)?;
        let new = with_stubs(&contracts, &old, self.contract_asker()?)
            .map_err(|err| show_hidden(&err.to_string()))?;
        let git = |err: WorktreeError| err.to_string();
        let index = format!("{agent}{INDEX_SUFFIX}");
        let draft = TreeDraft::new(&store, self.agents_dir(&store).join(index)).map_err(git)?;
        draft.read(&code.base).map_err(git)?;
        let mut files = Vec::new();
        for (path, text) in new {
            let entry = draft.entry(&path).map_err(git)?;
            let mode = entry.as_ref().map(|entry| entry.mode.as_str());
            draft.put(&path, mode, &text).map_err(git)?;
            files.push(AcceptedFile {
                before: old.get(&path).cloned(),
                after: Some(text),
                path,
            });
        }
        let identity = self.config.identity();
        let base = draft.commit(&code.base, MESSAGE, &identity).map_err(git)?;
        // A second try with the same files changes nothing more.
        if let Some(why) = slot.accepted.deliver_now(&files).problem {
            return Err(why);
        }
        self.goals
            .change(goal, |goal| goal.team.brought(task, &outdated, base));
        Ok(())
    }
}

/// Takes out of `names` those that the Rust files of `listing` declare.
fn drop_known(
    names: &mut BTreeSet<String>,
    reader: &mut GitReader,
    listing: &TreeListing,
) -> Result<(), String> {
    let rust = |path: &str| path.ends_with(RUST_SOURCE_SUFFIX);
    for file in listing.files.iter().filter(|file| rust(&file.path)) {
        if names.is_empty() {
            break;
        }
        // The names of one that is too large stay new.
        if let BlobRead::Bytes(bytes) =
            reader.read_blob(file.blob).map_err(|err| err.to_string())?
        {
            drop_declared(names, &String::from_utf8_lossy(&bytes));
        }
    }
    Ok(())
}
