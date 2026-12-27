//! The card of a removed file: one for all of it, with where its code is.

use super::*;

const OLD: &str = "src/old.rs";
const NEW: &str = "src/new.rs";
const USER: &str = "src/user.rs";

type Files<'a> = &'a [(FileSymbols, FileRefs)];

fn flow(base: Files<'_>, head: Files<'_>, files: &[ChangedFile]) -> Value {
    build_flow(&WalkthroughInput {
        base: &graph(base),
        head: &graph(head),
        files,
        held: &[],
    })
}

fn body(node: &Value) -> Vec<&str> {
    node["body"].as_str().unwrap().lines().collect()
}

/// The old file has one card of the whole file, and the code of the new one
/// says where it was.
#[test]
fn a_renamed_file_says_where_its_code_is() {
    use SymbolKind::Fn;
    let symbols: &[_] = &[
        ("save", Fn, "a", 1, &[][..]),
        ("tests::works", Fn, "t", 5, &[]),
    ];
    let files = [changed(OLD, Status::Removed), changed(NEW, Status::Added)];
    let flow = flow(&[file(OLD, symbols)], &[file(NEW, symbols)], &files);
    let gone = node(&flow, "file:src/old.rs");
    assert_eq!(gone["kind"], "explain", "{gone}");
    let target = json!({ "kind": "review", "file": OLD });
    assert_eq!(gone["target"], target);
    assert_eq!(gone["card"]["lines"][0][0]["text"], "− removed file");
    assert_eq!(gone["tags"], json!(["removed"]));
    let lines = [
        "All its code is now in src/new.rs.",
        "Nothing outside this change misses it.",
    ];
    assert_eq!(body(gone), lines);
    let old = ids(&flow).into_iter().filter(|id| id.contains(OLD));
    assert_eq!(old.count(), 1, "one card for the whole file");
}

/// What is still used, or tested only there, makes it a risk.
#[test]
fn a_file_with_code_in_use_is_a_risk() {
    use SymbolKind::Fn;
    let user = || file(USER, &[("run", Fn, "r", 1, &["save", "load"])]);
    let base = [
        file(
            OLD,
            &[
                ("save", Fn, "a", 1, &[][..]),
                ("load", Fn, "b", 5, &["save"]),
                ("tests::works", Fn, "t", 9, &["save"]),
            ],
        ),
        user(),
    ];
    let files = [changed(OLD, Status::Removed), changed(NEW, Status::Added)];
    let head = [file(NEW, &[("save", Fn, "a", 1, &[])]), user()];
    let flow = flow(&base, &head, &files);
    let gone = node(&flow, "file:src/old.rs");
    assert_eq!(gone["kind"], "risk", "{gone}");
    let lines = [
        "1 of its 3 symbols is now in src/new.rs; the rest goes.",
        "1 caller outside this change still names what is gone.",
        "1 test goes with it.",
    ];
    assert_eq!(body(gone), lines);
}

/// A rename of a file without symbols is known by its text.
#[test]
fn a_renamed_text_names_both_ends() {
    let end = |path: &str, status, other: &str| ChangedFile {
        same_text: Some(other.to_owned()),
        ..changed(path, status)
    };
    let files = [
        end("a.toml", Status::Removed, "b.toml"),
        end("b.toml", Status::Added, "a.toml"),
        changed("c.toml", Status::Removed),
    ];
    let flow = flow(&[], &[], &files);
    let gone = node(&flow, "file:a.toml");
    assert_eq!(body(gone), ["Its text is now in b.toml, unchanged."]);
    let new = node(&flow, "file:b.toml");
    assert_eq!(body(new), ["Moved from a.toml, with the same text."]);
    assert_eq!(new["card"]["lines"][0][0]["text"], "~ moved");
    assert_eq!(body(node(&flow, "file:c.toml")), [""; 0]);
}
