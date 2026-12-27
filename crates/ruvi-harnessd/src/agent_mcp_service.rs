//! What an agent may do over its MCP socket, and who is asking.
//!
//! The caller is fixed by the socket the request arrived on (one socket per
//! agent, harness memory design §6), never by the request: fields such as
//! `agent_id` or `trust` in a message are plain data the service ignores.

use std::sync::{Arc, Mutex, PoisonError};

use collective::compact::outputs::{MAX_READ_BYTES, MAX_READ_LINES, OutputStore};
use collective::mcp::{INVALID_PARAMS, METHOD_NOT_FOUND, McpHandler, TOOL_READ_CAPSULE};
use serde_json::{Value, json};

use crate::agent_chat_read::{self, MarkedMessages, TOOL_CHAT_READ};
use crate::agent_diagnostics::{self, DiagnosticsAnswer, EditorDiagnostics, TOOL_LSP_DIAGNOSTICS};
use crate::agent_file_create::{self, FileCreates, TOOL_CREATE_FILE};
use crate::agent_file_search::{self, FileSearch, TOOL_LIST_FILES, TOOL_SEARCH_TEXT};
use crate::agent_help::TOOL_RUVI_HELP;
use crate::agent_output_read::{self, TOOL_OUTPUT_READ, tool_error, tool_text};
use crate::agent_shell::{self, Shell, TOOL_SHELL};
use crate::agent_shell_cargo::{self, ShellCargo, TOOL_SHELL_CARGO};
use crate::agent_shell_git::{self, ShellGit, TOOL_SHELL_GIT};
use crate::agent_stats::AgentStats;
use crate::agent_surgical::{self, SurgicalReads, TOOL_READ_SLICE, TOOL_READ_SYMBOL};
use crate::agent_surgical_edit::{self, SurgicalEdits, TOOL_EDIT_SLICE, TOOL_EDIT_SYMBOL};
use crate::agent_surgical_map::{self, SurgicalMap, TOOL_REPO_MAP};
use crate::agent_team::{self, TOOL_PROPOSE_TEAM, TeamProposals};
use crate::agent_verify::{self, TOOL_VERIFY, Verifier};
use crate::agent_zone_c::{EXIT_CODE_META, ShellAnswer};

/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// The MCP method listing tools.
pub(crate) const TOOLS_LIST: &str = "tools/list";
/// The MCP method calling a tool.
pub(crate) const TOOLS_CALL: &str = "tools/call";
/// Tools an agent may see and call: an allowlist, so a tool added to
/// [`McpHandler`] stays hidden from agents until it is reviewed for them.
pub const AGENT_TOOLS: &[&str] = &[
    TOOL_READ_CAPSULE,
    TOOL_OUTPUT_READ,
    TOOL_SHELL_CARGO,
    TOOL_SHELL_GIT,
    TOOL_SHELL,
    TOOL_VERIFY,
    TOOL_LSP_DIAGNOSTICS,
    TOOL_CHAT_READ,
    TOOL_READ_SLICE,
    TOOL_READ_SYMBOL,
    TOOL_EDIT_SLICE,
    TOOL_EDIT_SYMBOL,
    TOOL_REPO_MAP,
    TOOL_LIST_FILES,
    TOOL_SEARCH_TEXT,
    TOOL_CREATE_FILE,
    TOOL_PROPOSE_TEAM,
    TOOL_RUVI_HELP,
];
/// File-editing tools in [`AGENT_TOOLS`].
pub const AGENT_EDIT_TOOLS: &[&str] = &[TOOL_EDIT_SLICE, TOOL_EDIT_SYMBOL, TOOL_CREATE_FILE];
/// Line after a compact answer naming where the full output is.
pub(crate) const FULL_OUTPUT_PREFIX: &str = "full output: output_read ";

/// The agent behind an MCP connection, taken from the socket it connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpCaller {
    agent_id: String,
}

impl McpCaller {
    /// The caller served on `agent_id`'s own socket.
    #[must_use]
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
        }
    }

    /// The agent id (its worktree and task id).
    #[must_use]
    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }
}

/// Answers one MCP JSON-RPC message for `caller`; `None` for notifications.
pub trait AgentToolService: Send + Sync {
    /// Handles `message` sent by `caller`.
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value>;
}

