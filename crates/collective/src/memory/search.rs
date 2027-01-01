//! Which notes an agent gets: those that a search finds, and the few whose
//! names a task's first message mentions (`docs/memory-design.md` §6). Words
//! only, with no model.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use crate::memory::anchor::Anchor;
use crate::memory::events::EventKind;
use crate::memory::provenance::may_serve;
use crate::memory::store::{Memory, MemoryError, StoredNote};

/// Shorter words say nothing.
const MIN_WORD_CHARS: usize = 3;
/// Words that say nothing of what a text is about.
const FILLERS: &[&str] = &[
    "and", "are", "but", "can", "does", "for", "from", "has", "how", "into", "not", "that", "the",
    "then", "this", "was", "what", "when", "where", "which", "why", "with", "you",
];
/// Parts of paths and names that every project has.
const COMMON_PARTS: &[&str] = &["crates", "lib", "main", "mod", "src", "test", "tests"];
/// Between the words of a name.
const JOINS: &[char] = &['_', '.', '/', ':', '-'];
/// Between the folders of a path.
const FOLDER: char = '/';
/// Between the modules of a symbol.
const MODULE: &str = "::";
/// Around names in a title.
const QUOTE: char = '`';
/// A name of several words fits a message with this many of them, and with
/// at least half.
const MIN_FITTING_WORDS: usize = 2;

impl Memory {
    /// The notes that `task` may see and that have a word of `query` or its
    /// id, best first.
    #[must_use]
    pub fn find(&self, task: &str, query: &str) -> Vec<StoredNote> {
        let asked = query.trim();
        let query = words(query);
        let notes: Vec<(&StoredNote, BTreeSet<String>)> = self
            .notes()
            .filter(|note| sees(task, note))
            .map(|note| (note, words(&text_of(note))))
            .collect();
        // A word that few notes have says more.
        let weight = |word: &String| {
            let having = notes.iter().filter(|(_, has)| has.contains(word)).count();
            notes.len().checked_div(having).map_or(0, |rare| rare + 1)
        };
        let query: Vec<(&String, usize)> = query.iter().map(|word| (word, weight(word))).collect();
        let points = |note: &StoredNote, has: &BTreeSet<String>| {
            if note.frontmatter.id == asked {
                return usize::MAX;
            }
            let found = query.iter().filter(|(word, _)| has.contains(*word));
            found.map(|(_, weight)| weight).sum()
        };
        self.best(notes.iter().map(|(note, has)| (points(note, has), *note)))
    }

    /// The notes that `task` may see about files or symbols that `message`
    /// names, best first. Few on purpose, since each one costs tokens in the
    /// whole conversation.
    #[must_use]
    pub fn fitting(&self, task: &str, message: &str) -> Vec<StoredNote> {
        self.best(self.by_fit(task, message))
    }

    /// Every note that `task` may see: first those of [`Self::fitting`], then
    /// the strongest. For a conversation that is about all of the project.
    #[must_use]
    pub fn fitting_first(&self, task: &str, message: &str) -> Vec<StoredNote> {
        let all = self.by_fit(task, message).into_iter();
        self.best(all.map(|(points, note)| (points + 1, note)))
    }

    /// The notes that `task` may see, each with how many of its names
    /// `message` has.
    fn by_fit(&self, task: &str, message: &str) -> Vec<(usize, &StoredNote)> {
        let mentioned = names_in(message);
        let has = words(message);
        let points = |note: &StoredNote| {
            let names = names_of(note);
            names
                .iter()
                .filter(|name| fits(name, &mentioned, &has))
                .count()
        };
        let seen = self.notes().filter(|note| sees(task, note));
        seen.map(|note| (points(note), note)).collect()
    }

    /// Records that `task` read a note, so it lasts longer (§5). The first
    /// read of a day is the one that counts, and the only one in the log.
    ///
    /// # Errors
    /// No such note, or the log can't be written.
    pub fn serve(&mut self, at_ms: u64, id: &str, task: &str) -> Result<(), MemoryError> {
        if self.note(id).is_some() && self.history.was_read(id, at_ms) {
            return Ok(());
        }
        let task_id = task.to_owned();
        self.mark(at_ms, id, |note_id| EventKind::Served { note_id, task_id })?;
        self.history.read(id, at_ms);
        Ok(())
    }

