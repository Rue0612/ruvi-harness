//! The `repo_map` tool (`docs/surgical-tools-design.md` §2): a compact
//! outline of the project's Rust symbols, one line per file and one per
//! symbol, under a byte budget, so the agent finds what to read without
//! reading whole files.
//!
//! Where the symbols come from is a [`MapSource`]; the tool itself only
//! filters, pages and renders them, through `collective::surgical::map`.
//! When the symbols of every file don't fit, it answers all of the project
//! with less detail, and the agent asks again for the part it needs. Only a
//! call with `after` gets a page of files, which names the `after` path that
//! starts the next one.

use std::collections::BTreeSet;
use std::fmt::{Debug, Write as _};

use collective::cartography::symbol::FileSymbols;
use collective::surgical::map::{DEFAULT_MAP_BYTES, MAX_MAP_BYTES, MapOptions, repo_map};
use collective::surgical::outline::repo_outline;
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

/// Filters passed to [`MapSource::files`] so sources only load and index
/// matching files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapQuery<'a> {
    /// Only files whose path starts with this; empty for every file.
    pub path_prefix: &'a str,
    /// Only files whose path sorts strictly after this.
    pub after: Option<&'a str>,
}

impl MapQuery<'_> {
    /// Whether `path` matches both `path_prefix` and `after`.
    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        path.starts_with(self.path_prefix) && self.after.is_none_or(|after| path > after)
    }
}

/// Gives the symbols of the project's Rust files.
pub trait MapSource: Send + Sync + Debug {
    /// The indexed files matching `query`.
    ///
    /// # Errors
    /// A line for the agent when the files cannot be indexed.
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String>;

    /// The indexed files at the exact `paths`, in any order.
    ///
    /// Defaults to querying every file via [`Self::files`] and retaining
    /// matching paths; sources with indexed storage override this to avoid
    /// scanning unrelated files.
    ///
    /// # Errors
    /// A line for the agent when the files cannot be indexed.
    fn files_at(&self, paths: &[&str]) -> Result<Vec<FileSymbols>, String> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let wanted: BTreeSet<&str> = paths.iter().copied().collect();
        let mut files = self.files(MapQuery::default())?.files;
        files.retain(|file| wanted.contains(file.path()));
        Ok(files)
    }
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
        let query = MapQuery {
            path_prefix: prefix,
            after,
        };
        let MapFiles {
            mut files,
            unindexed,
        } = self.source.files(query)?;
        files.retain(|file| query.matches(file.path()));
        files.sort_by(|left, right| left.path().cmp(right.path()));
        let options = MapOptions {
            path_prefix: prefix,
            max_bytes,
        };
        let map = repo_map(&files, options);
        let outline = (map.files_omitted > 0 && after.is_none())
            .then(|| repo_outline(&files, options))
            .flatten();
        let outlined = outline.is_some();
        let mut text = outline.unwrap_or(map.text);
        if map.files_omitted > 0
            && !outlined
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
            "Outline of the project's Rust symbols as they are now, to find what to read \
             without opening whole files: one line per file, then one indented line per \
             symbol with its kind, name and lines, for read_symbol. When that is over \
             `max_bytes` (default {DEFAULT_MAP_BYTES}, at most {MAX_MAP_BYTES}), it names \
             only the files or directories: call it again with the `path_prefix` of the \
             part you need. `after` gives a page of the files after that path instead."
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