/// [`McpHandler`] narrowed to what one agent may do: only [`AGENT_TOOLS`], and
/// only its own task capsule; plus `output_read` over this agent's own
/// command outputs, and `shell_cargo`, `shell_git`, `shell`, `verify`,
/// `lsp_diagnostics`, `chat_read` and `propose_team` when given. One instance serves one agent.
#[derive(Debug)]
pub struct AgentCapsuleTools {
    handler: McpHandler,
    outputs: Mutex<OutputStore>,
    shell_cargo: Option<Arc<ShellCargo>>,
    shell_git: Option<Arc<ShellGit>>,
    shell: Option<Shell>,
    verify: Option<Arc<Verifier>>,
    stats: Option<Arc<AgentStats>>,
    diagnostics: Option<Arc<EditorDiagnostics>>,
    marked: Option<Arc<MarkedMessages>>,
    reads: Option<Arc<SurgicalReads>>,
    edits: Option<Arc<SurgicalEdits>>,
    map: Option<Arc<SurgicalMap>>,
    search: Option<FileSearch>,
    creates: Option<FileCreates>,
    teams: Option<TeamProposals>,
}

impl AgentCapsuleTools {
    /// Serves `handler`'s tools, narrowed per caller, with an empty output
    /// store.
    #[must_use]
    pub fn new(handler: McpHandler) -> Self {
        Self {
            handler,
            outputs: Mutex::default(),
            shell_cargo: None,
            shell_git: None,
            shell: None,
            verify: None,
            stats: None,
            diagnostics: None,
            marked: None,
            reads: None,
            edits: None,
            map: None,
            search: None,
            creates: None,
            teams: None,
        }
    }

    /// Also records the calls it answers itself in `stats`.
    #[must_use]
    pub fn with_stats(mut self, stats: Arc<AgentStats>) -> Self {
        self.stats = Some(stats);
        self
    }

    /// Also serves `shell_cargo` through `tool`.
    #[must_use]
    pub fn with_shell_cargo(mut self, tool: impl Into<Arc<ShellCargo>>) -> Self {
        self.shell_cargo = Some(tool.into());
        self
    }

    /// Also serves `shell_git` through `tool`.
    #[must_use]
    pub fn with_shell_git(mut self, tool: impl Into<Arc<ShellGit>>) -> Self {
        self.shell_git = Some(tool.into());
        self
    }

    /// Also serves `shell` through `tool`, in Build turns.
    #[must_use]
    pub fn with_shell(mut self, tool: Shell) -> Self {
        self.shell = Some(tool);
        self
    }

    /// Also serves `verify` through `verifier`.
    #[must_use]
    pub fn with_verify(mut self, verifier: Arc<Verifier>) -> Self {
        self.verify = Some(verifier);
        self
    }

    /// Also serves `lsp_diagnostics` from `store`, which the supervisor
    /// refreshes at each prompt.
    #[must_use]
    pub fn with_diagnostics(mut self, store: Arc<EditorDiagnostics>) -> Self {
        self.diagnostics = Some(store);
        self
    }

    /// Also serves `chat_read` from `store`, which the supervisor refreshes
    /// at each prompt.
    #[must_use]
    pub fn with_marked(mut self, store: Arc<MarkedMessages>) -> Self {
        self.marked = Some(store);
        self
    }

    /// Also serves `read_slice` and `read_symbol` through `reads`.
    #[must_use]
    pub fn with_surgical_reads(mut self, reads: Arc<SurgicalReads>) -> Self {
        self.reads = Some(reads);
        self
    }

    /// Also serves `edit_symbol` and `edit_slice` through `edits`.
    #[must_use]
    pub fn with_surgical_edits(mut self, edits: Arc<SurgicalEdits>) -> Self {
        self.edits = Some(edits);
        self
    }

    /// Also serves `repo_map` through `map`.
    #[must_use]
    pub fn with_surgical_map(mut self, map: Arc<SurgicalMap>) -> Self {
        self.map = Some(map);
        self
    }

    /// Also serves `list_files` and `search_text` through `search`.
    #[must_use]
    pub fn with_file_search(mut self, search: FileSearch) -> Self {
        self.search = Some(search);
        self
    }

    /// Also serves `create_file` through `creates`, in Build turns.
    #[must_use]
    pub fn with_file_creates(mut self, creates: FileCreates) -> Self {
        self.creates = Some(creates);
        self
    }

    /// Also serves `propose_team` through `teams`, when there is one.
    #[must_use]
    pub fn with_teams(mut self, teams: Option<TeamProposals>) -> Self {
        self.teams = teams;
        self
    }

    /// Keeps `text` as a full command output and returns the handle that
    /// `output_read` takes.
    pub fn store_output(&self, text: &str) -> String {
        self.outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(text)
    }

    /// A console tool's answer: the compact text and a handle to the full
    /// output, or its refusal line.
    fn shell_result(&self, result: Result<ShellAnswer, String>) -> Value {
        match result {
            Ok(answer) => {
                let handle = self.store_output(&answer.full);
                let mut result =
                    tool_text(&format!("{}\n{FULL_OUTPUT_PREFIX}{handle}", answer.compact));
                result["_meta"] = json!({ EXIT_CODE_META: answer.exit_code });
                result
            }
            Err(line) => tool_error(&line),
        }
    }

