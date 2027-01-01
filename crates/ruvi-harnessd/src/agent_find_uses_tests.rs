//! Tests for what `find_uses` takes and refuses.

use super::*;

/// A project with no files.
#[derive(Debug)]
struct Empty;

impl UsesSource for Empty {
    fn uses(&self) -> Result<ProjectUses, String> {
        Ok(ProjectUses::default())
    }
}

/// The links could not be read.
#[derive(Debug)]
struct Broken;

impl UsesSource for Broken {
    fn uses(&self) -> Result<ProjectUses, String> {
        Err("the parser helper is not installed".to_owned())
    }
}

fn refusal(arguments: &Value) -> String {
    FindUses::new(Box::new(Empty))
        .answer(arguments)
        .unwrap_err()
}

#[test]
fn arguments_are_checked_before_the_project_is_read() {
    let tool = FindUses::new(Box::new(Broken));
    for (arguments, said) in [
        (json!({ "qualname": "a" }), "`path`"),
        (json!({ "path": "a.rs" }), "`qualname`"),
        (
            json!({ "path": "a.rs", "qualname": "a", "kind": "x" }),
            "unknown kind",
        ),
        (
            json!({ "path": "a.rs", "qualname": "a", "depth": 0 }),
            "`depth`",
        ),
        (
            json!({ "path": "a.rs", "qualname": "a", "depth": MAX_USES_DEPTH + 1 }),
            "`depth`",
        ),
    ] {
        let line = tool.answer(&arguments).unwrap_err();
        assert!(line.contains(said), "{line}");
    }
    let fine = json!({ "path": "a.rs", "qualname": "a", "depth": MAX_USES_DEPTH });
    assert!(tool.answer(&fine).unwrap_err().contains("not installed"));
}

#[test]
fn a_symbol_that_is_not_there_says_where_to_look() {
    let line = refusal(&json!({ "path": "a.rs", "qualname": "gone" }));
    assert!(
        line.contains("`gone`") && line.contains("repo_map"),
        "{line}"
    );
}
