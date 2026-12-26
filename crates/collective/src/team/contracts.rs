//! The contracts of a team in its agents' code (decision `0035`): the empty
//! stubs that let two tasks start at the same time, and whether each side
//! still keeps what was agreed.
//!
//! A stub is the signature the user approved and, for a function, one fixed
//! body. Nothing an agent wrote is ever in one. Pure functions on files that
//! the caller read; `ask` is the parser helper.

use std::collections::{BTreeMap, BTreeSet};

use super::Failure;
use crate::cartography::contracts::{
    AskedContract, BadSignature, CodeState, ContractsAsk, Finding,
};
use crate::cartography::symbol::QUALNAME_SEPARATOR;
use crate::plan::{Contract, Plan, Task};

/// The body of a function nobody wrote yet. Running it fails the test.
const STUB_BODY: &str = "{\n    todo!()\n}";
/// The directory of a crate's code, and the files its modules are declared
/// in, the first that exists.
const SRC_DIR: &str = "src";
const CRATE_ROOTS: [&str; 2] = ["lib", "main"];
/// The stem of a file that is the module of its directory.
const MOD_STEM: &str = "mod";

/// Files by their path from the root of the project.
pub type Files = BTreeMap<String, String>;

/// Why the stubs of a plan can't be written.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StubError {
    /// A signature that can't be a contract.
    #[error("the signature of contract `{0}` {1}")]
    Signature(String, BadSignature),
    /// A file the parser refuses, or with two symbols of that name.
    #[error("contract `{0}` can't go into `{1}`: the file does not parse, or has it twice")]
    File(String, String),
    /// A new file that no other file can declare as a module.
    #[error("no file can declare the module `{0}`, where a contract is")]
    Module(String),
    /// The parser helper gave no answer.
    #[error("the parser helper could not check the contracts")]
    NoAnswer,
}

/// Whose contract it is, seen from a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The task writes it.
    Owner,
    /// The task uses it.
    User,
}

/// The contracts that the work of `task` has to keep, each once. Code that
/// it owns counts as written by it, also when a task before it wrote it.
#[must_use]
pub fn sides<'a>(plan: &'a Plan, task: &Task) -> Vec<(Side, &'a Contract)> {
    let owned = plan.contracts_kept_by(task);
    let mut used = plan.contracts_called(&task.needs);
    used.retain(|contract| !owned.contains(contract));
    let owned = owned.into_iter().map(|contract| (Side::Owner, contract));
    owned
        .chain(used.into_iter().map(|contract| (Side::User, contract)))
        .collect()
}

/// The files to read before the other functions here: those `contracts` are
/// in, and those that may declare them as modules.
#[must_use]
pub fn files_to_read(contracts: &[&Contract]) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for contract in contracts {
        let path = contract.item.path();
        paths.insert(path.to_owned());
        paths.extend(Module::of(path).into_iter().flat_map(|m| m.parents));
    }
    paths
}

/// `files` that change when each of `contracts` that is not in the code gets
/// its stub, with their new text.
///
/// # Errors
///
/// [`StubError`] for a plan that can't have stubs in this project.
pub fn with_stubs(
    contracts: &[&Contract],
    files: &Files,
    ask: impl Fn(&ContractsAsk) -> Option<Vec<Finding>>,
) -> Result<Files, StubError> {
    let mut changed = Files::new();
    for (path, its) in by_file(contracts) {
        let code = files.get(path).map_or("", String::as_str);
        let findings = question(code, &its, &ask).ok_or(StubError::NoAnswer)?;
        if let Some(text) = stubbed(code, path, &its, &findings)? {
            changed.insert(path.to_owned(), text);
        }
    }
    let new: Vec<String> = changed.keys().cloned().collect();
    for path in new.into_iter().filter(|path| !files.contains_key(path)) {
        let public = contracts
            .iter()
            .any(|c| c.item.path() == path && c.signature.trim_start().starts_with("pub "));
        let Some(module) = Module::of(&path) else {
            continue;
        };
        let text = |path: &String| changed.get(path).or_else(|| files.get(path));
        let parent = module.parents.iter().find_map(|p| Some((p, text(p)?)));
        let (parent, code) = parent.ok_or(StubError::Module(path))?;
        if let Some(text) = declare(code, &module.name, public) {
            changed.insert(parent.clone(), text);
        }
    }
    Ok(changed)
}

