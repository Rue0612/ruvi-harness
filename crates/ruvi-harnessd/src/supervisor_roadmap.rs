//! `roadmap/*` JSON-RPC handlers on [`Supervisor`]: the user's own plan of a
//! project (decision `0107`).
//!
//! `<data dir>/roadmaps/<project key>.toml` holds the one of one project.
//! Only a client of the daemon's socket can read or change it, and no sandbox
//! has that socket. It stays until the user changes it: it is what the user
//! wrote, not a record of what was done.

use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};

use collective::roadmap::Roadmap;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::hidden_chars::show_hidden_lines;
use crate::shared::SharedDir;
use crate::supervisor::{
    INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, RpcError, RpcResult, Supervisor, err_code,
    parse_params,
};
use crate::worktrees::project_key;

/// How every method here starts.
pub(crate) const ROADMAP_METHODS: &str = "roadmap/";
/// Directory under the data directory that holds the roadmaps.
const ROADMAPS_DIR: &str = "roadmaps";
/// How the file of a project ends.
const FILE_SUFFIX: &str = ".toml";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteParams {
    repo_path: PathBuf,
    /// The whole new text.
    text: String,
    /// The text it was made from, as `roadmap/read` said it.
    from: String,
}

impl Supervisor {
    pub(crate) fn dispatch_roadmap(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "roadmap/read" => self.handle_roadmap_read(params),
            "roadmap/write" => self.handle_roadmap_write(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// The roadmap of a project, empty before the first one is written.
    fn handle_roadmap_read(&self, params: Value) -> RpcResult {
        let req: ReadParams = parse_params(params)?;
        let file = RoadmapFile::new(
            self.collective.data_dir(),
            &self.repo_root_of(&req.repo_path)?,
        );
        let text = file.read()?;
        let roadmap = parse(&text).map_err(|(_, why)| (INTERNAL_ERROR, file.damaged(&why)))?;
        Ok(answer(&text, &roadmap))
    }

    /// Puts a new roadmap in the place of the one it was made from.
    fn handle_roadmap_write(&self, params: Value) -> RpcResult {
        let req: WriteParams = parse_params(params)?;
        let file = RoadmapFile::new(
            self.collective.data_dir(),
            &self.repo_root_of(&req.repo_path)?,
        );
        let mut roadmap = parse(&req.text)?;
        roadmap.fill_ids(random_id);
        let text = roadmap.to_toml().map_err(err_code(INTERNAL_ERROR))?;
        // The ids made it longer. Nothing is written that can't be read again.
        let roadmap = parse(&text)?;
        file.replace(&req.from, &text)?;
        Ok(answer(&text, &roadmap))
    }
}

/// The file with the roadmap of one project.
struct RoadmapFile {
    dir: SharedDir,
    name: String,
}

impl RoadmapFile {
    fn new(data_dir: &Path, root: &Path) -> Self {
        Self {
            dir: SharedDir::new(&data_dir.join(ROADMAPS_DIR)),
            name: format!("{}{FILE_SUFFIX}", project_key(root)),
        }
    }

    /// Its text, empty when there is no file.
    fn read(&self) -> Result<String, RpcError> {
        let bytes = self.dir.read(&self.name).map_err(|err| self.failed(&err))?;
        String::from_utf8(bytes.unwrap_or_default())
            .map_err(|_| (INTERNAL_ERROR, self.damaged("it is not UTF-8")))
    }

    /// Writes `text` when the file still says `from`, so nothing that
    /// another Ruvi wrote meanwhile is lost.
    fn replace(&self, from: &str, text: &str) -> Result<(), RpcError> {
        let changing = self.dir.change().map_err(|err| self.failed(&err))?;
        if self.read()? != from {
            let why = "the plan changed meanwhile; read it again before you change it";
            return Err((INVALID_PARAMS, why.to_owned()));
        }
        let written = self.dir.write(&changing, &self.name, text.as_bytes());
        written.map_err(|err| self.failed(&err))
    }

    fn failed(&self, err: &io::Error) -> RpcError {
        (INTERNAL_ERROR, self.damaged(&err.to_string()))
    }

    /// Why the file can't be used. It stays as it is, for the user to mend.
    fn damaged(&self, why: &str) -> String {
        let path = self.dir.path().join(&self.name);
        format!("the plan in `{}` can't be used: {why}", path.display())
    }
}

/// Reads and checks a roadmap. The error quotes its lines.
fn parse(text: &str) -> Result<Roadmap, RpcError> {
    let refuse = |why: String| (INVALID_PARAMS, show_hidden_lines(&why));
    let roadmap = Roadmap::from_toml(text).map_err(|err| refuse(err.to_string()))?;
    let problems: Vec<String> = roadmap.check().iter().map(ToString::to_string).collect();
    if problems.is_empty() {
        Ok(roadmap)
    } else {
        Err(refuse(problems.join("\n")))
    }
}

/// What a client gets: the text to edit, and each task with its status.
fn answer(text: &str, roadmap: &Roadmap) -> Value {
    let tasks = roadmap.tasks.iter().zip(roadmap.statuses());
    let tasks = tasks.map(|(task, status)| json!({ "task": task, "status": status }));
    json!({ "text": text, "tasks": tasks.collect::<Vec<_>>() })
}

/// A short random id. It only has to differ from the others of one roadmap.
fn random_id() -> String {
    let random = RandomState::new().hash_one(());
    format!("{:08x}", random >> u32::BITS)
}

#[cfg(test)]
#[path = "supervisor_roadmap_tests.rs"]
mod tests;
