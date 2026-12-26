//! Which lines the harness's own read tools showed an agent, so that it can
//! be told when accepted code changes one of them
//! (`docs/collective-design.md` §5).

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Most lines remembered for one agent. Past it, news only names files.
const MAX_SHOWN_LINES: usize = 200_000;

#[derive(Debug, Default)]
struct Lines {
    by_path: BTreeMap<String, BTreeSet<u64>>,
    count: usize,
}

/// The lines one agent was shown, by file. Only their hashes are kept.
#[derive(Debug, Default)]
pub struct ShownLines(Mutex<Lines>);

impl ShownLines {
    fn lock(&self) -> MutexGuard<'_, Lines> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the agent got `text`, whole lines of `path`.
    pub fn note(&self, path: &str, text: &str) {
        let mut lines = self.lock();
        let room = MAX_SHOWN_LINES.saturating_sub(lines.count);
        let of_file = lines.by_path.entry(path.to_owned()).or_default();
        let before = of_file.len();
        of_file.extend(text.lines().take(room).map(hash));
        let added = of_file.len() - before;
        lines.count += added;
    }

    /// Whether the agent got any line of `path`.
    #[must_use]
    pub fn has(&self, path: &str) -> bool {
        self.lock().by_path.contains_key(path)
    }

    /// Whether the agent got `line` of `path`.
    #[must_use]
    pub fn has_line(&self, path: &str, line: &str) -> bool {
        let lines = self.lock();
        let line = hash(line.trim_end_matches(['\n', '\r']));
        lines.by_path.get(path).is_some_and(|of| of.contains(&line))
    }
}

fn hash(line: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    hasher.finish()
}
