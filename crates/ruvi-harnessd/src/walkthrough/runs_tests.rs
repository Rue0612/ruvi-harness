//! What runs once accepted, on the map.

use super::*;

const BUILD: &str = "Runs on your machine at the next build";
const SETTINGS: &str = "Chooses what the next build runs on your machine";

fn flow(files: &[ChangedFile]) -> Value {
    let side = |body| {
        graph(&[
            file("build.rs", &[("main", SymbolKind::Fn, body, 1, &[])]),
            file(
                "macros/src/lib.rs",
                &[
                    ("derive", SymbolKind::Fn, body, 1, &[]),
                    ("tests::derives", SymbolKind::Fn, body, 9, &[]),
                ],
            ),
        ])
    };
    build_flow(&WalkthroughInput {
        base: &side("old"),
        head: &side("new"),
        files,
        held: &[],
    })
}

fn body(node: &Value) -> &str {
    node["body"].as_str().unwrap()
}

fn says_can_run(node: &Value) -> bool {
    let line = node["card"]["lines"][0].as_array().unwrap();
    line.iter().any(|run| run["text"] == " · can run")
}

/// Nobody can answer about it on the map, so Ruvi says nothing there.
#[test]
fn a_file_out_of_the_review_still_says_that_it_can_run() {
    let flow = build_flow(&WalkthroughInput {
        base: &graph(&[]),
        head: &graph(&[]),
        files: &[changed(".cargo/config.toml", Status::Added)],
        held: &[(".cargo/config.toml".to_owned(), "too large".to_owned())],
    });
    assert!(says_can_run(node(&flow, "file:.cargo/config.toml")));
}

#[test]
fn each_kind_of_file_is_known_by_its_path() {
    for (path, runs) in [
        ("crates/x/build.rs", Runs::BuildCode),
        ("Cargo.lock", Runs::BuildSettings),
        (".cargo/config.toml", Runs::BuildSettings),
        ("crates/x/.cargo/config", Runs::BuildSettings),
        (".Cargo/Config.toml", Runs::BuildSettings),
        ("rust-toolchain", Runs::BuildSettings),
        ("rust-analyzer.toml", Runs::RustAnalyzer),
        (".husky/pre-commit", Runs::GitHook),
        (".vscode/tasks.json", Runs::CodeEditor),
        (".claude/settings.json", Runs::AgentSettings),
        (".agents/hooks.json", Runs::AgentSettings),
        (".mcp.json", Runs::AgentSettings),
        ("docs/AGENTS.md", Runs::AgentText),
        (".github/workflows/ci.yml", Runs::Ci),
        (".github/actions/setup/run.sh", Runs::Ci),
        ("tools/release.sh", Runs::Script),
        ("Makefile", Runs::Script),
    ] {
        assert_eq!(runs_by_path(path), Some(runs), "{path}");
        assert!(is_risk_path(path), "{path}");
    }
    for path in [
        "src/lib.rs",
        "README.md",
        "config.toml",
        "clippy.toml",
        "cargo/config.toml",
        ".github/dependabot.yml",
        "x/.github/workflows/ci.yml",
        "sh",
    ] {
        assert_eq!(runs_by_path(path), None, "{path}");
        assert!(!is_risk_path(path), "{path}");
    }
    assert!(is_risk_path("deny.toml"));
}

#[test]
fn a_file_that_runs_is_a_risk_and_says_when() {
    let flow = flow(&[
        changed(".cargo/config.toml", Status::Added),
        changed("build.rs", Status::Changed),
    ]);
    let config = node(&flow, "file:.cargo/config.toml");
    assert_eq!(config["kind"], "risk");
    assert!(body(config).starts_with(SETTINGS), "{config}");
    let main = node(&flow, "sym:build.rs:main:fn");
    assert!(body(main).starts_with(BUILD), "{main}");
    let last = |node: &Value| {
        node["card"]["lines"][0]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone()
    };
    assert_eq!(
        last(main),
        json!({ "text": "~ changed", "style": "info" }),
        "Ruvi marks it"
    );
    assert_eq!(main["card"]["style"], "info");
    let summary = node(&flow, SUMMARY_NODE_ID);
    assert!(
        body(summary)
            .starts_with("Can run on their own once accepted: .cargo/config.toml, build.rs."),
        "{summary}"
    );
    assert_eq!(
        last(summary),
        json!({ "text": " · 2 files can run", "style": "risk" })
    );
}

#[test]
fn a_procedural_macro_runs_but_its_tests_do_not() {
    let flow = flow(&[ChangedFile {
        build_code: true,
        ..changed("macros/src/lib.rs", Status::Changed)
    }]);
    let derive = node(&flow, "sym:macros/src/lib.rs:derive:fn");
    assert_eq!(derive["kind"], "risk");
    assert!(body(derive).starts_with(BUILD), "{derive}");
    let test = node(&flow, "sym:macros/src/lib.rs:tests::derives:fn");
    assert!(!body(test).contains(BUILD), "{test}");
}

/// Only a manifest says that it runs, so its box says it too.
#[test]
fn build_code_with_any_other_name_says_that_it_can_run() {
    let flow = flow(&[ChangedFile {
        build_code: true,
        ..changed("tools/gen.rs", Status::Changed)
    }]);
    let script = node(&flow, "file:tools/gen.rs");
    assert!(body(script).starts_with(BUILD), "{script}");
    assert!(says_can_run(script), "{script}");
}

/// A script waits to be called, so the summary leaves it out.
#[test]
fn a_script_is_a_risk_that_the_summary_does_not_name() {
    let flow = flow(&[ChangedFile {
        script: true,
        same_text: None,
        ..changed("tools/release", Status::Added)
    }]);
    let script = node(&flow, "file:tools/release");
    assert_eq!(script["kind"], "risk");
    assert!(body(script).starts_with("A script: "), "{script}");
    assert!(says_can_run(script), "Ruvi doesn't mark a script");
    assert!(!body(node(&flow, SUMMARY_NODE_ID)).contains("once accepted"));
}

#[test]
fn a_removed_file_does_not_run() {
    let flow = flow(&[changed(".cargo/config.toml", Status::Removed)]);
    let config = node(&flow, "file:.cargo/config.toml");
    assert_eq!(body(config), "");
    assert!(!body(node(&flow, SUMMARY_NODE_ID)).contains("once accepted"));
}

/// Directories that don't fit are left out, but never one with a risk.
#[test]
fn a_collapsed_directory_still_says_it_and_is_never_left_out() {
    let mut files: Vec<ChangedFile> = (0..MAX_FLOW_NODES * 2)
        .map(|i| changed(&format!("d{i}/a.txt"), Status::Changed))
        .collect();
    files.push(changed(".cargo/config.toml", Status::Added));
    let flow = flow(&files);
    let cargo = node(&flow, "dir:.cargo");
    assert_eq!(cargo["kind"], "risk");
    assert!(
        body(cargo).starts_with("Has files that can run on their own.\n"),
        "{cargo}"
    );
    assert!(says_can_run(cargo), "Ruvi marks files, not folders");
}
