//! The `memory_propose` tool: an agent writes down a place or a command for
//! the next ones (`docs/memory-design.md` §5 and §6, decision `0103`).
//!
//! What it writes is seen in its own task only, until the user says yes. The
//! daemon checks what it can by itself: the places exist, the command ran and
//! passed, there is no secret, and the code map doesn't tell it already.

use collective::cartography::symbol::FileSymbols;
use collective::memory::anchor::Anchor;
use collective::memory::note::{MAX_ANCHORS, MAX_TITLE_CHARS};
use collective::memory::proposals::{file_anchor, map_finds};
use collective::memory::provenance::Provenance;
use collective::memory::store::{MemoryError, NewNote, StoredNote, command_key};
use ruvi_harness_sandbox::{
    CargoShimDecision, ExecutionMode, ScanVerdict, SecretScanner, classify_cargo,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_memory_search::{AgentNotes, NotesTask};
use crate::agent_stats::now_ms;
use crate::agent_surgical_map::MapQuery;
use crate::hidden_chars::{is_hidden, show_hidden_lines};
use crate::log::say;

/// Tool name: write a note for the next agents.
pub const TOOL_MEMORY_PROPOSE: &str = "memory_propose";
/// Most notes of one task that wait for the user, who reads them all.
pub const MAX_WAITING: usize = 5;
/// The program of a command that a note may give.
const CARGO: &str = "cargo";
/// Starts the first line of a note about a command.
pub(crate) const COMMAND_START: &str = "Command: ";
/// Between a file and a symbol in it.
const SYMBOL_JOIN: char = ' ';
/// Starts what an agent hears of a note that is refused.
pub(crate) const NOT_NOTED: &str = "not noted: ";
const NOTED: &str = "Noted. The user decides whether other tasks get it. Go on with your work.";
const PLAN_REFUSAL: &str = "no notes are written in Plan mode";
const STOPPED: &str = "not noted: something in this chat broke a rule, so nobody gets its notes";
const NOT_READY: &str = "the memory can't be written now; go on without it";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    title: String,
    text: String,
    at: Vec<String>,
    #[serde(default)]
    command: Option<String>,
}

impl AgentNotes {
    /// Answers the tool's `arguments`, in a turn of `mode`.
    ///
    /// # Errors
    /// Why there is no note, for the agent.
    pub fn propose(&self, mode: ExecutionMode, arguments: &Value) -> Result<String, String> {
        if mode != ExecutionMode::Build && !self.in_project_chat {
            return Err(PLAN_REFUSAL.to_owned());
        }
        let asked = Proposal::deserialize(arguments).map_err(|err| err.to_string())?;
        let task = self.task.get().ok_or(NOT_READY)?;
        self.refuse_secrets(task, arguments)?;
        let mut body = plain(&asked.title, &asked.text)?;
        if let Some(command) = &asked.command {
            body = format!("{COMMAND_START}{}\n{body}", self.passed(command)?);
        }
        let anchors = self.new_places(&asked.title, &asked.at, asked.command.is_some())?;
        self.write(
            task,
            NewNote {
                title: asked.title.trim().to_owned(),
                body,
                task: Some(task.id.clone()),
                provenance: Provenance::Agent {
                    agent_id: self.agent.clone(),
                    session_id: task.id.clone(),
                },
                anchors,
                evidence: None,
            },
        )
    }

    /// Stops the notes of this agent's task, those that wait and those the
    /// user kept, since a secret was seen leaving it.
    pub fn quarantine(&self) {
        if let Some(task) = self.task.get() {
            self.memory
                .with(|memory| memory.quarantine(now_ms(), &task.id));
        }
    }

    /// The anchors of the places `at`, when the title says something that a
    /// search of the code map doesn't. A note about a `command` tells the
    /// command, whatever the map finds.
    pub(crate) fn new_places(
        &self,
        title: &str,
        at: &[String],
        command: bool,
    ) -> Result<Vec<Anchor>, String> {
        let anchors = self.places(at)?;
        if !command {
            let files = self.map.files(MapQuery::default())?.files;
            let known = |place: &Anchor| map_finds(&files, title, place);
            if anchors.iter().any(known) {
                return Err(
                    "not noted: a search for the words of the title already finds this place"
                        .to_owned(),
                );
            }
        }
        Ok(anchors)
    }

    pub(crate) fn refuse_secrets(&self, task: &NotesTask, arguments: &Value) -> Result<(), String> {
        let found = SecretScanner::new(&task.secrets).scan_str(&arguments.to_string());
        if found == ScanVerdict::Clean {
            return Ok(());
        }
        if matches!(found, ScanVerdict::CanaryTriggered { .. }) {
            say("an agent tried to write a canary in the memory; its notes are quarantined");
            self.quarantine();
        }
        Err("not noted: it has what looks like a secret".to_owned())
    }

    /// `command` on one line, when its last run in this project passed.
    pub(crate) fn passed(&self, command: &str) -> Result<String, String> {
        let words: Vec<&str> = command.split_whitespace().collect();
        // The memory knows a run by the arguments that `shell_cargo` gave it.
        let run = words
            .split_first()
            .filter(|(program, _)| **program == CARGO);
        let Some(CargoShimDecision::Run { args, .. }) = run.map(|(_, args)| classify_cargo(args))
        else {
            return Err(format!("`command` must be a `{CARGO}` test command"));
        };
        let key = command_key(&args);
        let passed = self
            .memory
            .with(|memory| Ok(memory.last_run_passed(&key)))
            .ok_or(NOT_READY)?;
        if !passed {
            return Err(
                "not noted: this exact command was not seen passing tests with shell_cargo"
                    .to_owned(),
            );
        }
        Ok(show_hidden_lines(&words.join(" ")))
    }

