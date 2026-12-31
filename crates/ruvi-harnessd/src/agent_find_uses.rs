//! The `find_uses` tool (`docs/surgical-tools-design.md` §8): who uses one
//! symbol, so the agent knows what a change may break before it makes it,
//! without reading every file that has the name.
//!
//! Where the links come from is a [`UsesSource`]; the answer is rendered by
//! `collective::surgical::uses`.

use std::fmt::{Debug, Write as _};
use std::sync::Arc;

use collective::cartography::graph::SymbolGraph;
use collective::cartography::symbol::SymbolKind;
use collective::surgical::uses::{
    DEFAULT_USES_DEPTH, MAX_USES_DEPTH, UNSURE_MARK, UsesQuery, find_uses,
};
use serde_json::{Value, json};

use crate::agent_surgical::{kind_arg, string_arg};

/// Tool name: who uses a symbol.
pub const TOOL_FIND_USES: &str = "find_uses";
/// The line that counts the Rust files whose uses are not known.
const UNINDEXED_SUFFIX: &str =
    " Rust files could not be indexed, so uses in them are missing; check with search_text";

/// The links of a project's Rust files.
#[derive(Clone, Debug, Default)]
pub struct ProjectUses {
    /// Every symbol and what it names.
    pub graph: Arc<SymbolGraph>,
    /// Rust files left out because they could not be indexed.
    pub unindexed: usize,
}

/// Gives the links of the project's Rust files as they are now.
pub trait UsesSource: Send + Sync + Debug {
    /// The links of every Rust file.
    ///
    /// # Errors
    /// A line for the agent when the files cannot be indexed.
    fn uses(&self) -> Result<ProjectUses, String>;
}

/// One agent's `find_uses`.
#[derive(Debug)]
pub struct FindUses {
    source: Box<dyn UsesSource>,
}

impl FindUses {
    /// Answers from the links `source` gives.
    #[must_use]
    pub fn new(source: Box<dyn UsesSource>) -> Self {
        Self { source }
    }

    /// `find_uses`' answer to `arguments`.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn answer(&self, arguments: &Value) -> Result<String, String> {
        let query = UsesQuery {
            path: string_arg(arguments, "path")?,
            qualname: string_arg(arguments, "qualname")?,
            kind: kind_arg(arguments)?,
            depth: depth_arg(arguments)?,
        };
        let ProjectUses { graph, unindexed } = self.source.uses()?;
        let mut text = find_uses(&graph, query).ok_or_else(|| {
            format!(
                "`{}` has no such symbol `{}`; repo_map with that path_prefix lists its symbols",
                query.path, query.qualname
            )
        })?;
        if unindexed > 0 {
            let _ = writeln!(text, "{unindexed}{UNINDEXED_SUFFIX}");
        }
        Ok(text)
    }
}

/// The optional `depth`, from 1 to [`MAX_USES_DEPTH`].
fn depth_arg(arguments: &Value) -> Result<u32, String> {
    match arguments.get("depth") {
        None | Some(Value::Null) => Ok(DEFAULT_USES_DEPTH),
        Some(value) => value
            .as_u64()
            .and_then(|depth| u32::try_from(depth).ok())
            .filter(|depth| (1..=MAX_USES_DEPTH).contains(depth))
            .ok_or_else(|| format!("`depth` must be a number from 1 to {MAX_USES_DEPTH}")),
    }
}

/// The `tools/list` entry of `find_uses`.
#[must_use]
pub fn definition() -> Value {
    let kinds = SymbolKind::ALL.map(SymbolKind::as_str);
    json!({
        "name": TOOL_FIND_USES,
        "description": format!(
            "Who uses a Rust symbol, as the code is now: call it before you change or remove \
             one, instead of searching for its name. `path` and `qualname` are the ones \
             read_symbol takes. Gives the place of each function or type that uses it, \
             without its text. `depth` (default {DEFAULT_USES_DEPTH}, at most \
             {MAX_USES_DEPTH}) also follows the users of those. Uses are found by name: a \
             line that ends in `{}` is not sure. `use` lines aren't listed, and a use inside a \
             macro, through a trait object or of a function passed without calling it can be \
             missing.",
            UNSURE_MARK.trim_start()
        ),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["path", "qualname"],
            "properties": {
                "path": { "type": "string" },
                "qualname": { "type": "string" },
                "kind": { "type": "string", "enum": kinds },
                "depth": { "type": "integer", "minimum": 1, "maximum": MAX_USES_DEPTH }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_find_uses_tests.rs"]
mod tests;
