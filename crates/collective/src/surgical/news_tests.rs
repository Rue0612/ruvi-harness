//! What an agent is told about code it read.

use super::changed_symbols;
use crate::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use crate::memory::anchor::{SHA256_AST1_ALGO, tagged_sha256};
use sha2::{Digest, Sha256};

/// `name` of `kind` at `lines` of `text`, hashed by those lines.
fn symbol(text: &str, name: &str, kind: SymbolKind, (start, end): (usize, usize)) -> SymbolRecord {
    let own: String = text.split_inclusive('\n').collect::<Vec<_>>()[start - 1..end].concat();
    SymbolRecord {
        qualname: name.to_owned(),
        kind,
        hash: tagged_sha256(SHA256_AST1_ALGO, &Sha256::digest(own)),
        lines: LineSpan {
            start: u32::try_from(start).unwrap(),
            end: u32::try_from(end).unwrap(),
        },
    }
}

fn file(symbols: Vec<SymbolRecord>) -> FileSymbols {
    FileSymbols::new("src/a.rs".to_owned(), symbols).unwrap()
}

const OLD: &str = "/// Saves.\n#[must_use = \"a; b\"]\npub fn save(path: &str) -> bool {\n    true\n}\nfn other() {}\n";

/// The old and the new declaration are told, without docs, attributes,
/// comments or the body.
#[test]
fn a_new_signature_is_told_with_the_old_one() {
    let new = "/// Saves.\n#[must_use = \"a; b\"]\npub fn save(\n    path: &str, // secret note\n    sync: [u8; 2],\n) -> bool {\n    true\n}\nfn other() {}\n";
    let old_file = file(vec![symbol(OLD, "save", SymbolKind::Fn, (1, 5))]);
    let new_file = file(vec![symbol(new, "save", SymbolKind::Fn, (1, 8))]);
    let changed = changed_symbols((&old_file, OLD), (&new_file, new), |_| true);
    assert_eq!(
        changed[0].render(),
        "  you read fn `save`, which changed\n    before: pub fn save(path: &str) -> bool\n    now:    pub fn save( path: &str, sync: [u8; 2], ) -> bool\n"
    );
}

/// What the agent never read, or did not change, is not told.
#[test]
fn only_what_was_read_and_changed_is_told() {
    let new = OLD.replace("true", "false").replace("{}", "{ }");
    let both = |text: &str| {
        file(vec![
            symbol(text, "save", SymbolKind::Fn, (1, 5)),
            symbol(text, "other", SymbolKind::Fn, (6, 6)),
        ])
    };
    let (old_file, new_file) = (both(OLD), both(&new));
    let read = |line: &str| line.contains("save");
    let changed = changed_symbols((&old_file, OLD), (&new_file, &new), read);
    assert_eq!(changed.len(), 1);
    assert!(changed[0].render().contains("changed inside"));
    let same = changed_symbols((&old_file, OLD), (&old_file, OLD), |_| true);
    assert_eq!(same, Vec::new());
}

#[test]
fn a_symbol_that_is_gone_is_told() {
    let old_file = file(vec![symbol(OLD, "other", SymbolKind::Fn, (6, 6))]);
    let changed = changed_symbols((&old_file, OLD), (&file(Vec::new()), ""), |_| true);
    assert_eq!(
        changed[0].render(),
        "  you read fn `other`, which is gone\n"
    );
}

/// A constant's value can carry text, so only its type is told.
#[test]
fn the_value_of_a_constant_is_not_told() {
    let (old, new) = ("const A: &str = \"x\";\n", "const A: &[u8] = b\"y\";\n");
    let of = |text| file(vec![symbol(text, "A", SymbolKind::Const, (1, 1))]);
    let changed = changed_symbols((&of(old), old), (&of(new), new), |_| true);
    assert_eq!(changed[0].before, "const A: &str");
    assert_eq!(changed[0].after.as_deref(), Some("const A: &[u8]"));
}
