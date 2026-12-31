//! The text of a plan in an editor tab (harness decision `0046`). The plugin
//! keeps it in a file of its own, and sends it to the daemon each time the
//! user writes that file.

use crate::daemon::Daemon;
use std::collections::HashMap;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::daemon::DaemonClient;
use ruvi_harness_sandbox::plain_file::read_small_text;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_plugin_sdk::protocol::{
    BufferRef, DiagnosticSeverity, EditorDiagnosticsSetParams, SetDiagnostic,
};
use ruvi_plugin_sdk::protocol::{Level, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::count;

/// The event of Ruvi when a file was written.
pub(crate) const WRITTEN: &str = "BufWritePost";
/// The folder of these files, in the plugin's data directory.
pub const PLANS_DIR: &str = "plans";
/// Only the user reads them: they have the tests that no agent may see.
const FILE_MODE: u32 = 0o600;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Far more than a plan may have, so that the daemon can say what is wrong
/// with one that is a little too long.
const MAX_TEXT_BYTES: usize = 1024 * 1024;
/// Characters of the hash in a file's name.
const SHORT: usize = 12;

/// A plan whose text is open.
#[derive(Clone, Debug)]
pub struct Edit {
    /// `daemon.sock`.
    pub socket: Daemon,
    /// Its id.
    pub goal: String,
    /// The only task that may change, in a goal that runs.
    pub task: Option<String>,
    /// Of the text the daemon has.
    pub hash: String,
    pub text: String,
}

/// What `team/change` answers.
#[derive(Debug, Deserialize)]
struct Answer {
    hash: Option<String>,
    #[serde(default)]
    problems: Vec<Problem>,
}

#[derive(Debug, Deserialize)]
struct Problem {
    line: Option<u32>,
    message: String,
}

/// An `editor/event`.
#[derive(Deserialize)]
struct Written {
    event: String,
    path: Option<PathBuf>,
    buffer: Option<BufferRef>,
}

/// The plans whose text is open, by file.
#[derive(Clone, Default)]
pub struct PlanTexts {
    open: Arc<Mutex<HashMap<PathBuf, Edit>>>,
    /// One text at a time, so that each names the hash after the last.
    sending: Arc<tokio::sync::Mutex<()>>,
}

/// The file of `edit` in `dir`. Another text of the same plan has another
/// file, and so has each task that may change alone: what the user has not
/// sent is never written over, or sent for another task.
fn file(dir: &Path, edit: &Edit) -> PathBuf {
    let letters = |text: &str| -> String {
        let safe = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        text.chars().filter(safe).collect()
    };
    let hash: String = letters(&edit.hash).chars().take(SHORT).collect();
    let task = edit
        .task
        .as_deref()
        .map(|task| format!("-{}", letters(task)));
    let task = task.unwrap_or_default();
    dir.join(format!("{}-{hash}{task}.toml", letters(&edit.goal)))
}

/// Makes `dir`. Ruvi names files in its events without links in the path, so
/// this does too.
pub(crate) fn place(dir: &Path) -> io::Result<PathBuf> {
    ensure_private_dir(dir)?;
    dir.canonicalize()
}

/// Writes `text` to a new file at `path`. A link there is not followed.
pub(crate) fn write(path: &Path, text: &str) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)?;
    file.write_all(text.as_bytes())
}

/// The line where the task `id` starts, from 1.
fn line_of(text: &str, id: &str) -> Option<usize> {
    let is_its = |line: &str| {
        let value = line.trim().strip_prefix("id")?.trim_start();
        let value = value.strip_prefix('=')?.trim();
        Some(value.trim_matches(['"', '\'']) == id)
    };
    let at = text.lines().position(|line| is_its(line) == Some(true))?;
    Some(at + 1)
}

/// What the user is told of `problems`: the first, and how many more. When
/// each is `marked` under its line, only how many and where.
fn told(problems: &[Problem], marked: bool) -> Option<String> {
    let first = problems.first()?;
    if let Some(at) = first.line.filter(|_| marked) {
        let all = count(problems.len(), "problem");
        let place = if problems.len() > 1 {
            "the first on"
        } else {
            "on"
        };
        return Some(format!("the plan did not change: {all}, {place} line {at}"));
    }
    let mut text = first
        .line
        .map_or_else(String::new, |at| format!("line {at}: "));
    text += &first.message;
    if problems.len() > 1 {
        text += &format_more(problems.len() - 1);
    }
    Some(format!("the plan did not change: {text}"))
}

fn format_more(more: usize) -> String {
    format!(" (and {})", count(more, "more problem"))
}

/// Shows each of `problems` under its line of `buffer`, in place of the ones
/// before. A problem without a line goes on the first. Returns whether Ruvi
/// did: one older than `editor/diagnostics/set` does not.
async fn mark(host: &Host, buffer: Option<BufferRef>, problems: &[Problem]) -> bool {
    let Some(buffer) = buffer else {
        return false;
    };
    let diagnostics = problems.iter().map(|problem| SetDiagnostic {
        line: problem
            .line
            .map_or(0, |line| line.saturating_sub(1) as usize),
        col: None,
        end_line: None,
        end_col: None,
        severity: DiagnosticSeverity::Error,
        code: None,
        message: problem.message.clone(),
    });
    let params = EditorDiagnosticsSetParams {
        buffer,
        version: None,
        diagnostics: diagnostics.collect(),
    };
    let set = host.request::<_, Value>(methods::EDITOR_DIAGNOSTICS_SET, &params);
    set.await.is_ok()
}

/// Opens `path` on `line`, which counts from 1 here and from 0 in Ruvi.
async fn go_to(host: &Host, path: &Path, line: usize, target: &str) -> Result<(), String> {
    let params = json!({ "path": path, "line": line.saturating_sub(1), "target": target });
    let opened = host.request::<_, Value>(methods::EDITOR_OPEN, &params);
    opened.await.map(|_| ()).map_err(|err| err.message)
}

