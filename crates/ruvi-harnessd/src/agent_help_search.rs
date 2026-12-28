//! Finds what a question to `ruvi_help` is about: the keys in effect, the
//! commands of plugins and the lines of the pages.

use std::fmt::Write as _;

use collective::compact::clean_line;

use crate::agent_help::{Argument, Command, Help, Key, Topic};

/// Most entries of each kind in an answer.
const MAX_KEYS: usize = 8;
const MAX_COMMANDS: usize = 4;
const MAX_LINES: usize = 8;
/// Most characters of a page's line.
const MAX_LINE_CHARS: usize = 200;
/// An entry stays when its score is at least the best one's divided by this.
const FAR_FROM_BEST: usize = 2;
/// Points of a word are multiplied by this, so that the division by an entry's
/// length keeps its decimals.
const SCALE: usize = 100;
/// How much an entry's length counts against it: one part in this many.
const LENGTH_SHARE: usize = 4;
/// Words of a question that say nothing about what it asks. Some, such as
/// `do`, are also keys, which are found when they are the whole question.
const FILLERS: &[&str] = &[
    "an", "and", "are", "by", "can", "do", "does", "for", "how", "in", "is", "it", "key", "my",
    "of", "on", "or", "the", "to", "what", "which", "with",
];
/// Shorter words, such as the `w` of `<C-w>`, say nothing.
const MIN_WORD_BYTES: usize = 2;

/// Something the answer can show.
struct Entry {
    shown: String,
    words: Vec<String>,
    /// The key it is about, as Ruvi and as the pages write it.
    key: Option<[String; 2]>,
    score: usize,
}

impl Entry {
    fn new(shown: String, about: &str) -> Self {
        Self {
            words: words(about),
            shown,
            key: None,
            score: 0,
        }
    }

    fn key(key: &Key, leader: &str) -> Self {
        let (keys, does) = (&key.keys, key.does());
        let short = keys
            .strip_prefix(leader)
            .map_or_else(|| keys.clone(), |rest| format!("<leader>{rest}"));
        let shown = format!("- `{keys}` ({}): {does}\n", key.context);
        let mut entry = Self::new(shown, &format!("{} {does}", key.context));
        entry.key = Some([keys.clone(), short]);
        entry
    }

    fn command(command: &Command) -> Self {
        let Command { name, desc, args } = command;
        let mut shown = format!("- `:{name}`: {}", clean_line(desc));
        let value = |arg: &Argument| clean_line(&format!("{} ({})", arg.name, arg.desc));
        let values: Vec<String> = args.iter().map(value).collect();
        if !values.is_empty() {
            let _ = write!(shown, ". Values: {}", values.join(", "));
        }
        shown.push('\n');
        let about = shown.clone();
        Self::new(shown, &about)
    }

    /// Whether it is about `word`, or a longer form of it.
    fn has(&self, word: &str) -> bool {
        self.words.iter().any(|w| w.starts_with(word))
    }
}

/// The words of `text`, in lower case.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() >= MIN_WORD_BYTES)
        .map(str::to_lowercase)
        .collect()
}

/// The start of a page's line.
fn excerpt(line: &str) -> String {
    let start: String = line.chars().take(MAX_LINE_CHARS).collect();
    let cut = if start.len() < line.len() { "…" } else { "" };
    format!("{}{cut}", clean_line(&start))
}

/// The lines of a page, each found by its own words and its section's title.
fn lines(topic: &Topic) -> Vec<Entry> {
    let mut section = "";
    let mut entries = Vec::new();
    for (at, line) in topic.text.lines().enumerate() {
        if line.starts_with('#') {
            section = line.trim_start_matches('#').trim();
        }
        let line = line.trim();
        if words(line).is_empty() {
            continue;
        }
        let shown = format!("{}:{} ({section}): {}\n", topic.name, at + 1, excerpt(line));
        entries.push(Entry::new(shown, &format!("{section} {line}")));
    }
    entries
}

/// What `help` has about `query`, or `None`.
pub(crate) fn search(help: &Help, query: &str) -> Option<String> {
    let leader = &help.keys.leader;
    let mut keys: Vec<Entry> = help
        .keys
        .now
        .iter()
        .map(|key| Entry::key(key, leader))
        .collect();
    let mut commands: Vec<Entry> = help.keys.commands.iter().map(Entry::command).collect();
    let mut pages: Vec<Entry> = help.topics.iter().flat_map(lines).collect();
    let mut kinds = [&mut keys, &mut commands, &mut pages];
    score(&mut kinds, query);
    let best = kinds.iter().flat_map(|k| k.iter()).map(|e| e.score).max()?;
    if best == 0 {
        return None;
    }
    let titles = [
        ("Keys now:", MAX_KEYS),
        ("Commands added by plugins, in their words:", MAX_COMMANDS),
        ("Pages, as topic:line (section):", MAX_LINES),
    ];
    let mut text = String::new();
    for (entries, (title, most)) in kinds.into_iter().zip(titles) {
        entries.retain(|entry| entry.score * FAR_FROM_BEST >= best);
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.score));
        if !entries.is_empty() {
            let shown: String = entries
                .iter()
                .take(most)
                .map(|e| e.shown.as_str())
                .collect();
            let gap = if text.is_empty() { "" } else { "\n" };
            let _ = write!(text, "{gap}{title}\n{shown}");
        }
    }
    Some(text)
}

/// Gives each entry points for the words of `query` it has: more the fewer
/// entries have that word, and fewer the longer the entry is. The key the
/// query names wins over any words.
fn score(kinds: &mut [&mut Vec<Entry>], query: &str) {
    let mut entries: Vec<&mut Entry> = kinds.iter_mut().flat_map(|k| k.iter_mut()).collect();
    let all = entries.len();
    let mut asked = words(query);
    asked.retain(|word| !FILLERS.contains(&word.as_str()));
    asked.sort();
    asked.dedup();
    let mut most = 1;
    for word in &asked {
        let with = entries.iter().filter(|entry| entry.has(word)).count();
        if with == 0 {
            continue;
        }
        let points = (all / with).ilog2() as usize + 1;
        most += points;
        for entry in entries.iter_mut().filter(|entry| entry.has(word)) {
            entry.score += points;
        }
    }
    let total: usize = entries.iter().map(|entry| entry.words.len()).sum();
    let usual = (total / all.max(1)).max(1);
    let named = named_keys(query);
    for entry in entries {
        let length = SCALE * (LENGTH_SHARE - 1) + SCALE * entry.words.len() / usual;
        entry.score = entry.score * SCALE * SCALE * LENGTH_SHARE / length;
        if let Some(keys) = &entry.key
            && keys.iter().any(|key| named.contains(&key.as_str()))
        {
            entry.score += most * SCALE * LENGTH_SHARE;
        }
    }
}

/// The parts of `query` that can be keys: all it says, or a part that is not
/// a filler nor a letter, such as the `I` of "how do I".
fn named_keys(query: &str) -> Vec<&str> {
    let parts: Vec<&str> = query
        .split_whitespace()
        .map(|part| part.trim_matches(['`', '"', '\'', '?']))
        .collect();
    if parts.len() == 1 {
        return parts;
    }
    let can = |part: &&str| part.len() > 1 && !FILLERS.contains(part);
    parts.into_iter().filter(can).collect()
}
