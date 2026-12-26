//! Accepted code on its way to another agent, end to end (decision `0041`):
//! what one agent had read changes under it, it hears so, and its review
//! still shows its own work alone.

use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::agent_surgical::TOOL_READ_SYMBOL;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::git::git;
use super::{Fixture, call, extend, start_agent};

/// Makes the fake driver read [`SYMBOL`], and answer its prompt and what the
/// tool said.
const READ_PROMPT: &str = "read the code";
const SYMBOL: &str = "price";
const SHARED: &str = "src/price.rs";
const OWN: &str = "src/own.rs";
const ORDERS: &str = "AGENTS.md";
const OLD_DECLARATION: &str = "pub fn price(items: u32) -> u32";
const NEW_DECLARATION: &str = "pub fn price(items: u32, tax: u32) -> u32";
const OLD_ORDERS: &str = "Old orders.\n";
const NEW_ORDERS: &str = "New orders.\n";
const OLD_CODE: &str =
    "pub fn price(items: u32) -> u32 {\n    items\n}\n\n\n\n\n\npub fn last() {}\n";
const NEW_CODE: &str =
    "pub fn price(items: u32, tax: u32) -> u32 {\n    items + tax\n}\n\n\n\n\n\npub fn last() {}\n";
/// What the other agent adds, away from the accepted change.
const OWN_LINE: &str = "pub fn mine() {}\n";

/// Whether `prompt` is one of these tests'. What the daemon tells first is
/// part of it.
pub fn is_accepted_prompt(prompt: &str) -> bool {
    prompt.ends_with(READ_PROMPT)
}

/// Runs in the agent.
pub fn read_code(prompt: &str) -> String {
    let code = tool_answer(
        TOOL_READ_SYMBOL,
        &json!({ "path": SHARED, "qualname": SYMBOL }),
    );
    format!("{prompt}\n{code}")
}

struct Two {
    fx: Fixture,
    sup: Supervisor,
    author: String,
    other: String,
    /// The other agent's files.
    files: PathBuf,
}

impl Two {
    fn new() -> Self {
        Self::with_saved(OLD_CODE)
    }

    /// The user has `saved` on disk when the agents start, and did not commit
    /// it.
    fn with_saved(saved: &str) -> Self {
        let fx = Fixture::new();
        std::fs::create_dir(fx.repo.join("src")).unwrap();
        std::fs::write(fx.repo.join(SHARED), OLD_CODE).unwrap();
        std::fs::write(fx.repo.join(ORDERS), OLD_ORDERS).unwrap();
        git(&fx.repo, &["add", "."]);
        git(&fx.repo, &["commit", "-q", "-m", "code"]);
        std::fs::write(fx.repo.join(SHARED), saved).unwrap();
        let sup = fx.supervisor(&std::env::current_exe().unwrap());
        let (author, other) = (start_agent(&sup, &fx), start_agent(&sup, &fx));
        let got = call(
            &sup,
            "worktree/get",
            &json!({ "repoPath": fx.repo, "id": other }),
        )
        .unwrap();
        let files = PathBuf::from(got["worktree"]["path"].as_str().unwrap());
        Self {
            fx,
            sup,
            author,
            other,
            files,
        }
    }

    fn on_other(&self, method: &str, extra: &Value) -> Value {
        let mut params = json!({ "repoPath": self.fx.repo, "id": self.other });
        extend(&mut params, extra);
        call(&self.sup, method, &params).unwrap()
    }

    /// The other agent's answer to a turn in which it reads the code.
    fn turn(&self) -> String {
        let turn = self.on_other("agent/prompt", &json!({ "prompt": READ_PROMPT }));
        turn["text"].as_str().unwrap().to_owned()
    }

    fn accept(&self, files: &Value) {
        let params = json!({ "repoPath": self.fx.repo, "id": self.author, "files": files });
        let told = call(&self.sup, "agent/accepted", &params).unwrap();
        assert_eq!(told["agents"], 1, "never the author: {told}");
    }

    /// Each changed file of the other agent's review, with its text.
    fn review(&self) -> Vec<(String, String)> {
        let answer = self.on_other("review/prepare", &json!({}));
        let changes = answer["plan"]["changes"].as_array().unwrap();
        let text = |change: &Value, key: &str| change[key].as_str().unwrap().to_owned();
        changes
            .iter()
            .map(|change| (text(change, "path"), text(change, "text")))
            .collect()
    }

