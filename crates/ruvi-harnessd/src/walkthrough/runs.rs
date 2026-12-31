//! Marks as a risk each change that can run once it is accepted, and says
//! when (`docs/walkthrough-design.md` §3).

use super::hidden::named;
use super::{ChangedFile, Cohort, Item, Status, clip, file_cohort};

/// Opens the body of a directory with such a file.
pub(super) const HAS_RUNS: &str = "Has files that can run on their own.\n";
/// Characters of each path the summary names.
const MAX_NAMED_PATH_CHARS: usize = 60;

/// When a file runs, or what it makes run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runs {
    /// Code cargo runs while it builds.
    BuildCode,
    /// Settings that choose what a build runs.
    BuildSettings,
    /// Settings that name the commands rust-analyzer runs.
    RustAnalyzer,
    /// Hooks of a common git hook manager.
    GitHook,
    /// VS Code's tasks and settings.
    CodeEditor,
    /// Hooks, tool servers and orders of AI agents.
    AgentSettings,
    /// Orders for AI agents.
    AgentText,
    /// CI jobs.
    Ci,
    /// A script: runs only when something calls it.
    Script,
}

impl Runs {
    /// The sentence that opens the node.
    pub(super) const fn sentence(self) -> &'static str {
        match self {
            Self::BuildCode => {
                "Runs on your machine at the next build, which rust-analyzer can start by itself.\n"
            }
            Self::BuildSettings => {
                "Chooses what the next build runs on your machine; rust-analyzer can start it by itself.\n"
            }
            Self::RustAnalyzer => "Can name commands that rust-analyzer runs on your machine.\n",
            Self::GitHook => "Git can run it on your machine at the next commit.\n",
            Self::CodeEditor => {
                "VS Code and editors made from it load it, and it can name commands to run.\n"
            }
            Self::AgentSettings => {
                "AI agents load it when they start here, and it can name commands to run.\n"
            }
            Self::AgentText => "AI agents take it as orders when they start here.\n",
            Self::Ci => "Runs on the CI server after a push.\n",
            Self::Script => "A script: runs on your machine when something calls it.\n",
        }
    }

    /// Whether it runs without anyone calling it by name.
    pub(super) const fn on_its_own(self) -> bool {
        !matches!(self, Self::Script)
    }
}

/// File names, in lower case: file systems that ignore case load them in any.
const NAMES: &[(&str, Runs)] = &[
    ("build.rs", Runs::BuildCode),
    ("cargo.toml", Runs::BuildSettings),
    ("cargo.lock", Runs::BuildSettings),
    ("rust-toolchain", Runs::BuildSettings),
    ("rust-toolchain.toml", Runs::BuildSettings),
    ("rust-analyzer.toml", Runs::RustAnalyzer),
    (".rust-analyzer.toml", Runs::RustAnalyzer),
    (".pre-commit-config.yaml", Runs::GitHook),
    (".mcp.json", Runs::AgentSettings),
    ("agents.md", Runs::AgentText),
    ("agents.override.md", Runs::AgentText),
    ("claude.md", Runs::AgentText),
    ("claude.local.md", Runs::AgentText),
    ("gemini.md", Runs::AgentText),
    ("makefile", Runs::Script),
    ("justfile", Runs::Script),
];
/// Folders, in lower case, whose files all count.
const FOLDERS: &[(&str, Runs)] = &[
    (".cargo", Runs::BuildSettings),
    (".githooks", Runs::GitHook),
    (".husky", Runs::GitHook),
    (".vscode", Runs::CodeEditor),
    (".claude", Runs::AgentSettings),
    (".codex", Runs::AgentSettings),
    (".gemini", Runs::AgentSettings),
    (".agents", Runs::AgentSettings),
    (".agent", Runs::AgentSettings),
    ("_agents", Runs::AgentSettings),
    ("_agent", Runs::AgentSettings),
];
/// Folders of the repository's root, in lower case, with CI jobs.
const CI_FOLDERS: &[&str] = &[".github/workflows/", ".github/actions/"];
/// Extensions of scripts, in lower case.
const SCRIPT_EXTENSIONS: &[&str] = &["sh", "bash", "zsh", "fish", "ps1", "bat", "cmd"];

/// What `path` alone says about when the file runs.
#[must_use]
pub fn runs_by_path(path: &str) -> Option<Runs> {
    let path = path.to_ascii_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let in_folder = |folder: &str| folders.split('/').any(|f| f == folder);
    let of = |table: &[(&str, Runs)], found: &dyn Fn(&str) -> bool| {
        table.iter().find(|(key, _)| found(key)).map(|(_, r)| *r)
    };
    if CI_FOLDERS.iter().any(|folder| path.starts_with(folder)) {
        return Some(Runs::Ci);
    }
    of(FOLDERS, &in_folder)
        .or_else(|| of(NAMES, &|key| key == name))
        .or_else(|| {
            let (_, extension) = name.rsplit_once('.')?;
            SCRIPT_EXTENSIONS
                .contains(&extension)
                .then_some(Runs::Script)
        })
}

/// When `file` runs. A removed one doesn't.
fn runs(file: &ChangedFile) -> Option<Runs> {
    if file.status == Status::Removed {
        return None;
    }
    if file.build_code && file_cohort(&file.path) != Cohort::TestsDocs {
        return Some(Runs::BuildCode);
    }
    runs_by_path(&file.path).or_else(|| file.script.then_some(Runs::Script))
}

/// Marks the nodes of the files that run.
pub(super) fn mark(files: &[ChangedFile], items: &mut [Item]) {
    for file in files {
        let Some(runs) = runs(file) else {
            continue;
        };
        for item in items
            .iter_mut()
            .filter(|item| item.path == file.path && item.status != Status::Removed)
        {
            // The tests inside a macro's crate aren't in what a build runs.
            if file.build_code && item.cohort == Cohort::TestsDocs {
                continue;
            }
            item.body.insert_str(0, runs.sentence());
            item.risk = true;
            item.same = None;
            item.runs = Some(runs);
        }
    }
}

/// The files that run without being called.
fn on_their_own(files: &[ChangedFile]) -> impl Iterator<Item = &ChangedFile> {
    files
        .iter()
        .filter(|file| runs(file).is_some_and(Runs::on_its_own))
}

/// How many files run without being called.
pub(super) fn count(files: &[ChangedFile]) -> usize {
    on_their_own(files).count()
}

/// Opens the summary with the files that run without being called.
pub(super) fn summary(files: &[ChangedFile]) -> String {
    let paths: Vec<String> = on_their_own(files)
        .map(|file| clip(&file.path, MAX_NAMED_PATH_CHARS))
        .collect();
    if paths.is_empty() {
        return String::new();
    }
    format!(
        "Can run on their own once accepted: {}.\n",
        named(paths.into_iter())
    )
}