/// What is wrong with `contracts` in the `files` of one task, told to its
/// agent, or `None` when it keeps them.
///
/// # Errors
///
/// [`StubError::NoAnswer`], which says nothing about the agent.
pub fn broken(
    contracts: &[(Side, &Contract)],
    files: &Files,
    ask: impl Fn(&ContractsAsk) -> Option<Vec<Finding>>,
) -> Result<Option<Failure>, StubError> {
    let mut problems = Vec::new();
    let all: Vec<&Contract> = contracts.iter().map(|(_, contract)| *contract).collect();
    for (path, its) in by_file(&all) {
        let code = files.get(path).map_or("", String::as_str);
        let findings = question(code, &its, &ask).ok_or(StubError::NoAnswer)?;
        for (contract, finding) in its.into_iter().zip(findings) {
            let side = contracts.iter().find(|(_, c)| c.name == contract.name);
            let side = side.map_or(Side::User, |(side, _)| *side);
            problems.extend(problem(side, contract, finding));
        }
    }
    let message = problems.join("\n");
    Ok((!message.is_empty()).then_some(Failure { message, at: None }))
}

/// One line on a contract that `side` does not keep. All its words are the
/// plan's or fixed.
fn problem(side: Side, contract: &Contract, finding: Finding) -> Option<String> {
    let Contract {
        name,
        item,
        signature,
    } = contract;
    let Finding::Good { code, .. } = finding else {
        return Some(format!("the signature of contract `{name}` is not valid"));
    };
    let what = match (code, side) {
        (CodeState::Same, _) | (CodeState::Empty, Side::User) => return None,
        (CodeState::Empty, Side::Owner) => {
            return Some(format!(
                "`{item}` has no code yet, and contract `{name}` is yours to write"
            ));
        }
        (CodeState::Unreadable, _) => {
            return Some(format!("`{}` does not parse", item.path()));
        }
        (CodeState::Missing, _) => "is gone",
        (CodeState::Twice, _) => "is there twice",
        (CodeState::Different { .. }, _) => "has another signature",
    };
    let must = match side {
        Side::Owner => "Other agents use it, so it must be",
        Side::User => "Another agent writes it, so put it back as",
    };
    Some(format!("`{item}` {what}. {must}: {signature}"))
}

/// `contracts` in groups of one file, in the order of the paths.
fn by_file<'a>(contracts: &[&'a Contract]) -> BTreeMap<&'a str, Vec<&'a Contract>> {
    let mut files: BTreeMap<&str, Vec<&Contract>> = BTreeMap::new();
    for contract in contracts {
        files
            .entry(contract.item.path())
            .or_default()
            .push(contract);
    }
    files
}

fn question(
    code: &str,
    contracts: &[&Contract],
    ask: impl Fn(&ContractsAsk) -> Option<Vec<Finding>>,
) -> Option<Vec<Finding>> {
    ask(&ContractsAsk {
        code: code.to_owned(),
        contracts: contracts.iter().map(|c| AskedContract::new(c)).collect(),
    })
}

