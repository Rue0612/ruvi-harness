//! The `read_slice` and `read_symbol` tools (`docs/surgical-tools-design.md`
//! §3–4): exact text from one file of the agent's worktree, with its hash,
//! or one `UNCHANGED` line when the agent shows that it already holds it.
//!
//! The path is confined to the worktree first (no `..`, no link out, no
//! `.git`). The file is then read by [`READ_PROGRAM`] in the agent's own
//! Zone C, never by the daemon, and its symbols come from the confined
//! parser helper over **those same bytes**, so a span always describes the
//! text that is answered. A file that is not UTF-8 is refused, never
//! decoded lossily, so the hash is of the file's real bytes.

use std::fmt::Debug;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use collective::cartography::symbol::{FileSymbols, SymbolKind, SymbolRecord};
use collective::cartography::wire::MAX_BLOB_BYTES;
use collective::memory::anchor::TaggedHash;
use collective::surgical::read::{Excerpt, MAX_READ_LINES, read_slice, read_symbol};
use ruvi_harness_sandbox::DEFAULT_CONSOLE_TIMEOUT;
use ruvi_harness_sandbox::path_guard::confine_path;
use serde_json::{Value, json};

use crate::agent_shown::ShownLines;
use crate::agent_surgical_batch::read_batch_in_zone;
use crate::agent_verify::READ_PROGRAM;
use crate::agent_zone_c::{CommandSetup, ZoneCCommand};
use crate::cartography::{BlobIndex, DEFAULT_BLOB_TIMEOUT, IndexerSandbox, SkipCause, index_blobs};
use crate::quotas::LeaseKind;

/// Tool name: read a line range of a file.
pub const TOOL_READ_SLICE: &str = "read_slice";
/// Tool name: read one symbol of a Rust file.
pub const TOOL_READ_SYMBOL: &str = "read_symbol";
/// The largest file these tools read: what the parser helper takes.
pub const MAX_READ_BYTES: u32 = MAX_BLOB_BYTES;
/// [`READ_PROGRAM`]'s option that stops after a number of bytes.
const READ_LIMIT_OPTION: &str = "-c";
/// End of a program's options, so a path is never read as one.
const OPTIONS_END: &str = "--";
/// The exit code of a run that succeeded.
const EXIT_OK: i32 = 0;
/// The worktree's git link and the repository's git directory.
const DOT_GIT: &str = ".git";

/// Reads one worktree file's exact bytes.
pub trait FileReader: Send + Sync + Debug {
    /// The first bytes of `path` (relative to the worktree), at most
    /// `limit` of them, or a line for the agent.
    ///
    /// # Errors
    /// A line for the agent when the file cannot be read.
    fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String>;

    /// Reads up to `limit` bytes of each path in `paths`, in order.
    fn read_batch(&self, paths: &[&str], limit: u32) -> Vec<Result<Vec<u8>, String>> {
        paths.iter().map(|path| self.read(path, limit)).collect()
    }
}

/// Gives the symbols of one file's bytes.
pub trait SymbolSource: Send + Sync + Debug {
    /// The symbols of `bytes`, or a line for the agent.
    ///
    /// # Errors
    /// A line for the agent when the file cannot be indexed.
    fn symbols(&self, bytes: &[u8]) -> Result<Vec<SymbolRecord>, String>;
}

/// [`READ_PROGRAM`] in the agent's Zone C.
#[derive(Debug)]
pub struct ZoneCReader {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
}

impl FileReader for ZoneCReader {
    fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
        let setup = CommandSetup {
            program: READ_PROGRAM,
            target_dir: None,
            home: None,
            fixed: &[],
            env: &[],
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            place: LeaseKind::Small,
        };
        let args = [
            READ_LIMIT_OPTION.to_owned(),
            limit.to_string(),
            OPTIONS_END.to_owned(),
            path.to_owned(),
        ];
        let run = self.zone.run_bytes(&setup, &args)?;
        if run.exit_code == Some(EXIT_OK) {
            Ok(run.stdout)
        } else {
            Err(format!("cannot read `{path}`"))
        }
    }

    fn read_batch(&self, paths: &[&str], limit: u32) -> Vec<Result<Vec<u8>, String>> {
        read_batch_in_zone(&self.zone, paths, limit)
    }
}

impl SymbolSource for IndexerSandbox {
    fn symbols(&self, bytes: &[u8]) -> Result<Vec<SymbolRecord>, String> {
        let answers = index_blobs(&|| self.command(), &[bytes], DEFAULT_BLOB_TIMEOUT)
            .map_err(|err| err.to_string())?;
        match answers.into_iter().next() {
            Some(BlobIndex::Symbols { symbols, .. }) => Ok(symbols),
            Some(BlobIndex::Skipped(SkipCause::ParseError(at))) => Err(format!(
                "the file does not parse at line {}, column {}; use read_slice",
                at.line, at.column
            )),
            Some(BlobIndex::Skipped(_)) => {
                Err("the parser helper skipped this file; use read_slice".to_owned())
            }
            None => Err("the parser helper did not answer".to_owned()),
        }
    }
}

