//! `code/*` JSON-RPC handlers on [`Supervisor`]: the parts of a project's
//! programs, and what changed in them since the user last looked (decision
//! `0115`).
//!
//! `<data dir>/code-map/<project key>.json` holds the one commit the user
//! saw last, never the ones before. With `code_map_days = 0` it is neither
//! read nor written. [`crate::code_places`] keeps where the parts are.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use collective::cartography::graph::SymbolGraph;
use collective::cartography::parts::{Change, ChangedSymbol, Part, Parts, programs};
use collective::team::suggest::folders::{Folders, suggest_folders};
use collective::team::suggest::{Evidence, Uses, uses_of};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::backend::permission::cut_chars;
use crate::code_places::{ProgramPlaces, SavedPlaces, is_places};
use crate::code_titles::{Titles, by_part};
use crate::git_reader::{BlobRead, ObjectId, ObjectReader, TreeFile};
use crate::hidden_chars::show_hidden;
use crate::shared::SharedDir;
use crate::supervisor::{
    INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, RpcResult, Supervisor, err_code, parse_params,
};
use crate::supervisor_team_suggest::changed_together;
use crate::worktrees::{WorktreeStore, project_key};

/// How every method here starts.
pub(crate) const CODE_METHODS: &str = "code/";
/// Directory under the data directory with the commit seen last.
const CODE_MAP_DIR: &str = "code-map";
/// How the file of a project ends.
const FILE_SUFFIX: &str = ".json";
const DAY_SECS: u64 = 24 * 60 * 60;
/// Starts a line of the comment that says what a file is for.
const FILE_COMMENT: &str = "//!";
/// The longest text that says what a part is for.
const MAX_ABOUT: usize = 120;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapParams {
    repo_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeenParams {
    repo_path: PathBuf,
    /// The commit of the map the user saw, as `code/map` said it.
    commit: String,
}

impl Supervisor {
    pub(crate) fn dispatch_code(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "code/map" => self.handle_code_map(params),
            "code/seen" => self.handle_code_seen(params),
            "code/organize" => self.handle_code_organize(params),
            "code/organize_stop" => self.handle_code_organize_stop(params),
            "code/keep_folders" => self.handle_code_keep_folders(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// The programs of the last commit with their parts, each with what
    /// changed since the commit the user saw last.
    fn handle_code_map(&self, params: Value) -> RpcResult {
        let req: MapParams = parse_params(params)?;
        let store = self.code_store(&req.repo_path)?;
        let fail = |err: String| (INTERNAL_ERROR, err);
        let head = store.head().map_err(|err| fail(err.to_string()))?;
        let commit = ObjectId::parse(&head).map_err(|err| fail(err.to_string()))?;
        let objects = store.objects();
        let graph = self.links_at(&objects, commit).map_err(fail)?.graph();
        let since = self.last_seen(&store).load(SystemTime::now());
        // A commit that git threw away meanwhile is as good as none.
        let base = since.filter(|seen| *seen != head).and_then(|seen| {
            let seen = ObjectId::parse(&seen).ok()?;
            Some((seen, self.links_at(&objects, seen).ok()?.graph()))
        });
        let found = programs(&graph, base.as_ref().map(|(_, graph)| &**graph));
        let mut reader = self.shared_store_reader(&store);
        let about = about(&mut reader, commit, &found).map_err(fail)?;
        // Without them the map still says which functions changed.
        let commits = base.as_ref().and_then(|(seen, _)| {
            let titles = reader.titles(*seen, commit);
            titles.ok()
        });
        let titles = by_part(
            &commits.unwrap_or_default(),
            &self.config.checkpoint_message,
            &found,
        );
        let mut evidence = None;
        let places = self.saved_places(&store).of(&found, |parts| {
            let evidence =
                evidence.get_or_insert_with(|| CodeLinks::of(&mut reader, commit, &graph));
            evidence.folders_of(parts)
        });
        Ok(json!({
            "commit": head,
            "since": base.map(|(seen, _)| seen.to_string()),
            "programs": answer(&found, &about, &titles, &places),
        }))
    }

    /// The user closed the map of `commit`.
    fn handle_code_seen(&self, params: Value) -> RpcResult {
        let req: SeenParams = parse_params(params)?;
        ObjectId::parse(&req.commit).map_err(err_code(INVALID_PARAMS))?;
        let store = self.code_store(&req.repo_path)?;
        let saved = self.last_seen(&store).save(&req.commit, SystemTime::now());
        saved.map_err(err_code(INTERNAL_ERROR))?;
        Ok(json!({}))
    }

    /// Deletes the commits seen last that are too old, also when nobody opens
    /// the map again.
    pub fn tidy_code_maps(&self) {
        let dir = self.collective.data_dir().join(CODE_MAP_DIR);
        forget_old(&dir, self.config.code_map_days, SystemTime::now());
    }

    pub(crate) fn code_store(&self, repo_path: &Path) -> Result<WorktreeStore, (i64, String)> {
        let root = self.repo_root_of(repo_path)?;
        WorktreeStore::open(&root, self.collective.data_dir()).map_err(err_code(INTERNAL_ERROR))
    }

    pub(crate) fn saved_places(&self, store: &WorktreeStore) -> SavedPlaces {
        let dir = SharedDir::new(&self.collective.data_dir().join(CODE_MAP_DIR));
        SavedPlaces::new(dir, &project_key(store.repo_root()))
    }

    fn last_seen(&self, store: &WorktreeStore) -> LastSeen {
        LastSeen {
            dir: SharedDir::new(&self.collective.data_dir().join(CODE_MAP_DIR)),
            name: format!("{}{FILE_SUFFIX}", project_key(store.repo_root())),
            days: self.config.code_map_days,
        }
    }
}

/// What says which parts of a project work together.
pub(crate) struct CodeLinks<'a> {
    uses: Uses<'a>,
    history: Vec<Vec<String>>,
}

impl<'a> CodeLinks<'a> {
    /// Those of `commit`, whose code is `graph`.
    pub(crate) fn of(
        reader: &mut impl ObjectReader,
        commit: ObjectId,
        graph: &'a SymbolGraph,
    ) -> Self {
        // A shallow clone lacks its older commits. The code alone still says
        // enough.
        let history = reader.history(commit).unwrap_or_default();
        Self {
            uses: uses_of(graph),
            history: changed_together(history),
        }
    }

    /// The folders of `parts` that they speak for.
    pub(crate) fn folders_of(&self, parts: &Parts) -> Folders {
        let files = parts.values().flat_map(|part| &part.files);
        suggest_folders(
            parts,
            &Evidence {
                files: files.map(String::as_str).collect(),
                uses: self.uses.clone(),
                history: &self.history,
            },
        )
    }
}

/// The commit whose map the user saw last, on disk.
struct LastSeen {
    dir: SharedDir,
    name: String,
    /// Days it counts. `0` keeps nothing.
    days: u32,
}

#[derive(Serialize, Deserialize)]
struct Seen {
    commit: String,
    /// When, in seconds since 1970.
    at: u64,
}

impl LastSeen {
    /// The commit, unless it is too old. A damaged file counts as none, and
    /// the next look replaces it.
    fn load(&self, now: SystemTime) -> Option<String> {
        if self.days == 0 {
            self.forget();
            return None;
        }
        let seen: Seen = serde_json::from_slice(&self.dir.read(&self.name).ok()??).ok()?;
        let kept = Duration::from_secs(u64::from(self.days) * DAY_SECS);
        if secs(now).saturating_sub(seen.at) > kept.as_secs() {
            self.forget();
            return None;
        }
        Some(seen.commit)
    }

    fn save(&self, commit: &str, now: SystemTime) -> std::io::Result<()> {
        if self.days == 0 {
            return Ok(());
        }
        let seen = Seen {
            commit: commit.to_owned(),
            at: secs(now),
        };
        let changing = self.dir.change()?;
        self.dir
            .write(&changing, &self.name, &serde_json::to_vec(&seen)?)
    }

    /// What can't be removed now is looked at again next time.
    fn forget(&self) {
        let _ = std::fs::remove_file(self.dir.path().join(&self.name));
    }
}

/// Deletes every commit in `dir` that was seen more than `days` ago. The
/// places of the parts are other files, and stay.
fn forget_old(dir: &Path, days: u32, now: SystemTime) {
    let Ok(files) = std::fs::read_dir(dir) else {
        return;
    };
    let names = files.filter_map(|file| file.ok()?.file_name().into_string().ok());
    for name in names.filter(|name| name.ends_with(FILE_SUFFIX) && !is_places(name)) {
        let dir = SharedDir::new(dir);
        // Reading one that is too old deletes it.
        let _ = LastSeen { dir, name, days }.load(now);
    }
}

fn secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What the main file of each part says it is for, by path.
pub(crate) fn about(
    reader: &mut impl ObjectReader,
    commit: ObjectId,
    programs: &BTreeMap<String, Parts>,
) -> Result<HashMap<String, String>, String> {
    let tree = reader.tree_of(commit).map_err(|err| err.to_string())?;
    let listing = reader.list_tree(tree).map_err(|err| err.to_string())?;
    let blobs: HashMap<&str, &TreeFile> =
        listing.files.iter().map(|f| (f.path.as_str(), f)).collect();
    let of_parts = programs.values().flatten();
    let of_parts = of_parts.filter_map(|(name, part)| part.main_file(name).map(str::to_owned));
    let mut about = HashMap::new();
    for path in of_parts {
        let Some(file) = blobs.get(path.as_str()) else {
            continue;
        };
        let read = reader.read_blob(file.blob).map_err(|err| err.to_string())?;
        let BlobRead::Bytes(bytes) = read else {
            continue;
        };
        if let Some(said) = first_sentence(&String::from_utf8_lossy(&bytes)) {
            about.insert(path, said);
        }
    }
    Ok(about)
}

/// The first sentence of the comment at the top of a file, without marks
/// and without what is in brackets.
fn first_sentence(text: &str) -> Option<String> {
    let comment = text
        .lines()
        .map(str::trim)
        .skip_while(|line| line.is_empty())
        .map_while(|line| line.strip_prefix(FILE_COMMENT))
        .take_while(|line| !line.trim().is_empty());
    let whole = comment.map(str::trim).collect::<Vec<_>>().join(" ");
    let (mut said, mut depth) = (String::new(), 0_usize);
    for (at, c) in whole.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '`' | '[' | ']' => {}
            // The end of a sentence, not the dot in `mod.rs`.
            '.' | ':' if depth == 0 && whole[at + 1..].starts_with(' ') => {
                // `name: what it is for` says it after the name.
                if c == '.' || said.trim().contains(' ') {
                    break;
                }
                said.clear();
            }
            _ if depth == 0 => said.push(c),
            _ => {}
        }
    }
    let words = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = words.replace(" ,", ",").replace(" .", ".");
    let said = words.trim_end_matches('.');
    let mut chars = said.chars();
    let first = chars.next()?.to_uppercase();
    let said: String = first.chain(chars).collect();
    Some(cut_chars(&show_hidden(&said), MAX_ABOUT))
}