/// `code` with the stubs it lacks, or `None` when it has them all.
fn stubbed(
    code: &str,
    path: &str,
    contracts: &[&Contract],
    findings: &[Finding],
) -> Result<Option<String>, StubError> {
    let mut replace = Vec::new();
    let mut append = String::new();
    for (contract, finding) in contracts.iter().zip(findings) {
        let name = &contract.name;
        let (function, state) = match *finding {
            Finding::Bad(why) => return Err(StubError::Signature(name.clone(), why)),
            Finding::Good { function, code } => (function, code),
        };
        match state {
            CodeState::Same | CodeState::Empty => {}
            CodeState::Missing => {
                append.push('\n');
                append.push_str(&stub_in_parent(contract, function));
                append.push('\n');
            }
            CodeState::Different { start, end } => {
                let range = usize::try_from(start).ok().zip(usize::try_from(end).ok());
                let (start, end) = range.ok_or(StubError::NoAnswer)?;
                replace.push((start..end, stub(contract, function)));
            }
            CodeState::Unreadable | CodeState::Twice => {
                return Err(StubError::File(name.clone(), path.to_owned()));
            }
        }
    }
    if replace.is_empty() && append.is_empty() {
        return Ok(None);
    }
    let mut text = code.to_owned();
    // The last one first, so the others stay where they are.
    replace.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, stub) in replace {
        text.replace_range(range, &stub);
    }
    if text.is_empty() {
        append.remove(0);
    } else if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(Some(text + &append))
}

/// The contract with nothing behind it.
fn stub(contract: &Contract, function: bool) -> String {
    let signature = contract.signature.trim();
    if function {
        format!("{signature} {STUB_BODY}")
    } else {
        signature.to_owned()
    }
}

/// The same, in an `impl` when it is a method.
fn stub_in_parent(contract: &Contract, function: bool) -> String {
    let stub = stub(contract, function);
    let symbol = contract.item.symbol().unwrap_or_default();
    match symbol.rsplit_once(QUALNAME_SEPARATOR) {
        None => stub,
        Some((parent, _)) => {
            let inside: Vec<String> = stub.lines().map(|line| format!("    {line}")).collect();
            format!("impl {parent} {{\n{}\n}}", inside.join("\n"))
        }
    }
}

/// The module that a file is.
struct Module {
    name: String,
    /// The files that may declare it, the best first.
    parents: Vec<String>,
}

impl Module {
    /// `None` for the root of a crate, which nothing declares.
    fn of(path: &str) -> Option<Self> {
        let (dir, stem) = split(path.strip_suffix(".rs")?);
        if stem == MOD_STEM {
            return Self::of(&format!("{dir}.rs"));
        }
        let (above, dir_name) = split(dir);
        if dir_name == SRC_DIR {
            let roots = CRATE_ROOTS.map(|root| format!("{dir}/{root}.rs"));
            return (!CRATE_ROOTS.contains(&stem)).then(|| Self {
                name: stem.to_owned(),
                parents: roots.to_vec(),
            });
        }
        let inside = format!("{dir}/{MOD_STEM}.rs");
        let beside = if above.is_empty() {
            format!("{dir_name}.rs")
        } else {
            format!("{above}/{dir_name}.rs")
        };
        Some(Self {
            name: stem.to_owned(),
            parents: vec![beside, inside],
        })
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// `code` with the module `name` declared, or `None` when it has it. It goes
/// after the module before it in the alphabet, as `rustfmt` sorts them, so
/// that two tasks with a new module each rarely change the same place.
fn declare(code: &str, name: &str, public: bool) -> Option<String> {
    let mut after = None;
    let mut end = 0;
    for line in code.split_inclusive('\n') {
        end += line.len();
        let Some(module) = declared(line) else {
            continue;
        };
        if module == name {
            return None;
        }
        if module < name {
            after = Some(end);
        }
    }
    let visible = if public { "pub " } else { "" };
    let at = after.unwrap_or(code.len());
    let (before, rest) = code.split_at(at);
    let gap = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Some(format!("{before}{gap}{visible}mod {name};\n{rest}"))
}

/// The module that `line` declares in a file of its own, at the top level.
fn declared(line: &str) -> Option<&str> {
    let line = line.trim_end();
    let name = line.strip_suffix(';')?.rsplit_once("mod ")?;
    let (visible, name) = name;
    (visible.is_empty() || visible.starts_with("pub")).then_some(name.trim())
}

#[cfg(test)]
#[path = "contracts_tests.rs"]
mod tests;
