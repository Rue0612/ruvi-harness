//! The harness's own repository, where the agents' work of a project is
//! ([decision 0084](../../../../docs/decisions/0084-a-repository-of-the-harness.md)).
//!
//! It is at `<data dir>/git/<project key>`. It reads the project's objects and
//! never writes in the project. The version each agent starts from is copied in
//! whole, and so is every commit made on top, before a branch names it: what the
//! project deletes later is only history from before.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use collective::private_fs::create_private_dir;
use rustix::fs::{Access, access};

use super::agent_git::{
    CONFIG_FILE, OBJECTS_DIR, PACK_DIR, PACK_PREFIX, SHALLOW_FILE, file_settings,
};
use super::photo::{EXCLUDE_FILE, read_or_empty};
use super::records::canonical;
use super::{BRANCH_PREFIX, WORKTREES_DIR, WorktreeError, WorktreeStore, leftovers, project_key};
use crate::chats::remove_tree;
use crate::clients::SERVICES_ENV;
use crate::git::{Git, GitError};
use crate::git_reader::{ALTERNATES_FILE, alternates_line, write_atomically};

/// Directory under the data directory with the repository of every project.
pub const GIT_DIR: &str = "git";
/// Start of the name of one that is being made.
const MAKING_PREFIX: &str = ".making-";
/// Git's attributes of one repository alone, inside a git directory.
const ATTRIBUTES_FILE: &str = "info/attributes";
const HEAD_FILE: &str = "HEAD";
/// On no commit: nothing is ever checked out here.
const HEAD_TEXT: &str = "ref: refs/heads/main\n";
/// What git needs to see a repository.
const DIRS: &[&str] = &["objects/info", "objects/pack", "refs", "info"];
/// The end of the configuration. Git's own cleaning would drop what the project
/// has too.
const LAST_SETTINGS: &str =
    "\tlogallrefupdates = true\n[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n";
/// Settings that name a file with more rules about files, as git lists them.
const RULE_FILES: &[&str] = &["core.excludesfile", "core.attributesfile"];
/// Added to a pack's name, it makes git leave the pack alone, also when the
/// user cleans the repository by hand.
const KEEP_SUFFIX: &str = ".keep";
/// The start copied last. The next one brings only what it does not have.
const LATEST_REF: &str = "refs/ruvi/latest";
/// Start of the refs that say where each agent started.
const START_REFS: &str = "refs/ruvi/start/";
/// Start of the refs that say up to where each agent's work is here whole.
const KEPT_REFS: &str = "refs/ruvi/kept/";

const PARTIAL: &str = "it is a partial clone, which misses files until Git asks a server for them";
const BORROWS: &str = "it borrows its Git objects from another repository";
const OPEN: &str = "its Git data can be written from the sandbox of the harness";

/// One at a time changes the files of a repository here.
static CHANGING: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the repository for the project at `repo_root` is.
#[must_use]
pub fn own_dir(data_dir: &Path, repo_root: &Path) -> PathBuf {
    data_dir.join(GIT_DIR).join(project_key(repo_root))
}

/// The project of the agent's worktree that `path` is in, if it is in one. No
/// file the agent can write is read.
///
/// # Errors
/// When the repository of that project can't be read.
pub fn project_of(path: &Path, data_dir: &Path) -> io::Result<Option<PathBuf>> {
    let (path, worktrees) = (canonical(path), canonical(&data_dir.join(WORKTREES_DIR)));
    let Ok(inside) = path.strip_prefix(worktrees) else {
        return Ok(None);
    };
    let Some(Component::Normal(key)) = inside.components().next() else {
        return Ok(None);
    };
    let own = data_dir.join(GIT_DIR).join(key);
    let lender = match fs::read_to_string(own.join(OBJECTS_DIR).join(ALTERNATES_FILE)) {
        // Of an agent from before, or not of an agent.
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        text => PathBuf::from(text?.trim_end_matches('\n')),
    };
    let root = lender.parent().and_then(Path::parent);
    Ok(root.map(Path::to_path_buf))
}