    /// Its review has its own work alone, and starts with the accepted code.
    fn check_review(&self, accepted: &str) {
        let mut review = self.review();
        review.sort();
        let own = [
            (OWN.to_owned(), OWN_LINE.to_owned()),
            (SHARED.to_owned(), format!("{accepted}{OWN_LINE}")),
        ];
        assert_eq!(review, own);
        let answer = self.on_other("review/prepare", &json!({}));
        let shared = format!("{}:{SHARED}", answer["base"].as_str().unwrap());
        assert_eq!(git_says(&self.files, &["show", &shared]), accepted);
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.files.join(path)).unwrap()
    }

    fn stop(&self) {
        for id in [&self.author, &self.other] {
            let on = json!({ "repoPath": self.fx.repo, "id": id });
            call(&self.sup, "agent/stop", &on).unwrap();
        }
    }
}

/// What the host's git prints in `worktree`.
fn git_says(worktree: &Path, args: &[&str]) -> String {
    let mut git = Command::new("git");
    let out = git.arg("-C").arg(worktree).args(args).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

pub fn accepted_code_reaches_the_other_agent() {
    let two = Two::new();
    let first = two.turn();
    assert!(first.contains(OLD_DECLARATION), "{first}");
    // Work of its own, in a file of its own and in the shared one.
    std::fs::write(two.files.join(OWN), OWN_LINE).unwrap();
    std::fs::write(two.files.join(SHARED), format!("{OLD_CODE}{OWN_LINE}")).unwrap();

    two.accept(&json!([
        { "path": SHARED, "before": OLD_CODE, "after": NEW_CODE },
        { "path": ORDERS, "before": OLD_ORDERS, "after": NEW_ORDERS },
    ]));
    let told = two.turn();
    let news = told.split(READ_PROMPT).next().unwrap();
    assert!(news.contains(OLD_DECLARATION), "what it had read: {told}");
    assert!(news.contains(NEW_DECLARATION), "what it is now: {told}");
    assert!(!told.contains(ORDERS), "new orders wait: {told}");
    let read = &told[news.len()..];
    assert!(read.contains(NEW_DECLARATION), "{told}");

    assert_eq!(two.read(SHARED), format!("{NEW_CODE}{OWN_LINE}"));
    assert_eq!(two.read(ORDERS), OLD_ORDERS);
    let marked = git_says(&two.files, &["log", "-1", "--format=%B"]);
    assert!(marked.contains("Ruvi-Harness-Accepted: yes"), "{marked}");
    let again = two.turn();
    assert!(again.starts_with(READ_PROMPT), "told once: {again}");

    two.check_review(NEW_CODE);
    // The review committed that work, and more is accepted after it.
    let newer = NEW_CODE.replace("items + tax", "items * tax");
    two.accept(&json!([{ "path": SHARED, "before": NEW_CODE, "after": newer }]));
    let inside = two.turn();
    assert!(inside.contains("which changed inside"), "{inside}");
    two.check_review(&newer);
    two.stop();
    println!("test accepted_code_reaches_the_other_agent ... ok");
}

pub fn a_file_that_does_not_fit_is_held() {
    let two = Two::new();
    let own = OLD_CODE.replace("    items\n", "    items * 2\n");
    std::fs::write(two.files.join(SHARED), &own).unwrap();
    // The agent committed this one, so the change fits its branch neither.
    two.on_other("worktree/checkpoint", &json!({}));
    two.accept(&json!([{ "path": SHARED, "before": OLD_CODE, "after": NEW_CODE }]));
    let told = two.turn();
    assert!(told.contains("were not added to your files"), "{told}");
    assert_eq!(two.read(SHARED), own);
    let review = two.review();
    assert_eq!(review, [(SHARED.to_owned(), own)]);
    two.stop();
    println!("test a_file_that_does_not_fit_is_held ... ok");
}

pub fn an_agent_starts_from_the_saved_files() {
    let two = Two::with_saved(NEW_CODE);
    let read = two.turn();
    assert!(read.contains(NEW_DECLARATION), "{read}");
    assert_eq!(two.review(), [], "the user's own code is not its work");
    std::fs::write(two.files.join(SHARED), format!("{NEW_CODE}{OWN_LINE}")).unwrap();
    std::fs::write(two.files.join(OWN), OWN_LINE).unwrap();
    two.check_review(NEW_CODE);
    two.stop();
    println!("test an_agent_starts_from_the_saved_files ... ok");
}
