//! The `ruvi_help` tool: how to use the Ruvi the user has, with the keys they
//! set (decision `0078`).
//!
//! Ruvi gives its help to the plugin (`help-read`), and the plugin sends it
//! with each prompt. The daemon keeps the last one in memory, for every agent of the project.

use std::fmt::Write as _;
use std::sync::{Arc, PoisonError, RwLock};

use collective::compact::clean_line;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_help_search::search;
use crate::agent_mcp_service::{AgentToolService, McpCaller, TOOLS_CALL, TOOLS_LIST};
use crate::agent_output_read::{tool_error, tool_text};
use crate::agent_stats::AgentStats;

/// Tool name: ask Ruvi's help.
pub const TOOL_RUVI_HELP: &str = "ruvi_help";
/// The key of the help in the `agent/prompt` params: the help, or `null` when
/// the user does not allow it.
pub const PROMPT_KEY: &str = "help";
/// Most lines of a page in one answer.
const PAGE_LINES: usize = 60;
/// Most bytes of a page in one answer, unless its first line is longer.
const PAGE_BYTES: usize = 8 * 1024;
/// Lines shown before the one asked for.
const LINES_BEFORE: usize = 3;
/// How the pages write the leader key.
const LEADER: &str = "<leader>";
/// Why there is no answer, and what to do about it.
const NOT_ALLOWED: &str = "Ruvi's help is not here, because the user has not allowed it. To \
    allow it, they add `help-read` to `allow` in the `[plugin.ruvi-harness]` table of Ruvi's \
    config.toml and restart Ruvi. Tell them so, and don't answer from memory.";

/// Ruvi's help, as `help/topics` and `help/keys` give it.
#[derive(Debug, Deserialize)]
pub(crate) struct Help {
    pub(crate) topics: Vec<Topic>,
    pub(crate) keys: Keys,
}

/// One page.
#[derive(Debug, Deserialize)]
pub(crate) struct Topic {
    pub(crate) name: String,
    title: String,
    aliases: Vec<String>,
    pub(crate) text: String,
}

/// What the keys do now.
#[derive(Debug, Deserialize)]
pub(crate) struct Keys {
    pub(crate) leader: String,
    #[serde(rename = "keys")]
    pub(crate) now: Vec<Key>,
    /// Keys that no longer do what the pages say.
    off: Vec<Key>,
    pub(crate) commands: Vec<Command>,
}

/// One key and what it does.
#[derive(Debug, Deserialize)]
pub(crate) struct Key {
    pub(crate) context: String,
    pub(crate) keys: String,
    desc: String,
}

impl Key {
    /// What it does, without the brackets that mark its letters.
    pub(crate) fn does(&self) -> String {
        clean_line(&self.desc.replace(['[', ']'], ""))
    }
}

/// A command a plugin added.
#[derive(Debug, Deserialize)]
pub(crate) struct Command {
    pub(crate) name: String,
    pub(crate) desc: String,
    pub(crate) args: Vec<Argument>,
}

/// A value a command takes.
#[derive(Debug, Deserialize)]
pub(crate) struct Argument {
    pub(crate) name: String,
    pub(crate) desc: String,
}

/// What an agent asks.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Question {
    query: Option<String>,
    topic: Option<String>,
    line: Option<usize>,
}

impl Help {
    fn answer(&self, question: &Question) -> Result<String, String> {
        let mut text = match (&question.topic, &question.query) {
            (Some(topic), _) => self.page(topic, question.line.unwrap_or(1))?,
            (None, Some(query)) => search(self, query).unwrap_or_else(|| {
                format!(
                    "Nothing in this Ruvi's help matches. Try other English words, or a page: {}\n",
                    self.names()
                )
            }),
            (None, None) => self.contents(),
        };
        let changed = self.changed(&text);
        if !changed.is_empty() {
            text.push_str("\nKeys above that the user changed:\n");
            text.push_str(&changed);
        }
        let leader = &self.keys.leader;
        Ok(format!("{text}\n`{LEADER}` is `{leader}`."))
    }

    fn names(&self) -> String {
        let names: Vec<&str> = self.topics.iter().map(|t| t.name.as_str()).collect();
        names.join(", ")
    }

    /// Every page's name and title.
    fn contents(&self) -> String {
        let line = |topic: &Topic| format!("{}: {}\n", topic.name, topic.title);
        let pages: String = self.topics.iter().map(line).collect();
        format!("Pages:\n{pages}")
    }

