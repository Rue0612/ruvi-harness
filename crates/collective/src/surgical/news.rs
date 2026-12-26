//! What changed in the code an agent read, once someone else's work entered
//! its files (`docs/collective-design.md` §5).
//!
//! Only names and declarations are told, never a body: the agent reads again
//! what it needs.

use std::fmt::Write as _;

use super::lines_with_endings;
use super::read::{index, line_count};
use crate::cartography::symbol::{FileSymbols, SymbolKind, SymbolRecord};

/// Longest declaration told; what is past it is cut.
const MAX_DECLARATION_CHARS: usize = 300;
/// Ends a declaration that was cut.
const CUT: &str = "…";
/// Opens a line comment, and an attribute.
const COMMENT: &str = "//";
const ATTRIBUTE: &str = "#";

/// One symbol the agent read that is not the same any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedSymbol {
    /// Its file-local qualified name.
    pub qualname: String,
    /// Its kind.
    pub kind: SymbolKind,
    /// The declaration the agent read.
    pub before: String,
    /// The declaration now; `None` when the symbol is gone.
    pub after: Option<String>,
}

impl ChangedSymbol {
    /// What the agent is told, one or more lines, each ending in a break.
    #[must_use]
    pub fn render(&self) -> String {
        let Self {
            qualname,
            kind,
            before,
            after,
        } = self;
        let mut text = String::new();
        let _ = match after {
            None => writeln!(text, "  you read {kind} `{qualname}`, which is gone"),
            Some(after) if after == before => writeln!(
                text,
                "  you read {kind} `{qualname}`, which changed inside; its declaration is the same"
            ),
            Some(after) => writeln!(
                text,
                "  you read {kind} `{qualname}`, which changed\n    before: {before}\n    now:    {after}"
            ),
        };
        text
    }
}

/// A file's text and the symbols indexed from it.
pub type Indexed<'a> = (&'a FileSymbols, &'a str);

/// The symbols of `old` that differ in `new`, of those the agent read:
/// `was_shown` says whether it got a line of `old`. Modules and `impl`
/// blocks are left out, since what changed in them is told by itself.
#[must_use]
pub fn changed_symbols(
    old: Indexed<'_>,
    new: Indexed<'_>,
    was_shown: impl Fn(&str) -> bool,
) -> Vec<ChangedSymbol> {
    let mut changed = Vec::new();
    for symbol in old.0.symbols() {
        if matches!(symbol.kind, SymbolKind::Mod | SymbolKind::Impl) {
            continue;
        }
        // Two symbols with one name are never told apart by position.
        if old.0.lookup(&symbol.qualname, symbol.kind).is_err() {
            continue;
        }
        let Some((first, before)) = declaration(old.1, symbol) else {
            continue;
        };
        if !was_shown(first) {
            continue;
        }
        let now = new.0.symbols();
        let mut now = now
            .iter()
            .filter(|s| s.qualname == symbol.qualname && s.kind == symbol.kind);
        let after = match (now.next(), now.next()) {
            (None, _) => None,
            (Some(same), None) if same.hash == symbol.hash => continue,
            (Some(other), None) => match declaration(new.1, other) {
                Some((_, after)) => Some(after),
                None => continue,
            },
            (Some(_), Some(_)) => continue,
        };
        changed.push(ChangedSymbol {
            qualname: symbol.qualname.clone(),
            kind: symbol.kind,
            before,
            after,
        });
    }
    changed
}

/// The first line of `symbol`'s declaration in `text`, and the declaration on
/// one line, without docs, attributes, comments or a body.
fn declaration<'a>(text: &'a str, symbol: &SymbolRecord) -> Option<(&'a str, String)> {
    let lines = lines_with_endings(text);
    if symbol.lines.end > line_count(&lines) {
        return None;
    }
    let lines = &lines[index(symbol.lines.start)..=index(symbol.lines.end)];
    let start = first_code_line(lines)?;
    let mut out = String::new();
    let mut depth = 0_usize;
    'lines: for line in &lines[start..] {
        let code = line.split(COMMENT).next().unwrap_or_default();
        for c in code.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                '{' | ';' if depth == 0 => break 'lines,
                // The value of a constant is not its declaration.
                '=' if depth == 0
                    && matches!(symbol.kind, SymbolKind::Const | SymbolKind::Static) =>
                {
                    break 'lines;
                }
                _ => {}
            }
            out.push(if c.is_control() { ' ' } else { c });
        }
    }
    let mut out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((at, _)) = out.char_indices().nth(MAX_DECLARATION_CHARS) {
        out.truncate(at);
        out.push_str(CUT);
    }
    Some((lines[start], out))
}

/// Where the code of a symbol starts, after its docs and attributes.
fn first_code_line(lines: &[&str]) -> Option<usize> {
    let mut open = 0_usize;
    let mut in_comment = false;
    lines.iter().position(|line| {
        let line = line.trim();
        if in_comment || line.starts_with("/*") {
            in_comment = !line.ends_with("*/");
            return false;
        }
        if open == 0 && !line.starts_with(ATTRIBUTE) {
            return !line.is_empty() && !line.starts_with(COMMENT);
        }
        // An attribute can go on over several lines.
        let count = |c| line.matches(c).count();
        open = (open + count('[')).saturating_sub(count(']'));
        false
    })
}

#[cfg(test)]
#[path = "news_tests.rs"]
mod tests;
