use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Command;

use collective::private_fs::PRIVATE_FILE_MODE;
use collective::roadmap::{MAX_ROADMAP_BYTES, MAX_TASKS, Roadmap};
use serde_json::{Value, json};

use super::{ROADMAPS_DIR, TASKS_FILE};
use crate::supervisor::{GlobalQuotas, INTERNAL_ERROR, INVALID_PARAMS, Supervisor};

pub(super) struct Fixture {
    pub(super) tmp: tempfile::TempDir,
    sup: Supervisor,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        for repo in ["one", "two"] {
            let made = Command::new("git")
                .args(["init", "--quiet"])
                .arg(tmp.path().join(repo))
                .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
                .status();
            assert!(made.unwrap().success());
        }
        let sup = Supervisor::new(tmp.path().join("data"), GlobalQuotas::default());
        Self { tmp, sup }
    }

    pub(super) fn ask(
        &self,
        repo: &str,
        method: &str,
        mut params: Value,
    ) -> Result<Value, (i64, String)> {
        params["repoPath"] = json!(self.tmp.path().join(repo));
        let ask = json!({ "id": 1, "method": method, "params": params });
        let mut said = self.sup.handle_request(&ask).unwrap();
        match said.get("error") {
            None => Ok(said["result"].take()),
            Some(err) => Err((
                err["code"].as_i64().unwrap(),
                err["message"].as_str().unwrap().to_owned(),
            )),
        }
    }

    fn read(&self, repo: &str) -> Result<Value, (i64, String)> {
        self.ask(repo, "roadmap/read", json!({}))
    }

    fn write(&self, text: &str, from: &str) -> Result<Value, (i64, String)> {
        self.ask(
            "one",
            "roadmap/write",
            json!({ "text": text, "from": from }),
        )
    }

    /// The only file, once one was written.
    fn file(&self) -> PathBuf {
        let files = fs::read_dir(self.tmp.path().join("data").join(ROADMAPS_DIR)).unwrap();
        let paths = files.map(|file| file.unwrap().path());
        let mut toml = paths.filter(|path| path.extension().is_some_and(|end| end == "toml"));
        toml.next().unwrap()
    }
}

#[test]
fn a_written_roadmap_is_read_again_by_its_own_project_only() {
    let all = Fixture::new();
    let nothing = json!({ "text": "", "tasks": [] });
    assert_eq!(all.read("one").unwrap(), nothing);
    let written = all.write(Roadmap::EXAMPLE, "").unwrap();
    assert_eq!(all.read("one").unwrap(), written);
    assert_eq!(all.read("two").unwrap(), nothing);
    let tasks = written["tasks"].as_array().unwrap();
    let statuses: Vec<_> = tasks.iter().map(|task| &task["status"]).collect();
    assert_eq!(statuses, ["doing", "waits", "free"]);
    assert_eq!(tasks[0]["task"]["id"], "k3f9");
    assert!(tasks[1]["task"]["id"].is_string(), "it got one");
    assert_eq!(tasks[2]["task"]["source"]["service"], "jira");
    let mode = fs::metadata(all.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, PRIVATE_FILE_MODE);
}

/// Whoever waits for news of the agents reads the plan again then.
#[test]
fn a_change_of_the_plan_is_news() {
    let all = Fixture::new();
    let news = |seen: Value| {
        let said = all.ask("one", "agent/list", json!({ "seen": seen }));
        let said = said.unwrap();
        (said["planChanges"].clone(), said["seen"].clone())
    };
    let (before, seen) = news(Value::Null);
    assert_eq!(before, 0);
    all.write(Roadmap::EXAMPLE, "").unwrap();
    // It answers at once, for something changed since then.
    let (after, seen) = news(seen);
    assert_eq!(after, 1);
    all.write("not a plan", "").unwrap_err();
    assert_eq!(news(Value::Null), (after, seen), "a refused one is none");
}

#[test]
fn a_change_of_an_old_text_replaces_nothing() {
    let all = Fixture::new();
    let first = all.write(Roadmap::EXAMPLE, "").unwrap();
    let (code, why) = all.write("", "").unwrap_err();
    assert_eq!(code, INVALID_PARAMS);
    assert!(why.contains("changed meanwhile"), "{why}");
    assert_eq!(all.read("one").unwrap(), first);
    all.write("", first["text"].as_str().unwrap()).unwrap();
    assert_eq!(all.read("one").unwrap()["tasks"], json!([]));
}