/// One agent's surgical reads.
#[derive(Debug)]
pub struct SurgicalReads {
    reader: Box<dyn FileReader>,
    worktree: PathBuf,
    symbols: Option<Box<dyn SymbolSource>>,
    shown: ShownLines,
}

impl SurgicalReads {
    /// Reads files of `worktree` through `reader`; `read_symbol` needs
    /// `symbols` and reports itself unavailable without it.
    #[must_use]
    pub fn new(
        reader: Box<dyn FileReader>,
        worktree: PathBuf,
        symbols: Option<Box<dyn SymbolSource>>,
    ) -> Self {
        Self {
            reader,
            worktree,
            symbols,
            shown: ShownLines::default(),
        }
    }

    /// Reads the worktree of `zone`, in that Zone C.
    #[must_use]
    pub fn in_zone(zone: &Arc<ZoneCCommand>, indexer: Option<IndexerSandbox>) -> Self {
        let reader = ZoneCReader {
            zone: Arc::clone(zone),
        };
        let symbols = indexer.map(|sandbox| -> Box<dyn SymbolSource> { Box::new(sandbox) });
        Self::new(Box::new(reader), zone.worktree.clone(), symbols)
    }

    /// The lines the agent was shown.
    pub(crate) const fn shown(&self) -> &ShownLines {
        &self.shown
    }

    /// `read_slice`'s answer to `arguments`.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn read_slice(&self, arguments: &Value) -> Result<String, String> {
        let start = line_arg(arguments, "start")?;
        let end = line_arg(arguments, "end")?;
        let known = known_arg(arguments)?;
        let (path, text) = self.file(arguments)?;
        let excerpt = read_slice(&path, &text, start, end).map_err(|err| err.to_string())?;
        self.shown.note(&excerpt.path, &excerpt.text);
        Ok(answer(&excerpt, known.as_ref()))
    }

    /// `read_symbol`'s answer to `arguments`.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn read_symbol(&self, arguments: &Value) -> Result<String, String> {
        let source = self
            .symbols
            .as_ref()
            .ok_or("read_symbol needs the parser helper next to ruvi-harnessd; use read_slice")?;
        let qualname = string_arg(arguments, "qualname")?;
        let kind = kind_arg(arguments)?;
        let known = known_arg(arguments)?;
        let (path, text) = self.file(arguments)?;
        let records = source.symbols(text.as_bytes())?;
        let symbols = FileSymbols::new(path, records).map_err(|err| err.to_string())?;
        let excerpt =
            read_symbol(&symbols, &text, qualname, kind).map_err(|err| err.to_string())?;
        self.shown.note(&excerpt.path, &excerpt.text);
        Ok(answer(&excerpt, known.as_ref()))
    }

    /// The symbols of `text`, the current content of `path`.
    pub(crate) fn symbols_of(&self, path: &str, text: &str) -> Result<FileSymbols, String> {
        let source = self
            .symbols
            .as_ref()
            .ok_or("this needs the parser helper next to ruvi-harnessd; use the slice tool")?;
        let records = source.symbols(text.as_bytes())?;
        FileSymbols::new(path.to_owned(), records).map_err(|err| err.to_string())
    }

    /// The confined repository path in `arguments` and its text.
    pub(crate) fn file(&self, arguments: &Value) -> Result<(String, String), String> {
        let path = confined(&self.worktree, string_arg(arguments, "path")?)?;
        let limit = MAX_READ_BYTES.checked_add(1).ok_or("read limit overflow")?;
        decode_read(path.clone(), self.reader.read(&path, limit))
    }

    /// `path` as a repository path where nothing exists yet.
    pub(crate) fn new_path(&self, path: &str) -> Result<String, String> {
        let path = confined(&self.worktree, path)?;
        match fs::symlink_metadata(self.worktree.join(&path)) {
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(path),
            Ok(_) => Err(format!("`{path}` already exists")),
            Err(_) => Err(format!("`{path}` cannot be created")),
        }
    }

    /// Confines each path in `paths`, reads all confined files in one batch,
    /// and validates size and UTF-8 per file while preserving input order.
    pub(crate) fn files(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        let Some(limit) = MAX_READ_BYTES.checked_add(1) else {
            return paths
                .iter()
                .map(|_| Err("read limit overflow".to_owned()))
                .collect();
        };
        let mut results: Vec<Option<Result<(String, String), String>>> = vec![None; paths.len()];
        let mut to_read: Vec<(usize, String)> = Vec::new();
        for (index, &raw_path) in paths.iter().enumerate() {
            match confined(&self.worktree, raw_path) {
                Ok(path) => to_read.push((index, path)),
                Err(err) => results[index] = Some(Err(err)),
            }
        }
        if !to_read.is_empty() {
            let batch_paths: Vec<&str> = to_read.iter().map(|(_, path)| path.as_str()).collect();
            let raw = self.reader.read_batch(&batch_paths, limit);
            for ((index, path), bytes) in to_read.into_iter().zip(raw) {
                results[index] = Some(decode_read(path, bytes));
            }
        }
        results
            .into_iter()
            .map(|item| item.unwrap_or_else(|| Err("file read did not answer".to_owned())))
            .collect()
    }
}