impl PlanTexts {
    fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, Edit>> {
        // A panic while holding the lock leaves the state usable.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the text of `edit` in a tab, on the line of `task`. Its file is
    /// in `dir`, where an old one stays for `days`.
    pub async fn open(
        &self,
        host: &Host,
        (dir, days): (&Path, u32),
        edit: Edit,
        task: Option<&str>,
    ) -> Result<(), String> {
        let line = task.and_then(|id| line_of(&edit.text, id)).unwrap_or(1);
        // Open already: the user goes on where they were.
        let known = {
            let open = self.lock();
            let of = |edit: &Edit| (edit.goal.clone(), edit.task.clone(), edit.hash.clone());
            let mut open = open.iter();
            open.find(|(_, had)| of(had) == of(&edit))
                .map(|(path, _)| path.clone())
        };
        if let Some(path) = known {
            return go_to(host, &path, line, "tab").await;
        }
        self.clean(dir, days);
        let path = place(dir)
            .map(|dir| file(&dir, &edit))
            .map_err(|err| err.to_string())?;
        if !self.has_unsent(&path, &edit) {
            write(&path, &edit.text).map_err(|err| err.to_string())?;
        }
        self.lock().insert(path.clone(), edit);
        go_to(host, &path, line, "tab").await
    }

    /// Whether the file at `path` has a text of the user that the daemon did
    /// not take, from before Ruvi closed or from now. One that can't be read
    /// may be theirs.
    fn has_unsent(&self, path: &Path, edit: &Edit) -> bool {
        let text = match read_small_text(path, MAX_TEXT_BYTES) {
            Err(err) => return err.kind() != io::ErrorKind::NotFound,
            Ok(text) => text,
        };
        let open = self.lock();
        text != edit.text && open.get(path).is_none_or(|had| had.text != text)
    }

    /// Takes an `editor/event`: sends the plan whose file was written.
    pub fn saved(&self, host: &Host, params: &Value) {
        let Ok(Written {
            event,
            path,
            buffer,
        }) = Written::deserialize(params)
        else {
            return;
        };
        let Some(path) = path.filter(|_| event == WRITTEN) else {
            return;
        };
        if self.lock().contains_key(&path) {
            let (texts, host) = (self.clone(), host.clone());
            tokio::spawn(async move { texts.send(&host, &path, buffer).await });
        }
    }

    async fn send(&self, host: &Host, path: &Path, buffer: Option<BufferRef>) {
        let _one = self.sending.lock().await;
        let Some(edit) = self.lock().get(path).cloned() else {
            return;
        };
        let text = match read_small_text(path, MAX_TEXT_BYTES) {
            // Back to the text the daemon has: nothing is wrong any more.
            Ok(text) if text == edit.text => {
                mark(host, buffer, &[]).await;
                return;
            }
            Ok(text) => text,
            Err(err) => return tell(host, Level::Error, err.to_string()).await,
        };
        let mut params = json!({ "goal": edit.goal, "hash": edit.hash, "text": text });
        let method = if let Some(task) = &edit.task {
            params["task"] = json!(task);
            "team/change_task"
        } else {
            "team/change"
        };
        let client = DaemonClient::new(&edit.socket);
        let called = tokio::task::spawn_blocking(move || {
            let answer = client.call(method, &params);
            let answer = answer.map_err(|err| err.to_string())?;
            serde_json::from_value::<Answer>(answer).map_err(|err| err.to_string())
        });
        let answer = called.await.unwrap_or_else(|err| Err(err.to_string()));
        match answer {
            Err(problem) => {
                mark(host, buffer, &[]).await;
                let message =
                    format!("the plan did not change, and your text is still here: {problem}");
                tell(host, Level::Warn, message).await;
            }
            Ok(Answer { problems, hash }) => {
                let marked = mark(host, buffer, &problems).await;
                if let Some(problem) = told(&problems, marked) {
                    if let Some(line) = problems[0].line {
                        // Only a help: the message has the line too.
                        let _ = go_to(host, path, line as usize, "current").await;
                    }
                    return tell(host, Level::Warn, problem).await;
                }
                if let Some(hash) = hash
                    && let Some(open) = self.lock().get_mut(path)
                {
                    (open.hash, open.text) = (hash, text);
                }
                let message = match &edit.task {
                    None => "the plan on the map has your text; nothing started".to_owned(),
                    Some(task) => format!("{task} has your text; start a new agent on its card"),
                };
                tell(host, Level::Info, message).await;
            }
        }
    }

    /// Deletes the files before the plugin ends: the daemon has each plan. A
    /// text that it did not take stays for `days`.
    pub fn finish(&self, days: u32) {
        for (path, edit) in self.lock().drain() {
            let is_kept =
                read_small_text(&path, MAX_TEXT_BYTES).is_ok_and(|text| text == edit.text);
            if is_kept || days == 0 {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Deletes the texts in `dir` that nobody wrote for `days`.
    fn clean(&self, dir: &Path, days: u32) {
        let kept = DAY * days;
        let Ok(files) = std::fs::read_dir(dir) else {
            return;
        };
        for file in files.flatten() {
            let written = file.metadata().and_then(|about| about.modified());
            let age = written.ok().and_then(|at| at.elapsed().ok());
            let path = file.path();
            if age.is_some_and(|age| age > kept) && !self.lock().contains_key(&path) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

async fn tell(host: &Host, level: Level, message: String) {
    crate::plugin::show(host, true, level, message).await;
}

#[cfg(test)]
#[path = "plan_text_tests.rs"]
mod tests;