#[test]
fn a_roadmap_with_a_mistake_changes_nothing() {
    let all = Fixture::new();
    let first = all.write(Roadmap::EXAMPLE, "").unwrap();
    let from = first["text"].as_str().unwrap();
    for (text, expected) in [
        ("[[task]]", "missing field `name`"),
        (
            "[[task]]\nname = \"a\"\nneeds = [\"b\u{202e}\"]",
            "needs `b\\u202e`",
        ),
    ] {
        let (code, why) = all.write(text, from).unwrap_err();
        assert_eq!(code, INVALID_PARAMS);
        assert!(why.contains(expected), "{why}");
    }
    assert_eq!(all.read("one").unwrap(), first);
}

/// With the ids it gets, it would be too long to be read again.
#[test]
fn a_roadmap_that_grows_too_long_is_not_written() {
    let all = Fixture::new();
    let all_tasks = |owner: usize| -> String {
        let owner = "o".repeat(owner);
        let task =
            |n| format!("[[task]]\nname = '{n:0200}'\nstage = '{n:0200}'\nowner = '{owner}'\n");
        (0..MAX_TASKS).map(task).collect()
    };
    let room = MAX_ROADMAP_BYTES - all_tasks(1).len();
    let text = all_tasks(room / MAX_TASKS);
    assert_eq!(Roadmap::from_toml(&text).unwrap().check(), Vec::new());
    let (_, why) = all.write(&text, "").unwrap_err();
    assert!(why.contains("the limit is"), "{why}");
    assert_eq!(all.read("one").unwrap()["tasks"], json!([]));
}

#[test]
fn a_damaged_file_is_named_and_never_replaced() {
    let all = Fixture::new();
    all.write(Roadmap::EXAMPLE, "").unwrap();
    let file = all.file();
    fs::write(&file, "[[task").unwrap();
    let (_, why) = all.read("one").unwrap_err();
    assert!(why.contains(file.to_str().unwrap()), "{why}");
    all.write(Roadmap::EXAMPLE, "").unwrap_err();
    assert_eq!(fs::read_to_string(&file).unwrap(), "[[task");
    // A link is never followed.
    let outside = all.tmp.path().join("outside.toml");
    fs::write(&outside, Roadmap::EXAMPLE).unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    assert_eq!(all.read("one").unwrap_err().0, INTERNAL_ERROR);
}

#[test]
fn an_import_offers_the_new_tasks_and_writes_nothing() {
    let all = Fixture::new();
    let first = all.write(Roadmap::EXAMPLE, "").unwrap();
    let list = all.tmp.path().join("one").join(TASKS_FILE);
    fs::write(
        &list,
        "## Soon\n- [ ] `T8.1` Old\n- [ ] `T8.3` New. Needs `T8.1`.",
    )
    .unwrap();
    let offer = all.ask("one", "roadmap/import", json!({})).unwrap();
    assert_eq!(offer["added"], 1);
    assert_eq!(offer["from"], first["text"]);
    assert_eq!(offer["tasks"][3]["task"]["name"], "New");
    assert_eq!(offer["tasks"][3]["status"], "waits");
    assert_eq!(all.read("one").unwrap(), first);
    let text = |part: &str| offer[part].as_str().unwrap();
    all.write(text("text"), text("from")).unwrap();
    let again = all.ask("one", "roadmap/import", json!({})).unwrap();
    assert_eq!(again["added"], 0);
}

#[test]
fn an_import_never_follows_a_link_out_of_the_project() {
    let all = Fixture::new();
    let import = || all.ask("one", "roadmap/import", json!({})).unwrap_err();
    assert!(import().1.contains("not in this project"));
    let outside = all.tmp.path().join("outside.md");
    fs::write(&outside, "- [ ] a secret").unwrap();
    std::os::unix::fs::symlink(&outside, all.tmp.path().join("one").join(TASKS_FILE)).unwrap();
    let (code, why) = import();
    assert_eq!(code, INVALID_PARAMS);
    assert!(why.contains("it is a link"), "{why}");
    assert!(!why.contains("secret"), "{why}");
}