/// Validates size and UTF-8 for one file read.
fn decode_read(path: String, bytes: Result<Vec<u8>, String>) -> Result<(String, String), String> {
    let bytes = bytes?;
    if u32::try_from(bytes.len()).map_or(true, |len| len > MAX_READ_BYTES) {
        return Err(format!(
            "`{path}` is larger than {MAX_READ_BYTES} bytes; these tools do not read it"
        ));
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("`{path}` is not UTF-8 text"))?;
    Ok((path, text))
}

/// `path` as a repository path inside `worktree`, after following its
/// links; refuses a path that leaves the worktree, names it or goes into
/// git's own files.
pub(crate) fn confined(worktree: &Path, path: &str) -> Result<String, String> {
    let candidate = Path::new(path);
    if path.is_empty() || candidate.is_absolute() {
        return Err("`path` must be relative to the worktree".to_owned());
    }
    let refused = || format!("`{path}` is not a file inside the worktree");
    let resolved = confine_path(worktree, candidate).map_err(|_| refused())?;
    let root = worktree.canonicalize().map_err(|_| refused())?;
    let relative = resolved.strip_prefix(&root).map_err(|_| refused())?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) if part != DOT_GIT => {
                parts.push(part.to_str().ok_or_else(refused)?);
            }
            _ => return Err(refused()),
        }
    }
    if parts.is_empty() {
        return Err(refused());
    }
    Ok(parts.join("/"))
}

/// The excerpt, or its `UNCHANGED` line when `known` is its hash.
fn answer(excerpt: &Excerpt, known: Option<&TaggedHash>) -> String {
    if known.is_some_and(|known| excerpt.matches(known)) {
        excerpt.render_unchanged()
    } else {
        excerpt.render()
    }
}

pub(crate) fn string_arg<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("requires string `{key}`"))
}

pub(crate) fn line_arg(arguments: &Value, key: &str) -> Result<u32, String> {
    arguments
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("`{key}` must be a line number from 1"))
}

/// The optional symbol `kind`.
pub(crate) fn kind_arg(arguments: &Value) -> Result<Option<SymbolKind>, String> {
    match arguments.get("kind").and_then(Value::as_str) {
        None => Ok(None),
        Some(name) => SymbolKind::from_name(name)
            .map(Some)
            .ok_or_else(|| format!("unknown kind `{name}`")),
    }
}

/// The optional `known` hash.
pub(crate) fn known_arg(arguments: &Value) -> Result<Option<TaggedHash>, String> {
    match arguments.get("known") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => TaggedHash::try_from(text.clone())
            .map(Some)
            .map_err(|_| "`known` must be a hash from a TEXT line".to_owned()),
        Some(_) => Err("`known` must be a string".to_owned()),
    }
}

/// The `tools/list` entry of `read_slice`.
#[must_use]
pub fn slice_definition() -> Value {
    json!({
        "name": TOOL_READ_SLICE,
        "description": format!(
            "Read lines start..=end (from 1) of a file in your worktree, byte for byte, \
             after a `TEXT <path> L<start>-<end> <hash>` line; at most {MAX_READ_LINES} \
             lines. Pass `known` with the hash you hold to get one UNCHANGED line instead."
        ),
        "inputSchema": {
            "type": "object",
            "required": ["path", "start", "end"],
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "start": { "type": "integer", "minimum": 1 },
                "end": { "type": "integer", "minimum": 1 },
                "known": { "type": "string" }
            }
        }
    })
}

/// The `tools/list` entry of `read_symbol`.
#[must_use]
pub fn symbol_definition() -> Value {
    let kinds: Vec<&str> = SymbolKind::ALL.iter().map(|kind| kind.as_str()).collect();
    json!({
        "name": TOOL_READ_SYMBOL,
        "description": format!(
            "Read one symbol of a Rust file in your worktree by its qualified name \
             (for example `Parser::parse`), byte for byte, after a TEXT line with its \
             lines and hash; at most {MAX_READ_LINES} lines. Give `kind` when two \
             symbols share the name. Pass `known` with the hash you hold to get one \
             UNCHANGED line instead."
        ),
        "inputSchema": {
            "type": "object",
            "required": ["path", "qualname"],
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "qualname": { "type": "string" },
                "kind": { "type": "string", "enum": kinds },
                "known": { "type": "string" }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_surgical_tests.rs"]
mod tests;
