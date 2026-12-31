//! Reads the command that the user wrote: one program and its arguments.
//!
//! No shell ever reads it. So that it never means something else than it
//! seems to, a text is refused when a shell would do more with it than split
//! it into words.

use std::collections::BTreeSet;
use std::path::Path;

use ruvi_harness_sandbox::is_guarded_in_worktree;

use crate::hidden_chars::is_hidden;

/// Longest command, in bytes. The user reads all of it.
pub const MAX_COMMAND_BYTES: usize = 1024;
/// What a shell gives a meaning to outside quotes.
const SHELL_CHARS: &str = "|&;<>(){}[]$`\\*?!#~";
/// What it still does inside double quotes.
const DOUBLE_QUOTED_CHARS: &str = "$`\\!";
/// Separates the parts of a path. A program without one is looked up in `PATH`.
const PATH_SEPARATOR: char = '/';
/// Separates an option or a variable from its value.
const VALUE_SEPARATOR: char = '=';

/// Why a command can't be allowed, for the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// No program.
    #[error("write the command")]
    Empty,
    /// Longer than [`MAX_COMMAND_BYTES`].
    #[error("the command is longer than {MAX_COMMAND_BYTES} bytes")]
    TooLong,
    /// A character that nobody would see.
    #[error("the command has a character that is not shown, or a line break")]
    Hidden,
    /// A character that only a shell understands.
    #[error(
        "no shell runs the command, so `{0}` has no meaning; put it in single quotes to use it as text"
    )]
    Shell(char),
    /// A quote that isn't closed.
    #[error("a quote is not closed")]
    OpenQuote,
    /// A variable in place of the program.
    #[error("the environment is always the same; start with the program")]
    Assignment,
    /// A path from the root of the computer.
    #[error(
        "`{0}` is not a path of the project; write paths from its root, such as `scripts/gen.sh`"
    )]
    Absolute(String),
    /// A path that goes up.
    #[error("`{0}` can leave the project; write paths without `..`")]
    Outside(String),
    /// A path that sandboxes hide or protect.
    #[error("agents can't use `{0}`: it holds secrets or settings")]
    Guarded(String),
}

/// One program and its arguments, exactly as they run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExactCommand {
    text: String,
    program: String,
    args: Vec<String>,
    paths: BTreeSet<String>,
}

impl ExactCommand {
    /// Reads `text`.
    ///
    /// # Errors
    /// Why it can't be allowed.
    pub fn parse(text: &str) -> Result<Self, CommandError> {
        let text = text.trim_matches(' ');
        if text.len() > MAX_COMMAND_BYTES {
            return Err(CommandError::TooLong);
        }
        let mut words = split(text)?.into_iter();
        let program = words
            .next()
            .filter(|program| !program.is_empty())
            .ok_or(CommandError::Empty)?;
        if program.contains(VALUE_SEPARATOR) {
            return Err(CommandError::Assignment);
        }
        let args: Vec<String> = words.collect();
        let paths = watched(&program, &args)?;
        Ok(Self {
            text: text.to_owned(),
            program,
            args,
            paths,
        })
    }

    /// The command as the user wrote it.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The program: a name to look up in `PATH`, or a path of the project.
    #[must_use]
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Its arguments.
    #[must_use]
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Whether the program is a file of the project, not of the computer.
    #[must_use]
    pub fn is_in_project(&self) -> bool {
        self.program.contains(PATH_SEPARATOR)
    }

    /// The program's path from the project's root, when it is in the project.
    #[must_use]
    pub fn project_program(&self) -> Option<String> {
        if self.is_in_project() {
            from_root(&self.program).ok().flatten()
        } else {
            None
        }
    }

    /// Every path from the project's root that the command could name.
    #[must_use]
    pub const fn paths(&self) -> &BTreeSet<String> {
        &self.paths
    }

    /// Whether both run the same, however they are written.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        (&self.program, &self.args) == (&other.program, &other.args)
    }
}

/// The words of `text`, as any shell would split them.
fn split(text: &str) -> Result<Vec<String>, CommandError> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.chars() {
        if is_hidden(c) || (c.is_whitespace() && c != ' ') {
            return Err(CommandError::Hidden);
        }
        match quote {
            Some(open) if open == c => quote = None,
            Some('"') if DOUBLE_QUOTED_CHARS.contains(c) => return Err(CommandError::Shell(c)),
            None if SHELL_CHARS.contains(c) => return Err(CommandError::Shell(c)),
            None if c == ' ' => words.extend(word.take()),
            None if matches!(c, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            _ => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(CommandError::OpenQuote);
    }
    words.extend(word);
    Ok(words)
}

/// The paths that the words could name: each whole word, and what follows its
/// first `=`. Which of them exist, only the worktree says.
fn watched(program: &str, args: &[String]) -> Result<BTreeSet<String>, CommandError> {
    let program = Some(program).filter(|name| name.contains(PATH_SEPARATOR) || *name == "..");
    let words = program.into_iter().chain(args.iter().map(String::as_str));
    let mut paths = BTreeSet::new();
    for word in words {
        let value = word.split_once(VALUE_SEPARATOR).map(|(_, value)| value);
        for part in [Some(word), value].into_iter().flatten() {
            paths.extend(from_root(part)?);
        }
    }
    Ok(paths)
}

/// `path` in its shortest form. `None` for the root itself.
fn from_root(path: &str) -> Result<Option<String>, CommandError> {
    if path.starts_with(PATH_SEPARATOR) {
        return Err(CommandError::Absolute(path.to_owned()));
    }
    let parts = path.split(PATH_SEPARATOR);
    let parts: Vec<&str> = parts.filter(|part| !matches!(*part, "" | ".")).collect();
    if parts.contains(&"..") {
        return Err(CommandError::Outside(path.to_owned()));
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let shortest = parts.join("/");
    if is_guarded_in_worktree(Path::new(&shortest)) {
        return Err(CommandError::Guarded(path.to_owned()));
    }
    Ok(Some(shortest))
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod tests;