    /// Records that `task` read each note in `ids` in one durable log batch
    /// (§5). Notes already read on the day of `at_ms` (or repeated in `ids`)
    /// are skipped so at most one [`EventKind::Served`] per note per day is
    /// written.
    ///
    /// # Errors
    /// An id is unknown, or the log can't be written.
    pub fn serve_batch(&mut self, at_ms: u64, ids: &[&str], task: &str) -> Result<(), MemoryError> {
        let mut to_serve = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in ids {
            if self.note(id).is_none() {
                return Err(MemoryError::Unknown(id.to_owned()));
            }
            if !self.history.was_read(id, at_ms) && seen.insert(id) {
                to_serve.push(id);
            }
        }
        if to_serve.is_empty() {
            return Ok(());
        }
        let events = to_serve.iter().map(|&id| EventKind::Served {
            note_id: id.to_owned(),
            task_id: task.to_owned(),
        });
        self.log.append_batch(at_ms, events)?;
        for id in to_serve {
            self.history.read(id, at_ms);
        }
        Ok(())
    }

    /// Those with points: most points first, then the strongest.
    fn best<'a>(
        &self,
        notes: impl IntoIterator<Item = (usize, &'a StoredNote)>,
    ) -> Vec<StoredNote> {
        let mut found: Vec<(usize, f64, &StoredNote)> = notes
            .into_iter()
            .filter(|(points, _)| *points > 0)
            .map(|(points, note)| (points, self.strength(note), note))
            .collect();
        found.sort_by(|a, b| {
            let (left, right) = (Reverse(a.0), Reverse(b.0));
            left.cmp(&right).then(b.1.total_cmp(&a.1))
        });
        found.into_iter().map(|(.., note)| note.clone()).collect()
    }
}

/// Whether an agent of `task` may see `note`.
fn sees(task: &str, note: &StoredNote) -> bool {
    let front = &note.frontmatter;
    let own = front.task.as_deref().unwrap_or_default();
    may_serve(&front.provenance, note.status, own, task)
}

/// The words of `text`, in lower case, those of a name apart.
pub(super) fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= MIN_WORD_CHARS)
        .map(str::to_lowercase)
        .filter(|word| !FILLERS.contains(&word.as_str()))
        .collect()
}

/// What a search looks at.
fn text_of(note: &StoredNote) -> String {
    let names: Vec<String> = names_of(note).into_iter().collect();
    let title = &note.frontmatter.title;
    format!("{title}\n{}\n{}", note.body, names.join("\n"))
}

/// The files and symbols a note names: its anchors, and those in its title.
fn names_of(note: &StoredNote) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for anchor in &note.frontmatter.anchors {
        match anchor {
            Anchor::File { path, .. } => names.extend(with_end(path)),
            Anchor::Symbol { path, qualname, .. } => {
                names.extend(with_end(path));
                names.extend(with_end(qualname));
            }
            Anchor::Repo {} => {}
        }
    }
    let quoted = note.frontmatter.title.split(QUOTE).skip(1).step_by(2);
    names.extend(quoted.flat_map(with_end));
    names
}

/// The names a message has, whole and by their ends.
fn names_in(message: &str) -> BTreeSet<String> {
    message
        .split(|c: char| !c.is_alphanumeric() && !JOINS.contains(&c))
        .map(|name| name.trim_matches(['.', ':', '-', FOLDER]))
        .flat_map(with_end)
        .collect()
}

/// A path or a symbol, and its last part.
fn with_end(name: &str) -> [String; 2] {
    let end = name.rsplit(FOLDER).next().unwrap_or(name);
    let end = end.rsplit(MODULE).next().unwrap_or(end);
    [name.to_owned(), end.to_owned()]
}

/// Whether a message with these names and words is about `name`.
fn fits(name: &str, named: &BTreeSet<String>, has: &BTreeSet<String>) -> bool {
    let end = name.rsplit(FOLDER).next().unwrap_or(name);
    let stem = end.rsplit_once('.').map_or(end, |(stem, _)| stem);
    let is_common = COMMON_PARTS.contains(&name) || (name == end && COMMON_PARTS.contains(&stem));
    // `add` is also a word, so only a name with a join is sure to be one.
    if name.contains(JOINS) && !is_common && named.contains(name) {
        return true;
    }
    let mut parts = words(stem);
    parts.retain(|part| !COMMON_PARTS.contains(&part.as_str()));
    let shared = parts.intersection(has).count();
    shared >= MIN_FITTING_WORDS && shared * 2 >= parts.len()
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