/// Refuses a project whose Git data at `project_dir` can be written from the
/// `sandbox` of a service: there, it must be closed.
fn check_closed(project_dir: &Path, sandbox: bool) -> Result<(), WorktreeError> {
    let places = [
        project_dir.to_path_buf(),
        project_dir.join(OBJECTS_DIR),
        project_dir.join("refs"),
    ];
    if sandbox
        && places
            .iter()
            .any(|dir| access(dir, Access::WRITE_OK).is_ok())
    {
        return Err(unsupported(project_dir, OPEN));
    }
    Ok(())
}

fn unsupported(project_dir: &Path, why: &'static str) -> WorktreeError {
    let project = project_dir.parent().unwrap_or(project_dir).to_path_buf();
    WorktreeError::Unsupported { project, why }
}

/// The text of the configuration file here: of the project's, only how files
/// compare and which ones to leave out. Refuses a project that can't lend its
/// objects.
fn config_of(project: &Git, project_dir: &Path) -> Result<String, WorktreeError> {
    let listing = project.run_raw_bytes(&["config", "--list", "-z"])?;
    let mut config = file_settings(&listing);
    let listing = String::from_utf8_lossy(&listing);
    let mut format = None;
    for (name, value) in listing.split('\0').filter_map(|line| line.split_once('\n')) {
        let promisor = name.starts_with("remote.") && name.ends_with(".promisor");
        if name == "extensions.partialclone" || (promisor && value != "false") {
            return Err(unsupported(project_dir, PARTIAL));
        }
        if name == "extensions.objectformat" {
            format = Some(value);
        }
        if let Some(key) = name.strip_prefix("core.")
            && RULE_FILES.contains(&name)
        {
            let _ = writeln!(config, "\t{key} = \"{}\"", escaped(value));
        }
    }
    if fs::symlink_metadata(project_dir.join(OBJECTS_DIR).join(ALTERNATES_FILE)).is_ok() {
        return Err(unsupported(project_dir, BORROWS));
    }
    let version = u8::from(format.is_some());
    let _ = write!(
        config,
        "\trepositoryformatversion = {version}\n\tbare = true\n"
    );
    config.push_str(LAST_SETTINGS);
    if let Some(format) = format {
        let _ = writeln!(config, "[extensions]\n\tobjectformat = {format}");
    }
    Ok(config)
}

/// `value` as it goes between quotes in a configuration file.
fn escaped(value: &str) -> String {
    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
    value.replace('\n', "\\n")
}

/// Makes the repository at `own` ready for the project at `project_dir`, where
/// `project` runs.
pub(super) fn prepare(project: &Git, project_dir: &Path, own: &Path) -> Result<(), WorktreeError> {
    check_closed(project_dir, std::env::var_os(SERVICES_ENV).is_some())?;
    let config = config_of(project, project_dir)?;
    let _alone = alone();
    if fs::symlink_metadata(own).is_err() {
        make(project_dir, own)?;
    }
    leftovers::clear_own(own)?;
    // The user may have changed these since.
    change(&own.join(CONFIG_FILE), &config)?;
    for file in [EXCLUDE_FILE, ATTRIBUTES_FILE] {
        change(&own.join(file), &read_or_empty(&project_dir.join(file))?)?;
    }
    let cut = read_or_empty(&project_dir.join(SHALLOW_FILE))?;
    Ok(cut_history(own, cut.lines())?)
}

/// Makes an empty repository at `own`. It gets that name when it is whole.
fn make(project_dir: &Path, own: &Path) -> Result<(), WorktreeError> {
    let name = own.file_name().unwrap_or_default().to_string_lossy();
    let half = own.with_file_name(format!("{MAKING_PREFIX}{name}"));
    if fs::symlink_metadata(&half).is_ok() {
        remove_tree(&half)?;
    }
    for dir in DIRS {
        create_private_dir(&half.join(dir))?;
    }
    let lender = alternates_line(&project_dir.join(OBJECTS_DIR)).map_err(io::Error::other)?;
    write_atomically(&half.join(OBJECTS_DIR).join(ALTERNATES_FILE), &lender)?;
    write_atomically(&half.join(HEAD_FILE), HEAD_TEXT.as_bytes())?;
    fs::rename(&half, own)?;
    Ok(())
}

/// Writes `text` to `file` unless it has it.
fn change(file: &Path, text: &str) -> io::Result<()> {
    if read_or_empty(file)? == text {
        return Ok(());
    }
    write_atomically(file, text.as_bytes())
}