/// What a client gets of `programs`.
fn answer(
    programs: &BTreeMap<String, Parts>,
    about: &HashMap<String, String>,
    titles: &HashMap<(&str, &str), Titles>,
    places: &ProgramPlaces,
) -> Value {
    let part = |dir: &str, name: &String, part: &Part| {
        let titles = titles.get(&(dir, name.as_str()));
        let main = part.main_file(name);
        json!({
            "name": show_hidden(name),
            "place": places.get(dir).and_then(|kept| kept.places.get(name)),
            "about": main.and_then(|path| about.get(path)),
            "file": main,
            "needs": part.needs,
            "users": part.users,
            "newNeeds": part.new_needs,
            "titles": titles.map_or(&[][..], |titles| &titles.first),
            "moreTitles": titles.map_or(0, |titles| titles.more),
            "changed": part.changed.iter().map(changed).collect::<Vec<_>>(),
        })
    };
    programs
        .iter()
        .map(|(dir, parts)| {
            json!({
                "dir": show_hidden(dir),
                "folders": places.get(dir).map(|kept| shown_folders(&kept.folders)),
                "parts": parts.iter().map(|(name, one)| part(dir, name, one)).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// `folders` as a client shows them.
pub(crate) fn shown_folders(folders: &Folders) -> BTreeMap<String, Vec<String>> {
    let shown = folders.iter().map(|(name, parts)| {
        let parts = parts.iter().map(|part| show_hidden(part));
        (show_hidden(name), parts.collect())
    });
    shown.collect()
}

fn changed(symbol: &ChangedSymbol) -> Value {
    let change = match symbol.change {
        Change::Added => "added",
        Change::Changed => "changed",
        Change::Removed => "removed",
    };
    json!({
        "path": symbol.path,
        "name": show_hidden(&symbol.qualname),
        "kind": symbol.kind,
        "change": change,
        "line": symbol.lines.start,
        "users": symbol.users,
        "uses": symbol.uses,
    })
}

#[cfg(test)]
#[path = "supervisor_code_map_tests.rs"]
mod tests;