    /// The part of page `name` around `line`, counted from 1.
    fn page(&self, name: &str, line: usize) -> Result<String, String> {
        let named = |topic: &&Topic| topic.name == name || topic.aliases.iter().any(|a| a == name);
        let Some(topic) = self.topics.iter().find(named) else {
            return Err(format!("no page `{name}`. Pages: {}", self.names()));
        };
        let (name, count) = (&topic.name, topic.text.lines().count());
        if line > count {
            return Err(format!("{name} has {count} lines"));
        }
        let first = line.saturating_sub(LINES_BEFORE).max(1);
        let (mut text, mut last) = (String::new(), first - 1);
        for line in topic.text.lines().skip(first - 1).take(PAGE_LINES) {
            if !text.is_empty() && text.len() + line.len() > PAGE_BYTES {
                break;
            }
            text.push_str(line);
            text.push('\n');
            last += 1;
        }
        let more = if last < count {
            format!(" (more: line {})", last + 1)
        } else {
            String::new()
        };
        Ok(format!(
            "{name}, lines {first}-{last} of {count}{more}\n\n{text}"
        ))
    }

    /// What `text` says wrong about the keys the user changed.
    fn changed(&self, text: &str) -> String {
        let Keys { leader, off, .. } = &self.keys;
        let written = |key: &&Key| {
            let short = key.keys.strip_prefix(leader.as_str());
            text.contains(&format!("`{}`", key.keys))
                || short.is_some_and(|rest| text.contains(&format!("`{LEADER}{rest}`")))
        };
        let told = off.iter().filter(written).map(|key| self.told(key));
        told.collect()
    }

    /// What became of `key`, whose default the user changed.
    fn told(&self, key: &Key) -> String {
        let here = || self.keys.now.iter().filter(|k| k.context == key.context);
        let now = here().find(|k| k.keys == key.keys).map(Key::does);
        let became = match (now, key.desc.is_empty()) {
            (Some(now), _) => format!("changed and now does: {now}"),
            (None, true) => "turned off".to_owned(),
            (None, false) => "changed".to_owned(),
        };
        let mut line = format!("- `{}` ({}) was {became}.", key.keys, key.context);
        if !key.desc.is_empty() {
            let moved = here().filter(|k| k.desc == key.desc);
            let moved: Vec<String> = moved.map(|k| format!("`{}`", k.keys)).collect();
            let moved = if moved.is_empty() {
                "no key".to_owned()
            } else {
                moved.join(", ")
            };
            let _ = write!(line, " {}: {moved}.", key.does());
        }
        line.push('\n');
        line
    }
}

/// The last help Ruvi gave, shared by every agent. It is never on disk.
#[derive(Clone, Debug, Default)]
pub struct HelpStore(Arc<RwLock<Option<Help>>>);

impl HelpStore {
    /// Takes the help out of the `params` of a prompt. Without one, what came
    /// before stays: that Ruvi did not answer.
    pub fn take(&self, params: &mut Value) {
        let Some(help) = params.as_object_mut().and_then(|p| p.remove(PROMPT_KEY)) else {
            return;
        };
        let help = Option::<Help>::deserialize(help).unwrap_or_else(|err| {
            eprintln!("ruvi-harnessd: cannot read Ruvi's help: {err}");
            None
        });
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = help;
    }

    /// Answers the tool's `arguments`.
    ///
    /// # Errors
    /// Why there is no answer, for the agent.
    pub fn answer(&self, arguments: &Value) -> Result<String, String> {
        let help = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let help = help.as_ref().ok_or(NOT_ALLOWED)?;
        let question = Option::<Question>::deserialize(arguments).map_err(|err| err.to_string())?;
        help.answer(&question.unwrap_or_default())
    }
}

/// An agent's tools, with `ruvi_help`.
pub struct WithHelp {
    tools: Arc<dyn AgentToolService>,
    help: HelpStore,
    stats: Arc<AgentStats>,
}

impl WithHelp {
    /// `tools`, and the tool that answers from `help`.
    #[must_use]
    pub fn new(tools: Arc<dyn AgentToolService>, help: HelpStore, stats: Arc<AgentStats>) -> Self {
        Self { tools, help, stats }
    }
}

impl AgentToolService for WithHelp {
    fn handle(&self, caller: &McpCaller, message: &Value) -> Option<Value> {
        if message["method"] != TOOLS_CALL || message["params"]["name"] != TOOL_RUVI_HELP {
            let mut answer = self.tools.handle(caller, message)?;
            if message["method"] == TOOLS_LIST
                && let Some(tools) = answer.pointer_mut("/result/tools")
                && let Some(tools) = tools.as_array_mut()
            {
                tools.push(definition());
            }
            return Some(answer);
        }
        let id = message.get("id")?;
        let arguments = &message["params"]["arguments"];
        let result = match self.help.answer(arguments) {
            Ok(text) => tool_text(&text),
            Err(line) => tool_error(&line),
        };
        self.stats.record_call(TOOL_RUVI_HELP, arguments, &result);
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_RUVI_HELP,
        "description": "How to use Ruvi, the editor the user works in: the help of the version \
            they have, with the keys they set. Use it for any question about Ruvi instead of \
            what you remember. `query`: a few English words, or a key. `topic` and `line`: \
            read a page. With neither, lists the pages.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "topic": { "type": "string" },
                "line": { "type": "integer", "minimum": 1 }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_help_tests.rs"]
mod tests;