/// Tells git that there is nothing before `commits`.
fn cut_history<'a>(own: &Path, commits: impl Iterator<Item = &'a str>) -> io::Result<()> {
    let file = own.join(SHALLOW_FILE);
    let mut text = read_or_empty(&file)?;
    for commit in commits {
        if !text.lines().any(|line| line == commit) {
            let _ = writeln!(text, "{commit}");
        }
    }
    change(&file, &text)
}

impl WorktreeStore {
    /// The objects directories of the repository with the agents' work: its
    /// own, and then those it reads too.
    #[must_use]
    pub fn objects(&self) -> Vec<PathBuf> {
        let own = self.common_dir.join(OBJECTS_DIR);
        if self.is_alone() {
            vec![own]
        } else {
            vec![own, self.project_dir.join(OBJECTS_DIR)]
        }
    }

    /// The objects directory of the project.
    #[must_use]
    pub fn project_objects(&self) -> PathBuf {
        self.project_dir.join(OBJECTS_DIR)
    }

    fn is_alone(&self) -> bool {
        self.common_dir == self.project_dir
    }

    /// Copies the commit `start` with all its files, and the project's commit
    /// it is on when it holds the user's saved files. Notes that agent `id`
    /// starts there. Runs before the agent's branch is made.
    pub(super) fn copy_start(&self, id: &str, start: &str) -> Result<(), WorktreeError> {
        let _alone = alone();
        let latest = self.commit_at(LATEST_REF);
        if latest.as_deref() != Some(start) {
            let theirs = self.under_saved(start)?;
            let first = theirs.as_deref().unwrap_or(start);
            cut_history(&self.common_dir, std::iter::once(first))?;
            self.pack_here(start, latest.as_deref())?;
            self.repo().run(&["update-ref", LATEST_REF, start])?;
        }
        for refs in [KEPT_REFS, START_REFS] {
            let name = format!("{refs}{id}");
            self.repo().run(&["update-ref", &name, start])?;
        }
        Ok(())
    }

    /// Copies what `commit`, new work on `branch`, has and is not here yet. Git
    /// leaves out what the project has, also when nothing uses it there. Runs
    /// before the branch names the commit.
    pub(super) fn keep(&self, branch: &str, commit: &str) -> Result<(), WorktreeError> {
        let Some(id) = branch.strip_prefix(BRANCH_PREFIX) else {
            return Ok(());
        };
        let _alone = alone();
        let name = format!("{KEPT_REFS}{id}");
        let kept = self.commit_at(&name);
        if kept.as_deref() != Some(commit) {
            self.pack_here(commit, kept.as_deref())?;
            self.repo().run(&["update-ref", &name, commit])?;
        }
        Ok(())
    }

    /// Where agent `id` started.
    pub(super) fn start_of(&self, id: &str) -> Result<String, WorktreeError> {
        let name = format!("{START_REFS}{id}^{{commit}}");
        let args = ["rev-parse", "--verify", "--end-of-options", &name];
        Ok(self.repo().run(&args)?)
    }

    /// Forgets agent `id`, whose branch is gone.
    pub(super) fn forget_start(&self, id: &str) -> Result<(), GitError> {
        for refs in [START_REFS, KEPT_REFS] {
            let name = format!("{refs}{id}");
            self.repo().run(&["update-ref", "-d", &name])?;
        }
        Ok(())
    }

    fn commit_at(&self, name: &str) -> Option<String> {
        let args = ["rev-parse", "--verify", "--quiet", name];
        self.repo().run(&args).ok()
    }

    /// Packs here what `commit` has and `known`, which is here whole, has not:
    /// also what the project has. `--shallow` keeps git from taking what
    /// came before `known` for granted.
    fn pack_here(&self, commit: &str, known: Option<&str>) -> Result<(), WorktreeError> {
        let packs = self.common_dir.join(PACK_DIR);
        let base = packs.join(PACK_PREFIX);
        let revisions = known.map_or_else(
            || format!("{commit}\n"),
            |known| format!("--shallow {known}\n{commit}\n^{known}\n"),
        );
        let args = ["pack-objects", "--revs", "--quiet", &base.to_string_lossy()];
        let made = self.repo().run_with_input(&args, &revisions)?;
        for id in made.lines() {
            fs::write(packs.join(format!("{PACK_PREFIX}-{id}{KEEP_SUFFIX}")), "")?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "own_tests.rs"]
mod tests;
