//! `repo_map`: a compact, byte-stable outline of a tree's symbols
//! (`docs/surgical-tools-design.md` §2).
//!
//! One line per file, then one indented line per symbol: its kind, the last
//! segment of its qualname, and its line span. Nesting follows the qualname,
//! so a method sits under its `impl`. Files come sorted by path and symbols
//! by line, so the same tree always renders the same bytes (a stable prompt
//! prefix, `docs/memory-design.md` §7). The map stops at a byte budget and
//! says how much it left out, so the agent narrows the prefix instead of
//! paying for a whole large tree.

use std::fmt::Write as _;

use super::read::push_display_path;
use crate::cartography::names::qualname_segments;
use crate::cartography::symbol::{FileSymbols, SymbolRecord};

/// Default byte budget of one map.
pub const DEFAULT_MAP_BYTES: usize = 16 * 1024;

/// Largest byte budget a caller may ask for.
pub const MAX_MAP_BYTES: usize = 256 * 1024;

/// Indentation added per nesting level.
pub const MAP_INDENT: &str = "  ";

/// Keyword that starts the map's first line.
pub const MAP_KEYWORD: &str = "MAP";

/// What to put in a map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapOptions<'a> {
    /// Only files whose path starts with this; empty for every file.
    pub path_prefix: &'a str,
    /// Byte budget, capped at [`MAX_MAP_BYTES`].
    pub max_bytes: usize,
}

impl MapOptions<'_> {
    /// The byte budget, never past [`MAX_MAP_BYTES`].
    pub(super) fn budget(&self) -> usize {
        self.max_bytes.min(MAX_MAP_BYTES)
    }
}

impl Default for MapOptions<'_> {
    fn default() -> Self {
        Self {
            path_prefix: "",
            max_bytes: DEFAULT_MAP_BYTES,
        }
    }
}

/// A rendered map and what it left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoMap {
    /// The rendering.
    pub text: String,
    /// Files listed.
    pub files_shown: usize,
    /// Files that matched the prefix but did not fit the budget.
    pub files_omitted: usize,
    /// Symbols of the omitted files.
    pub symbols_omitted: usize,
}

/// Renders the outline of `files` under `options`.
#[must_use]
pub fn repo_map<'a>(
    files: impl IntoIterator<Item = &'a FileSymbols>,
    options: MapOptions<'_>,
) -> RepoMap {
    let budget = options.budget();
    let mut selected: Vec<&FileSymbols> = files
        .into_iter()
        .filter(|file| file.path().starts_with(options.path_prefix))
        .collect();
    selected.sort_by(|left, right| left.path().cmp(right.path()));
    let total_symbols: usize = selected.iter().map(|file| file.symbols().len()).sum();

    let mut body = String::new();
    let mut files_shown = 0;
    let mut symbols_shown = 0;
    for file in &selected {
        let block = render_file(file);
        if body.len() + block.len() > budget {
            break;
        }
        body.push_str(&block);
        files_shown += 1;
        symbols_shown += file.symbols().len();
    }
    let files_omitted = selected.len() - files_shown;
    let symbols_omitted = total_symbols - symbols_shown;

    let mut text = String::with_capacity(body.len() + TRAILER_SLACK);
    let _ = writeln!(
        text,
        "{MAP_KEYWORD} {} files, {total_symbols} symbols",
        selected.len()
    );
    text.push_str(&body);
    if files_omitted > 0 {
        let _ = writeln!(
            text,
            "… {files_omitted} more files ({symbols_omitted} symbols) not shown; narrow the path prefix"
        );
    }
    RepoMap {
        text,
        files_shown,
        files_omitted,
        symbols_omitted,
    }
}

/// Room for the header and the trailer lines.
const TRAILER_SLACK: usize = 128;

fn render_file(file: &FileSymbols) -> String {
    let mut symbols: Vec<&SymbolRecord> = file.symbols().iter().collect();
    symbols.sort_by(|left, right| {
        (left.lines.start, &left.qualname, left.kind).cmp(&(
            right.lines.start,
            &right.qualname,
            right.kind,
        ))
    });
    let mut out = String::new();
    push_display_path(&mut out, file.path());
    out.push('\n');
    for symbol in symbols {
        let segments: Vec<&str> = qualname_segments(&symbol.qualname).collect();
        let depth = segments.len();
        let name = segments.last().copied().unwrap_or(&symbol.qualname);
        for _ in 0..depth {
            out.push_str(MAP_INDENT);
        }
        let _ = writeln!(
            out,
            "{} {name} L{}-{}",
            symbol.kind, symbol.lines.start, symbol.lines.end
        );
    }
    out
}