    /// The anchors of `at` in the agent's files as they are now.
    fn places(&self, at: &[String]) -> Result<Vec<Anchor>, String> {
        if !(1..=MAX_ANCHORS).contains(&at.len()) {
            return Err(format!("`at` takes 1 to {MAX_ANCHORS} places"));
        }
        let named: Vec<(&str, Option<&str>)> = at
            .iter()
            .map(|place| match place.trim().split_once(SYMBOL_JOIN) {
                Some((path, symbol)) => (path, Some(symbol.trim())),
                None => (place.trim(), None),
            })
            .collect();
        let mut of_symbols: Vec<&str> = named
            .iter()
            .filter_map(|(path, symbol)| symbol.map(|_| *path))
            .collect();
        of_symbols.sort_unstable();
        of_symbols.dedup();
        let map = if of_symbols.is_empty() {
            Vec::new()
        } else {
            self.map.files_at(&of_symbols)?
        };
        let whole: Vec<&str> = named
            .iter()
            .filter(|(_, symbol)| symbol.is_none())
            .map(|(path, _)| *path)
            .collect();
        let texts = if whole.is_empty() {
            Vec::new()
        } else {
            self.texts.texts(&whole)
        };
        let mut texts = texts.into_iter();
        let mut anchors = Vec::new();
        for (path, symbol) in named {
            let anchor = if let Some(symbol) = symbol {
                symbol_anchor(&map, path, symbol)?
            } else {
                let read = texts.next().ok_or("the files can't be read")?;
                let (path, text) = read?;
                file_anchor(&path, &text)
            };
            if !anchors.contains(&anchor) {
                anchors.push(anchor);
            }
        }
        Ok(anchors)
    }

    fn write(&self, task: &NotesTask, note: NewNote) -> Result<String, String> {
        let mut refused = None;
        let written = self.memory.with(|memory| {
            if memory.is_stopped(&task.id) {
                refused = Some(STOPPED.to_owned());
                return Ok(());
            }
            let waiting = memory.waiting(&task.id);
            if waiting.len() >= MAX_WAITING {
                refused = Some(format!(
                    "not noted: {MAX_WAITING} notes already wait for the user"
                ));
                return Ok(());
            }
            let same = |old: &StoredNote| {
                let known = old.status.promoted || old.frontmatter.task == note.task;
                known && old.frontmatter.title == note.title
            };
            if memory.notes().any(same) {
                refused = Some("not noted: a note with this title exists".to_owned());
                return Ok(());
            }
            match memory.add(now_ms(), note) {
                Ok(_) => Ok(()),
                // What the agent can put right.
                Err(MemoryError::Note(why)) => {
                    refused = Some(why.to_string());
                    Ok(())
                }
                Err(err) => Err(err),
            }
        });
        match (written, refused) {
            (_, Some(why)) => Err(why),
            (Some(()), None) => Ok(NOTED.to_owned()),
            (None, None) => Err(NOT_READY.to_owned()),
        }
    }
}

/// `text` as a note keeps it, under `title`.
pub(crate) fn plain(title: &str, text: &str) -> Result<String, String> {
    if title.chars().any(is_hidden) {
        return Err("`title` must be one plain line".to_owned());
    }
    let body = show_hidden_lines(text.trim());
    if body.is_empty() {
        return Err("`text` is empty".to_owned());
    }
    Ok(body)
}

/// `anchor` as `at` names it, and as the user reads it.
pub(crate) fn place_of(anchor: &Anchor) -> String {
    match anchor {
        Anchor::File { path, .. } => path.clone(),
        Anchor::Symbol { path, qualname, .. } => format!("{path}{SYMBOL_JOIN}{qualname}"),
        Anchor::Repo {} => String::new(),
    }
}

/// The one symbol `name` of the file at `path`.
fn symbol_anchor(map: &[FileSymbols], path: &str, name: &str) -> Result<Anchor, String> {
    let unknown = || format!("no single symbol `{name}` in `{path}`");
    let file = map.iter().find(|file| file.path() == path);
    let file = file.ok_or_else(unknown)?;
    let mut found = file.symbols().iter().filter(|known| known.qualname == name);
    let symbol = found.next().ok_or_else(unknown)?;
    if found.next().is_some() {
        return Err(unknown());
    }
    file.anchor(name, symbol.kind).map_err(|_| unknown())
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_MEMORY_PROPOSE,
        "description": "Write down one thing that cost you time to find and that names don't \
            tell, for agents after you: where something is, or a test command that passed \
            (`command`). Never an overview. `at`: its files, each as `path` or `path symbol`. \
            The user reads it.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "title": { "type": "string", "maxLength": MAX_TITLE_CHARS },
                "text": { "type": "string" },
                "at": { "type": "array", "items": { "type": "string" } },
                "command": { "type": "string" }
            },
            "required": ["title", "text", "at"]
        }
    })
}

#[cfg(test)]
#[path = "agent_memory_propose_tests.rs"]
mod tests;
