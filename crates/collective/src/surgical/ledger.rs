//! Hash-based `UNCHANGED` skips (`docs/surgical-tools-design.md` §4).
//!
//! One [`ReadLedger`] serves one agent session: it remembers the hash of
//! the last text returned for each `(path, line span)`. A read that would
//! return the same bytes for the same place again answers with one
//! `UNCHANGED` line instead. The agent can always ask with `force` to get the
//! text anyway (for example after its own context was compacted), and the
//! daemon clears the ledger whenever the session's context is known to be
//! gone (a new session, a handoff).
//!
//! The ledger only ever replaces text with `UNCHANGED` when the exact bytes
//! were returned to this session before, so a wrong skip needs the agent to
//! have lost text it was given; `force` is the way back.

use std::collections::HashMap;

use super::read::Excerpt;
use crate::cartography::symbol::LineSpan;
use crate::memory::anchor::TaggedHash;

/// Most places remembered per session; the least recently returned one is
/// forgotten first, which only costs a full re-read later.
pub const MAX_LEDGER_ENTRIES: usize = 1024;

/// What to send the agent for one read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The full excerpt, rendered with [`Excerpt::render`].
    Text(String),
    /// The agent already holds this text: [`Excerpt::render_unchanged`].
    Unchanged(String),
}

impl Delivery {
    /// The rendered answer.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Text(text) | Self::Unchanged(text) => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Place {
    path: String,
    start: u32,
    end: u32,
}

impl Place {
    fn of(path: &str, lines: LineSpan) -> Self {
        Self {
            path: path.to_owned(),
            start: lines.start,
            end: lines.end,
        }
    }
}

#[derive(Clone, Debug)]
struct Seen {
    hash: TaggedHash,
    last_use: u64,
}

/// What one agent session was already given.
#[derive(Clone, Debug, Default)]
pub struct ReadLedger {
    seen: HashMap<Place, Seen>,
    clock: u64,
}

impl ReadLedger {
    /// An empty ledger.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Decides what to send for `excerpt` and records that this session now
    /// holds it. With `force`, the text is always sent.
    pub fn deliver(&mut self, excerpt: &Excerpt, force: bool) -> Delivery {
        self.clock += 1;
        let place = Place::of(&excerpt.path, excerpt.lines);
        let unchanged = !force
            && self
                .seen
                .get(&place)
                .is_some_and(|seen| seen.hash == excerpt.hash);
        self.seen.insert(
            place,
            Seen {
                hash: excerpt.hash.clone(),
                last_use: self.clock,
            },
        );
        self.evict();
        if unchanged {
            Delivery::Unchanged(excerpt.render_unchanged())
        } else {
            Delivery::Text(excerpt.render())
        }
    }

    /// Forgets every place in `path`, for example after the file was
    /// written through another tool whose result the agent may not hold.
    pub fn forget_path(&mut self, path: &str) {
        self.seen.retain(|place, _| place.path != path);
    }

    /// Forgets everything: the session's context is gone.
    pub fn clear(&mut self) {
        self.seen.clear();
    }

    /// Places remembered now.
    #[must_use]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Whether nothing is remembered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    fn evict(&mut self) {
        while self.seen.len() > MAX_LEDGER_ENTRIES {
            let oldest = self
                .seen
                .iter()
                .min_by_key(|(_, seen)| seen.last_use)
                .map(|(place, _)| place.clone());
            match oldest {
                Some(place) => {
                    self.seen.remove(&place);
                }
                None => break,
            }
        }
    }
}
