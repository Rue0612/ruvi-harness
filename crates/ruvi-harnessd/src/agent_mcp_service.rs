//! What an agent may do over its MCP socket, and who is asking.
//!
//! The caller is fixed by the socket the request arrived on (one socket per
//! agent, harness memory design §6), never by the request: fields such as
//! `agent_id` or `trust` in a message are plain data the service ignores.

use std::sync::{Arc, Mutex, PoisonError};

use collective::compact::outputs::OutputStore;
use collective::mcp::{INVALID_PARAMS, METHOD_NOT_FOUND, McpHandler, TOOL_READ_CAPSULE};
use serde_json::{Value, json};

use crate::agent_chat_read::{self, MarkedMessages, TOOL_CHAT_READ};
use crate::agent_diagnostics::{self, EditorDiagnostics, TOOL_LSP_DIAGNOSTICS};
use crate::agent_file_create::{self, FileCreates, TOOL_CREATE_FILE};
use crate::agent_file_search::{self, FileSearch, TOOL_LIST_FILES, TOOL_SEARCH_TEXT};
use crate::agent_find_uses::{self, FindUses, TOOL_FIND_USES};
use crate::agent_help::TOOL_RUVI_HELP;
use crate::agent_memory_propose::TOOL_MEMORY_PROPOSE;
use crate::agent_memory_search::TOOL_MEMORY_SEARCH;
use crate::agent_output_read::{self, TOOL_OUTPUT_READ, tool_error, tool_text};
use crate::agent_shell_cargo::{self, ShellCargo, TOOL_SHELL_CARGO};
use crate::agent_shell_git::{self, ShellGit, TOOL_SHELL_GIT};
use crate::agent_stats::AgentStats;
use crate::agent_surgical::{self, SurgicalReads, TOOL_READ_SLICE, TOOL_READ_SYMBOL};
use crate::agent_surgical_edit::{self, SurgicalEdits, TOOL_EDIT_SLICE, TOOL_EDIT_SYMBOL};
use crate::agent_surgical_map::{self, SurgicalMap, TOOL_REPO_MAP};
use crate::agent_team::{self, TOOL_PROPOSE_TEAM, TeamProposals};
use crate::agent_verify::{self, TOOL_VERIFY, Verifier};
use crate::allowed::request_tool::TOOL_REQUEST_ACCESS;
use crate::allowed::tool::{
    self as allowed_tool, AllowedAnswer, AllowedCommandTool, TOOL_ALLOWED_COMMAND,
};
use crate::tool_plugins::ToolPlugins;

