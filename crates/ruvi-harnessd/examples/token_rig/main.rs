//! The harness's agent tools on stdio, for `scripts/tokens/measure.py`.
//!
//! Nothing here is confined, so it only serves a throwaway clone that holds
//! the marker file the script writes, and it is never part of a release.
//!
//! `token_rig serve CLONE INDEXER [team]` speaks MCP, one message a line.
//! `token_rig rules CLONE` prints what an agent is told at the start.

mod host;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use collective::mcp::McpHandler;
use collective::store::CollectiveStore;
use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::agent_chat_read::MarkedMessages;
use ruvi_harnessd::agent_diagnostics::EditorDiagnostics;
use ruvi_harnessd::agent_file_create::FileCreates;
use ruvi_harnessd::agent_file_search::FileSearch;
use ruvi_harnessd::agent_find_uses::FindUses;
use ruvi_harnessd::agent_mcp_service::{
    AGENT_TOOLS, AgentCapsuleTools, AgentToolService, McpCaller,
};
use ruvi_harnessd::agent_rules::{self, PROJECT_RULES_FILE};
use ruvi_harnessd::agent_shell_cargo::{ShellCargo, TurnMode};
use ruvi_harnessd::agent_shell_git::ShellGit;
use ruvi_harnessd::agent_surgical::SurgicalReads;
use ruvi_harnessd::agent_surgical_edit::SurgicalEdits;
use ruvi_harnessd::agent_surgical_map::SurgicalMap;
use ruvi_harnessd::agent_verify::{Verifier, VerifyTools};
use ruvi_harnessd::git::Git;
use ruvi_harnessd::worktrees::SavedText;
use serde_json::Value;

use host::{Host, Program};

/// The file that says a directory is a throwaway clone.
const MARKER: &str = ".git/ruvi-token-run";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["rules", clone] => print_rules(Path::new(clone)),
        ["serve", clone, indexer, team @ ..] => {
            serve(Path::new(clone), Path::new(indexer), !team.is_empty())
        }
        _ => Err("usage: token_rig serve CLONE INDEXER [team] | rules CLONE".to_owned()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("token_rig: {problem}");
            ExitCode::FAILURE
        }
    }
}

fn print_rules(clone: &Path) -> Result<(), String> {
    let text =
        std::fs::read_to_string(clone.join(PROJECT_RULES_FILE)).map_err(|err| err.to_string())?;
    let told = agent_rules::tell("", &SavedText::Text(text)).unwrap_or_default();
    writeln!(std::io::stdout(), "{told}").map_err(|err| err.to_string())
}

/// The tools of one agent in build mode, as the daemon assembles them.
fn tools(root: &Path, indexer: PathBuf) -> AgentCapsuleTools {
    let host = Host {
        root: root.to_path_buf(),
        indexer,
    };
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let program = |name| Box::new(Program(name, root.to_path_buf()));
    let cargo = || ShellCargo::new(program("cargo"), root.to_path_buf(), mode.clone());
    let git = || ShellGit::new(program("git"), root.to_path_buf(), mode.clone());
    let source = Box::new(host.clone());
    let reads = Arc::new(SurgicalReads::new(
        source.clone(),
        root.to_path_buf(),
        Some(source.clone()),
    ));
    let checks = VerifyTools {
        cargo: Arc::new(cargo()),
        git: Arc::new(git()),
        hasher: Arc::new(Program("sha256sum", root.to_path_buf())),
        reader: source.clone(),
        indexer: None,
    };
    let data = root.join(".git/collective");
    AgentCapsuleTools::new(McpHandler::new(CollectiveStore::new(data)))
        .with_shell_cargo(cargo())
        .with_shell_git(git())
        .with_verify(Arc::new(Verifier::new(
            checks,
            root.to_path_buf(),
            mode.clone(),
        )))
        .with_diagnostics(Arc::new(EditorDiagnostics::new(root.to_path_buf())))
        .with_marked(Arc::new(MarkedMessages::default()))
        .with_surgical_edits(Arc::new(SurgicalEdits::new(
            reads.clone(),
            source.clone(),
            mode.clone(),
        )))
        .with_file_creates(FileCreates::new(
            reads.clone(),
            source,
            Git::in_dir(root),
            mode.clone(),
        ))
        .with_surgical_reads(reads)
        .with_surgical_map(Arc::new(SurgicalMap::new(Box::new(host.clone()))))
        .with_find_uses(FindUses::new(Box::new(host)))
        .with_file_search(FileSearch::new(program("git"), root.to_path_buf()))
}

/// Adds the definitions of the tools the daemon adds around an agent's own,
/// and fails when a tool an agent may call is missing.
fn complete(answer: &mut Value, team: bool) -> Result<(), String> {
    let Some(list) = answer
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };
    list.push(ruvi_harnessd::agent_help::definition());
    list.push(ruvi_harnessd::agent_memory_search::definition());
    list.push(ruvi_harnessd::agent_memory_propose::definition());
    list.push(ruvi_harnessd::agent_team::definition());
    list.push(ruvi_harnessd::allowed::tool::definition());
    list.push(ruvi_harnessd::allowed::request_tool::definition());
    let missing = AGENT_TOOLS
        .iter()
        .find(|name| !list.iter().any(|tool| tool["name"] == **name));
    if let Some(name) = missing {
        return Err(format!("`{name}` is not listed: add it to the rig"));
    }
    if team {
        list.push(ruvi_harnessd::agent_team_forms::definition());
    }
    Ok(())
}

fn serve(clone: &Path, indexer: &Path, team: bool) -> Result<(), String> {
    let root = clone.canonicalize().map_err(|err| err.to_string())?;
    if !root.join(MARKER).is_file() {
        return Err("not a throwaway clone of scripts/tokens".to_owned());
    }
    let tools = tools(&root, indexer.to_path_buf());
    let caller = McpCaller::new("token-rig");
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|err| err.to_string())?;
        let message = serde_json::from_str(&line).map_err(|err| err.to_string())?;
        if let Some(mut answer) = tools.handle(&caller, &message) {
            complete(&mut answer, team)?;
            writeln!(std::io::stdout(), "{answer}").map_err(|err| err.to_string())?;
        }
    }
    Ok(())
}