    /// `lsp_diagnostics`' answer: the compact list, with a handle to the full
    /// one when the compact list leaves some out.
    fn diagnostics_result(&self, result: Result<DiagnosticsAnswer, String>) -> Value {
        match result {
            Ok(DiagnosticsAnswer {
                compact,
                full: Some(full),
            }) => {
                let handle = self.store_output(&full);
                tool_text(&format!("{compact}\n{FULL_OUTPUT_PREFIX}{handle}"))
            }
            Ok(DiagnosticsAnswer {
                compact,
                full: None,
            }) => tool_text(&compact),
            Err(line) => tool_error(&line),
        }
    }

    /// The answer of `chat_read`, `list_files` or `search_text`: the whole
    /// text, or its first page with a handle to the rest.
    fn paged_result(&self, result: Result<String, String>) -> Value {
        let text = match result {
            Ok(text) => text,
            Err(line) => return tool_error(&line),
        };
        if text.len() <= MAX_READ_BYTES && text.lines().count() <= MAX_READ_LINES {
            return tool_text(&text);
        }
        let handle = self.store_output(&text);
        let outputs = self.outputs.lock().unwrap_or_else(PoisonError::into_inner);
        let page = agent_output_read::first_page(&outputs, &handle);
        tool_text(&format!("{page}\n{FULL_OUTPUT_PREFIX}{handle}"))
    }

    /// Notes the answered call in the flight recorder, when there is one.
    fn record(&self, message: &Value, result: &Value) {
        if let Some(stats) = &self.stats {
            let tool = message.pointer("/params/name").and_then(Value::as_str);
            let arguments = message.pointer("/params/arguments").unwrap_or(&Value::Null);
            stats.record_call(tool.unwrap_or_default(), arguments, result);
        }
    }

    /// Answers a call to a tool this service runs itself, or `None` for one
    /// [`McpHandler`] serves.
    fn own_tool(&self, message: &Value) -> Option<Value> {
        let arguments = message.pointer("/params/arguments").unwrap_or(&Value::Null);
        match message.pointer("/params/name").and_then(Value::as_str)? {
            TOOL_OUTPUT_READ => {
                let outputs = self.outputs.lock().unwrap_or_else(PoisonError::into_inner);
                Some(agent_output_read::call(&outputs, arguments))
            }
            TOOL_SHELL_CARGO => Some(self.shell_cargo.as_ref().map_or_else(
                || tool_error("shell_cargo is not available to this agent"),
                |tool| self.shell_result(tool.execute(arguments)),
            )),
            TOOL_SHELL_GIT => Some(self.shell_git.as_ref().map_or_else(
                || tool_error("shell_git is not available to this agent"),
                |tool| self.shell_result(tool.execute(arguments)),
            )),
            TOOL_SHELL => Some(self.shell.as_ref().map_or_else(
                || tool_error("shell is not available to this agent"),
                |tool| self.shell_result(tool.execute(arguments)),
            )),
            TOOL_VERIFY => Some(self.verify.as_ref().map_or_else(
                || tool_error("verify is not available to this agent"),
                |verifier| self.shell_result(Ok(verifier.run())),
            )),
            TOOL_LSP_DIAGNOSTICS => Some(self.diagnostics.as_ref().map_or_else(
                || tool_error("lsp_diagnostics is not available to this agent"),
                |store| self.diagnostics_result(store.answer(arguments)),
            )),
            TOOL_CHAT_READ => Some(self.marked.as_ref().map_or_else(
                || tool_error("chat_read is not available to this agent"),
                |store| self.paged_result(store.answer(arguments)),
            )),
            name @ (TOOL_READ_SLICE | TOOL_READ_SYMBOL) => Some(self.reads.as_ref().map_or_else(
                || tool_error(&format!("{name} is not available to this agent")),
                |reads| {
                    let answer = if name == TOOL_READ_SLICE {
                        reads.read_slice(arguments)
                    } else {
                        reads.read_symbol(arguments)
                    };
                    answer.map_or_else(|line| tool_error(&line), |text| tool_text(&text))
                },
            )),
            name @ (TOOL_EDIT_SLICE | TOOL_EDIT_SYMBOL) => Some(self.edits.as_ref().map_or_else(
                || tool_error(&format!("{name} is not available to this agent")),
                |edits| {
                    let answer = if name == TOOL_EDIT_SLICE {
                        edits.edit_slice(arguments)
                    } else {
                        edits.edit_symbol(arguments)
                    };
                    answer.map_or_else(|line| tool_error(&line), |text| tool_text(&text))
                },
            )),
            TOOL_REPO_MAP => Some(self.map.as_ref().map_or_else(
                || tool_error("repo_map is not available to this agent"),
                |map| {
                    map.repo_map(arguments)
                        .map_or_else(|line| tool_error(&line), |text| tool_text(&text))
                },
            )),
            name @ (TOOL_LIST_FILES | TOOL_SEARCH_TEXT) => Some(self.search.as_ref().map_or_else(
                || tool_error(&format!("{name} is not available to this agent")),
                |search| {
                    self.paged_result(if name == TOOL_LIST_FILES {
                        search.list_files(arguments)
                    } else {
                        search.search_text(arguments)
                    })
                },
            )),
            TOOL_CREATE_FILE => Some(self.creates.as_ref().map_or_else(
                || tool_error("create_file is not available to this agent"),
                |creates| {
                    creates
                        .create_file(arguments)
                        .map_or_else(|line| tool_error(&line), |text| tool_text(&text))
                },
            )),
            TOOL_PROPOSE_TEAM => Some(self.teams.as_ref().map_or_else(
                || tool_error("propose_team is not available to this agent"),
                |teams| {
                    let answer = teams.propose(arguments);
                    answer.map_or_else(|line| tool_error(&line), |text| tool_text(&text))
                },
            )),
            _ => None,
        }
    }
}

