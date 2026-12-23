//! The `repo_map` tool (`docs/surgical-tools-design.md` §2): a compact
//! outline of the project's Rust symbols, one line per file and one per
//! symbol, under a byte budget, so the agent finds what to read without
//! reading whole files.
//!
//! Where the symbols come from is a [`MapSource`]; the tool itself only
//! filters, pages and renders them, through `collective::surgical::map`.
//! A page that does not hold every file names the `after` path that starts
//! the next one.

use std::fmt::{Debug, Write as _};

use collective::cartography::symbol::FileSymbols;
use collective::surgical::map::{DEFAULT_MAP_BYTES, MAX_MAP_BYTES, MapOptions, repo_map};
use serde_json::{Value, json};

/// Tool name: the outline of the project's symbols.
pub const TOOL_REPO_MAP: &str = "repo_map";
/// The line that names where the next page starts.
const NEXT_PAGE_PREFIX: &str = "next page: repo_map after=";
/// The line that counts the Rust files the map could not index.
const UNINDEXED_SUFFIX: &str =
    " Rust files could not be indexed and are not in the map; read them with read_slice";

/// The indexed files of a map, and how many Rust files could not be
/// indexed (they parse badly, are too large, or the change list was cut).
#[derive(Clone, Debug, Default)]
pub struct MapFiles {
    /// Every indexed file, in any order.
    pub files: Vec<FileSymbols>,
    /// Rust files left out because they could not be indexed.
    pub unindexed: usize,
}

/// Gives the symbols of the project's Rust files.
pub trait MapSource: Send + Sync + Debug {
    /// The indexed files.
    ///
    /// # Errors
    /// A line for the agent when the files cannot be indexed.
    fn files(&self) -> Result<MapFiles, String>;
}

/// One agent's `repo_map`.
#[derive(Debug)]
pub struct SurgicalMap {
    source: Box<dyn MapSource>,
}

impl SurgicalMap {
    /// Maps the files `source` gives.
    #[must_use]
    pub fn new(source: Box<dyn MapSource>) -> Self {
        Self { source }
    }

    /// `repo_map`'s answer to `arguments`.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn repo_map(&self, arguments: &Value) -> Result<String, String> {
        let prefix = optional_str(arguments, "path_prefix")?.unwrap_or_default();
        let after = optional_str(arguments, "after")?;
        let max_bytes = match arguments.get("max_bytes") {
            None | Some(Value::Null) => DEFAULT_MAP_BYTES,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n > 0)
                .ok_or("`max_bytes` must be a positive integer")?
                .min(MAX_MAP_BYTES),
        };
        let MapFiles {
            mut files,
            unindexed,
        } = self.source.files()?;
        files.retain(|file| {
            file.path().starts_with(prefix) && after.is_none_or(|after| file.path() > after)
        });
        files.sort_by(|left, right| left.path().cmp(right.path()));
        let options = MapOptions {
            path_prefix: prefix,
            max_bytes,
        };
        let map = repo_map(&files, options);
        let mut text = map.text;
        if map.files_omitted > 0
            && let Some(last) = map
                .files_shown
                .checked_sub(1)
                .and_then(|index| files.get(index))
        {
            let _ = writeln!(text, "{NEXT_PAGE_PREFIX}{}", last.path());
        }
        if unindexed > 0 {
            let _ = writeln!(text, "{unindexed}{UNINDEXED_SUFFIX}");
        }
        Ok(text)
    }
}

fn optional_str<'a>(arguments: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

/// The `tools/list` entry of `repo_map`.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_REPO_MAP,
        "description": format!(
            "Outline of the project's Rust symbols: one line per file, then one indented \
             line per symbol with its kind, name and lines. `path_prefix` keeps only files \
             under it; `max_bytes` sets the budget (default {DEFAULT_MAP_BYTES}, at most \
             {MAX_MAP_BYTES}). When files are left out, the last line names the `after` \
             path that starts the next page."
        ),
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path_prefix": { "type": "string" },
                "after": { "type": "string" },
                "max_bytes": { "type": "integer", "minimum": 1, "maximum": MAX_MAP_BYTES }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_surgical_map_tests.rs"]
mod tests;
