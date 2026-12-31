//! `code/map` and `code/seen` over a real repository: the map says what
//! changed since the commit the user saw last. Needs Ruvi's service, so it
//! runs in Linux CI and is skipped elsewhere.

mod service;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

fn commit(repo: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = repo.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    for args in [
        ["init", "-q", "-b", "main"].as_slice(),
        &["add", "."],
        &["commit", "-q", "-m", "change"],
    ] {
        let status = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

#[test]
fn the_map_says_what_changed_since_the_last_look() {
    if !service::is_there("code_map") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    commit(
        &repo,
        &[
            (
                "src/lib.rs",
                "//! `demo`: shows a map.\npub mod disk;\npub mod ui;\n",
            ),
            (
                "src/disk.rs",
                "//! Keeps texts (for now). More.\npub fn save() {}\n",
            ),
            (
                "src/ui.rs",
                "pub fn draw() {\n    crate::disk::save();\n}\n",
            ),
        ],
    );
    let supervisor = Supervisor::with_config(tmp.path().join("data"), HarnessConfig::default())
        .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
    let ask = |method: &str, mut params: Value| {
        params["repoPath"] = json!(repo);
        let ask = json!({ "id": 1, "method": method, "params": params });
        let mut said = supervisor.handle_request(&ask).unwrap();
        assert_eq!(said.get("error"), None, "{method}");
        said["result"].take()
    };

    let first = ask("code/map", json!({}));
    assert_eq!(first["since"], Value::Null);
    let program = &first["programs"][0];
    assert_eq!(program["dir"], "");
    let disk = &program["parts"][0];
    assert_eq!(
        (&disk["name"], &disk["about"], &disk["users"]),
        (&json!("disk"), &json!("Keeps texts"), &json!(["ui"]))
    );
    assert_eq!(disk["changed"], json!([]));

    // Only what the user closed counts as seen.
    assert_eq!(ask("code/map", json!({}))["since"], Value::Null);
    ask("code/seen", json!({ "commit": first["commit"] }));
    commit(
        &repo,
        &[("src/disk.rs", "pub fn save() {\n    drop(1);\n}\n")],
    );
    let second = ask("code/map", json!({}));
    assert_eq!(second["since"], first["commit"]);
    let disk = &second["programs"][0]["parts"][0];
    assert_eq!(disk["titles"], json!(["Change"]));
    assert_eq!(
        disk["changed"],
        json!([{
            "path": "src/disk.rs", "name": "save", "kind": "fn",
            "change": "changed", "line": 1, "users": ["ui"], "uses": [],
        }])
    );
}