impl AgentToolService for AgentCapsuleTools {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        let id = message.get("id")?;
        match message.get("method").and_then(Value::as_str) {
            Some(TOOLS_LIST) => {
                let mut response = self.handler.handle(message)?;
                if let Some(tools) = response
                    .pointer_mut("/result/tools")
                    .and_then(Value::as_array_mut)
                {
                    tools.retain(|tool| tool["name"].as_str().is_some_and(is_agent_tool));
                    tools.push(agent_output_read::definition());
                    if self.shell_cargo.is_some() {
                        tools.push(agent_shell_cargo::definition());
                    }
                    if self.shell_git.is_some() {
                        tools.push(agent_shell_git::definition());
                    }
                    if self.shell.as_ref().is_some_and(Shell::is_offered) {
                        tools.push(agent_shell::definition());
                    }
                    if self.verify.is_some() {
                        tools.push(agent_verify::definition());
                    }
                    if self.diagnostics.is_some() {
                        tools.push(agent_diagnostics::definition());
                    }
                    if self.marked.is_some() {
                        tools.push(agent_chat_read::definition());
                    }
                    if self.reads.is_some() {
                        tools.push(agent_surgical::slice_definition());
                        tools.push(agent_surgical::symbol_definition());
                    }
                    if self.map.is_some() {
                        tools.push(agent_surgical_map::definition());
                    }
                    if self.edits.is_some() {
                        tools.push(agent_surgical_edit::slice_definition());
                        tools.push(agent_surgical_edit::symbol_definition());
                    }
                    if self.search.is_some() {
                        tools.push(agent_file_search::list_definition());
                        tools.push(agent_file_search::search_definition());
                    }
                    if self.creates.as_ref().is_some_and(FileCreates::is_offered) {
                        tools.push(agent_file_create::definition());
                    }
                    if self.teams.is_some() {
                        tools.push(agent_team::definition());
                    }
                }
                Some(response)
            }
            Some(TOOLS_CALL) => match check_call(caller, message) {
                Ok(()) => match self.own_tool(message) {
                    Some(result) => {
                        self.record(message, &result);
                        Some(json!({
                        "jsonrpc": JSONRPC_VERSION,
                        "id": id,
                            "result": result,
                        }))
                    }
                    None => self.handler.handle(message),
                },
                Err((code, text)) => Some(error_response(id, code, &text)),
            },
            _ => self.handler.handle(message),
        }
    }
}

fn is_agent_tool(name: &str) -> bool {
    AGENT_TOOLS.contains(&name)
}

/// Refuses a tool outside [`AGENT_TOOLS`] and another task's capsule.
fn check_call(caller: &McpCaller, message: &Value) -> Result<(), (i64, String)> {
    let params = message.get("params").unwrap_or(&Value::Null);
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    if !is_agent_tool(name) {
        return Err((METHOD_NOT_FOUND, format!("unknown tool `{name}`")));
    }
    let task = params.pointer("/arguments/task_id").and_then(Value::as_str);
    if name == TOOL_READ_CAPSULE && task != Some(caller.agent_id()) {
        return Err((
            INVALID_PARAMS,
            "an agent may read only its own task capsule".to_owned(),
        ));
    }
    Ok(())
}

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": { "code": code, "message": message }
    })
}

#[cfg(test)]
#[path = "agent_mcp_chat_tests.rs"]
mod chat_tests;
