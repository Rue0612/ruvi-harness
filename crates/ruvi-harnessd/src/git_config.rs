//! Finds the settings of a repository's own Git config that name a program.
//!
//! Git starts such programs by itself, as the user and outside the sandbox.
//! A repository that came with its `.git` folder (an archive, a shared
//! directory) brings them from someone else, so the harness runs no git
//! command there (decision 0012).

/// The `git config` call whose output [`program_setting`] reads. Includes are
/// not followed: a setting that names another file is refused itself.
pub(crate) const LIST_ARGS: &[&str] = &["config", "--list", "--show-scope", "--no-includes", "-z"];

/// Scopes that come from the repository, as `--show-scope` names them.
const REPOSITORY_SCOPES: &[&str] = &["local", "worktree"];
/// Sections where every setting names a file or a program.
const PROGRAM_SECTIONS: &[&str] = &["include", "includeif", "hook"];
/// Section of Git LFS's own settings.
const LFS_SECTION: &str = "lfs";
/// Section of the pagers; its settings are a program or a boolean.
const PAGER_SECTION: &str = "pager";
/// Section of the user's shortcuts. Git runs one only when it is typed.
const ALIAS_SECTION: &str = "alias";
/// Endings of the settings that name a program.
const PROGRAM_ENDINGS: &[&str] = &["command", "cmd", "program", "hook", "helper"];
/// The other settings that name a program.
const PROGRAM_NAMES: &[&str] = &[
    "askpass",
    "clean",
    "difffilter",
    "driver",
    "editor",
    "external",
    "gitproxy",
    "pager",
    "process",
    "receivepack",
    "smudge",
    "textconv",
    "tunnel",
    "uploadpack",
    "vcs",
];
/// Starts of a value that git runs: a shell command, and a remote helper's.
const PROGRAM_VALUES: &[&str] = &["!", "ext::"];
/// Git's spellings of a boolean.
const BOOLEANS: &[&str] = &["true", "false", "yes", "no", "on", "off", "1", "0"];
/// Longest setting name shown to the user.
const MAX_SHOWN_NAME: usize = 60;

/// The setting that makes the harness refuse a repository.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProgramSetting {
    /// The project uses Git LFS, which works through such programs.
    #[error("agents don't work in Git LFS projects yet (`{0}` in the project's Git config)")]
    Lfs(String),
    /// Any other setting.
    #[error(
        "the project's Git config names a program (`{0}`), so agents don't work here. \
         If you set it, move it to ~/.gitconfig. If not, don't trust this folder"
    )]
    Program(String),
}

/// The first setting of the repository in the output of [`LIST_ARGS`] that
/// names a program.
pub(crate) fn program_setting(listing: &[u8]) -> Option<ProgramSetting> {
    let text = String::from_utf8_lossy(listing);
    let mut fields = text.split('\0');
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        if !REPOSITORY_SCOPES.contains(&scope) {
            continue;
        }
        // A setting without a value is a boolean that is on.
        let (name, value) = setting.split_once('\n').unwrap_or((setting, "true"));
        if let Some(found) = check(name, value) {
            return Some(found);
        }
    }
    None
}

fn check(name: &str, value: &str) -> Option<ProgramSetting> {
    let section = name.split('.').next().unwrap_or_default();
    let last = name.rsplit('.').next().unwrap_or_default();
    let shown = || name.escape_debug().take(MAX_SHOWN_NAME).collect::<String>();
    if section == LFS_SECTION || name.starts_with("filter.lfs.") {
        return Some(ProgramSetting::Lfs(shown()));
    }
    if value.is_empty() || section == ALIAS_SECTION {
        return None;
    }
    let names_program = PROGRAM_SECTIONS.contains(&section)
        || (section == PAGER_SECTION && !BOOLEANS.contains(&value.to_lowercase().as_str()))
        || PROGRAM_NAMES.contains(&last)
        || PROGRAM_ENDINGS.iter().any(|ending| last.ends_with(ending))
        || PROGRAM_VALUES.iter().any(|start| value.starts_with(start));
    names_program.then(|| ProgramSetting::Program(shown()))
}

#[cfg(test)]
#[path = "git_config_tests.rs"]
mod tests;