/// JSON-RPC version string.
const JSONRPC_VERSION: &str = "2.0";
/// The MCP method listing tools.
pub(crate) const TOOLS_LIST: &str = "tools/list";
/// The MCP method calling a tool.
pub(crate) const TOOLS_CALL: &str = "tools/call";
/// Tools an agent may see and call: an allowlist, so a tool added to
/// [`McpHandler`] stays hidden from agents until it is reviewed for them.
pub const AGENT_TOOLS: &[&str] = &[
    TOOL_OUTPUT_READ,
    TOOL_SHELL_CARGO,
    TOOL_SHELL_GIT,
    TOOL_ALLOWED_COMMAND,
    TOOL_REQUEST_ACCESS,
    TOOL_VERIFY,
    TOOL_LSP_DIAGNOSTICS,
    TOOL_CHAT_READ,
    TOOL_READ_SLICE,
    TOOL_READ_SYMBOL,
    TOOL_EDIT_SLICE,
    TOOL_EDIT_SYMBOL,
    TOOL_REPO_MAP,
    TOOL_FIND_USES,
    TOOL_LIST_FILES,
    TOOL_SEARCH_TEXT,
    TOOL_CREATE_FILE,
    TOOL_PROPOSE_TEAM,
    TOOL_RUVI_HELP,
    TOOL_MEMORY_SEARCH,
    TOOL_MEMORY_PROPOSE,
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

/// [`McpHandler`] narrowed to what one agent may do: only [`AGENT_TOOLS`];
/// plus `output_read` over this agent's own
/// command outputs, and `shell_cargo`, `shell_git`, `verify`,
/// `lsp_diagnostics`, `chat_read` and `propose_team` when given. One instance serves one agent.
#[derive(Debug)]
pub struct AgentCapsuleTools {
    handler: McpHandler,
    outputs: Mutex<OutputStore>,
    shell_cargo: Option<Arc<ShellCargo>>,
    shell_git: Option<Arc<ShellGit>>,
    allowed: Option<AllowedCommandTool>,
    verify: Option<Arc<Verifier>>,
    stats: Option<Arc<AgentStats>>,
    diagnostics: Option<Arc<EditorDiagnostics>>,
    marked: Option<Arc<MarkedMessages>>,
    reads: Option<Arc<SurgicalReads>>,
    edits: Option<Arc<SurgicalEdits>>,
    map: Option<Arc<SurgicalMap>>,
    uses: Option<FindUses>,
    search: Option<FileSearch>,
    creates: Option<FileCreates>,
    teams: Option<TeamProposals>,
    plugins: Option<ToolPlugins>,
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
            allowed: None,
            verify: None,
            stats: None,
            diagnostics: None,
            marked: None,
            reads: None,
            edits: None,
            map: None,
            uses: None,
            search: None,
            creates: None,
            teams: None,
            plugins: None,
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

    /// Also serves `allowed_command` through `tool`. It is on the list even
    /// before the user allowed one, so the list never changes (decision
    /// 0104).
    #[must_use]
    pub fn with_allowed(mut self, tool: AllowedCommandTool) -> Self {
        self.allowed = Some(tool);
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

    /// Also serves `find_uses` through `uses`.
    #[must_use]
    pub fn with_find_uses(mut self, uses: FindUses) -> Self {
        self.uses = Some(uses);
        self
    }

    /// Also serves `list_files` and `search_text` through `search`.
    #[must_use]
    pub fn with_file_search(mut self, search: FileSearch) -> Self {
        self.search = Some(search);
        self
    }

    /// Also serves `create_file` through `creates`, which refuses it in Plan
    /// turns. It is on the list of every turn: another list would make the
    /// provider read the whole conversation again (decision 0104).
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

    /// Also serves the tools that the user added.
    #[must_use]
    pub fn with_plugins(mut self, plugins: ToolPlugins) -> Self {
        self.plugins = Some(plugins);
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

    /// Notes the answered call in the flight recorder, when there is one.
    fn record(&self, message: &Value, result: &Value) {
        if let Some(stats) = &self.stats {
            let tool = message.pointer("/params/name").and_then(Value::as_str);
            let arguments = message.pointer("/params/arguments").unwrap_or(&Value::Null);
            stats.record_call(tool.unwrap_or_default(), arguments, result);
        }
    }

    /// Refuses another task's capsule and a tool outside [`AGENT_TOOLS`] that
    /// the user didn't add. The capsule tool is not offered (decision 0106);
    /// its check comes first so that offering it again never opens another
    /// task's.
    fn check_call(&self, caller: &McpCaller, message: &Value) -> Result<(), (i64, String)> {
        let params = message.get("params").unwrap_or(&Value::Null);
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let task = params.pointer("/arguments/task_id").and_then(Value::as_str);
        if name == TOOL_READ_CAPSULE && task != Some(caller.agent_id()) {
            return Err((
                INVALID_PARAMS,
                "an agent may read only its own task capsule".to_owned(),
            ));
        }
        let added = self.plugins.as_ref().is_some_and(|tools| tools.has(name));
        if !is_agent_tool(name) && !added {
            return Err((METHOD_NOT_FOUND, format!("unknown tool `{name}`")));
        }
        Ok(())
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
            TOOL_ALLOWED_COMMAND => Some(self.allowed.as_ref().map_or_else(
                || tool_error("allowed_command is not available to this agent"),
                |tool| match tool.execute(arguments) {
                    Ok(AllowedAnswer::List(list)) => self.paged_result(Ok(list)),
                    Ok(AllowedAnswer::Ran(answer)) => self.shell_result(Ok(answer)),
                    Err(line) => tool_error(&line),
                },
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
            TOOL_FIND_USES => Some(self.uses.as_ref().map_or_else(
                || tool_error("find_uses is not available to this agent"),
                |uses| self.paged_result(uses.answer(arguments)),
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
            name => {
                let answer = self.plugins.as_ref()?.call(name, arguments)?;
                Some(self.plugin_result(answer))
            }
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
                    if self.allowed.is_some() {
                        tools.push(allowed_tool::definition());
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
                    if self.uses.is_some() {
                        tools.push(agent_find_uses::definition());
                    }
                    if self.edits.is_some() {
                        tools.push(agent_surgical_edit::slice_definition());
                        tools.push(agent_surgical_edit::symbol_definition());
                    }
                    if self.search.is_some() {
                        tools.push(agent_file_search::list_definition());
                        tools.push(agent_file_search::search_definition());
                    }
                    if self.creates.is_some() {
                        tools.push(agent_file_create::definition());
                    }
                    if self.teams.is_some() {
                        tools.push(agent_team::definition());
                    }
                    let plugins = self.plugins.iter();
                    tools.extend(plugins.flat_map(ToolPlugins::definitions));
                }
                Some(response)
            }
            Some(TOOLS_CALL) => match self.check_call(caller, message) {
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

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": { "code": code, "message": message }
    })
}

#[path = "agent_mcp_answers.rs"]
mod answers;

#[cfg(test)]
#[path = "agent_mcp_chat_tests.rs"]
mod chat_tests;
