//! Finds the tasks of a list that people wrote in Markdown, such as a
//! `TASKS.md` (decision `0111`).
//!
//! It only finds what is clear: a heading is a stage, and an item is a task
//! when it has a checkbox or begins with a number. The user reads the result
//! before it is written.

use std::collections::BTreeSet;

use super::check::MAX_TEXT_CHARS;
use super::decision::first_linked;
use super::{Roadmap, State, Task};

const FENCES: [&str; 2] = ["```", "~~~"];
const BULLETS: [&str; 3] = ["- ", "* ", "+ "];
/// The word before the numbers of the tasks that have to be done first.
const NEEDS: &str = "needs ";
/// A stage with this name has only tasks that are done.
const DONE_STAGE: &str = "done";
/// What may stand between two numbers.
const BETWEEN: [&str; 4] = [", ", " and ", " or ", " to "];
/// Where the short name of a task ends.
const NAME_ENDS: [&str; 3] = [". ", ": ", "; "];
/// A shorter name than this is only a letter, as in `B. One team`.
const MIN_NAME_CHARS: usize = 3;
/// Most of a text that is looked at for a name. It is more than a name can
/// have, for the links in it.
const MAX_PLAIN_CHARS: usize = 5 * MAX_TEXT_CHARS;
const CUT: char = '…';

impl Roadmap {
    /// The tasks of a Markdown text, in its order. It still has to pass
    /// [`Self::check`].
    #[must_use]
    pub fn from_markdown(text: &str) -> Self {
        let (mut tasks, mut numbers) = (Vec::new(), BTreeSet::new());
        for item in items(text) {
            tasks.extend(item.task(&mut numbers));
        }
        for task in &mut tasks {
            let own = task.number.clone();
            task.needs
                .retain(|need| numbers.contains(need) && Some(need) != own.as_ref());
        }
        Self { tasks }
    }

    /// Adds the tasks of `other` that are not here yet, and says how many.
    /// Those here stay as they are. The same number is the same task, and so
    /// is the same name where one of the two has no number.
    pub fn add_new(&mut self, other: Self) -> usize {
        let before = self.tasks.len();
        for task in other.tasks {
            let same = |here: &Task| match (&here.number, &task.number) {
                (Some(here), Some(new)) => here == new,
                _ => here.name == task.name,
            };
            if !self.tasks[..before].iter().any(same) {
                self.tasks.push(task);
            }
        }
        self.tasks.len() - before
    }
}

/// One item of a list, or one row of a table.
#[derive(Default)]
struct Item {
    stage: Option<String>,
    /// Whether its checkbox is ticked, when it has one.
    ticked: Option<bool>,
    /// All its lines as one.
    text: String,
}

/// Every item of `text`, with the heading it is under.
fn items(text: &str) -> Vec<Item> {
    let (mut items, mut stage, mut fence) = (Vec::<Item>::new(), None, None);
    // Whether the next line can go on with the last item.
    let mut open = false;
    for line in text.lines().map(str::trim) {
        if let Some(end) = fence {
            fence = Some(end).filter(|end| !line.starts_with(end));
            continue;
        }
        fence = FENCES.into_iter().find(|fence| line.starts_with(fence));
        if let Some(heading) = heading(line) {
            stage = Some(heading).filter(|heading| !heading.is_empty());
            open = false;
        } else if let Some((ticked, text)) = item(line) {
            let (stage, text) = (stage.clone(), text.to_owned());
            items.push(Item {
                stage,
                ticked,
                text,
            });
            open = !line.starts_with('|');
        } else if line.is_empty() || fence.is_some() || line.starts_with('|') {
            open = false;
        } else if let Some(last) = items.last_mut().filter(|_| open) {
            last.text.push(' ');
            last.text.push_str(line);
        }
    }
    items
}

/// The text of a heading, or of a line that begins in bold and is used as one.
fn heading(line: &str) -> Option<String> {
    let text = line.trim_start_matches('#');
    if text.len() < line.len() && text.starts_with(' ') {
        return Some(cut(&plain(text)));
    }
    let (bold, _) = line.strip_prefix("**")?.split_once("**")?;
    Some(cut(plain(bold).trim_end_matches(':')))
}

/// What an item says, without its bullet and checkbox, or the first two cells
/// of a row that begins with a number.
fn item(line: &str) -> Option<(Option<bool>, &str)> {
    if let Some(row) = line.strip_prefix('|') {
        let (first, rest) = row.split_once('|')?;
        let is_number = matches!(numbers(first.trim()), (found, "") if found.len() == 1);
        let end = rest.find('|').unwrap_or(rest.len());
        let (from, to) = (1, line.len() - rest.len() + end);
        return is_number.then(|| (None, line[from..to].trim()));
    }
    let text = BULLETS.iter().find_map(|bullet| line.strip_prefix(bullet));
    let text = text?.trim_start();
    for (boxed, ticked) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
        if let Some(text) = text.strip_prefix(boxed) {
            return Some((Some(ticked), text));
        }
    }
    Some((None, text))
}

impl Item {
    /// The task it is, if it is one. `taken` has the numbers of those before.
    fn task(self, taken: &mut BTreeSet<String>) -> Option<Task> {
        let (found, rest) = numbers(&self.text);
        // Without a checkbox, `1.5 GB` could begin any sentence.
        let marked = self.text.starts_with('`') && !found.is_empty();
        if self.ticked.is_none() && !marked {
            return None;
        }
        let called = plain(&self.text[..self.text.len() - rest.len()]);
        let rest = plain(rest.trim_start_matches([':', '|', '.', ' ']));
        let number = match found.as_slice() {
            [one] if taken.insert((*one).to_owned()) => Some((*one).to_owned()),
            _ => None,
        };
        let name = match (&number, found.is_empty()) {
            (None, false) => format!("{called}: {}", short(&rest)),
            _ => short(&rest).to_owned(),
        };
        let name = cut(&name);
        let done = self.ticked.unwrap_or_else(|| {
            let stage = self.stage.as_deref();
            stage.is_some_and(|stage| stage.eq_ignore_ascii_case(DONE_STAGE))
        });
        (!name.is_empty()).then(|| Task {
            number,
            stage: self.stage,
            needs: needs(&self.text),
            state: done.then_some(State::Done),
            adr: first_linked(&self.text).map(str::to_owned),
            ..Task::new(name)
        })
    }
}

/// The numbers `text` begins with, and what comes after them.
fn numbers(text: &str) -> (Vec<&str>, &str) {
    let (mut found, mut rest) = (Vec::new(), text);
    while let Some((number, after)) = number(rest) {
        found.push(number);
        rest = after;
        let next = BETWEEN.iter().find_map(|word| after.strip_prefix(word));
        match next.filter(|next| self::number(next).is_some()) {
            Some(next) => rest = next,
            None => break,
        }
    }
    (found, rest)
}

/// The number `text` begins with, such as `T8.1`, `2.3` or `RUVI-12`, with or
/// without backticks.
fn number(text: &str) -> Option<(&str, &str)> {
    let (word, rest) = if let Some(code) = text.strip_prefix('`') {
        code.split_once('`')?
    } else {
        let end = text.find(|at: char| !at.is_ascii_alphanumeric() && at != '.' && at != '-');
        let word = &text[..end.unwrap_or(text.len())];
        // The end of a sentence.
        let word = word.trim_end_matches('.');
        (word, &text[word.len()..])
    };
    let digits = word.trim_start_matches(|at: char| at.is_ascii_uppercase());
    let digits = digits.strip_prefix('-').unwrap_or(digits);
    let digits = digits
        .strip_suffix(|at: char| at.is_ascii_lowercase())
        .unwrap_or(digits);
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|at| at.is_ascii_digit());
    let is_number = word.contains(['.', '-']) && digits.split('.').all(all_digits);
    is_number.then_some((word, rest))
}

/// The numbers after each "needs", once each.
fn needs(text: &str) -> Vec<String> {
    // Same length as `text`, so a place in one is a place in the other.
    let lower = text.to_ascii_lowercase();
    let (mut needs, mut known) = (Vec::new(), BTreeSet::new());
    for (at, word) in lower.match_indices(NEEDS) {
        for need in numbers(&text[at + word.len()..]).0 {
            if known.insert(need) {
                needs.push(need.to_owned());
            }
        }
    }
    needs
}

/// The first part of what a task says.
fn short(text: &str) -> &str {
    let ends = NAME_ENDS.iter().flat_map(|end| text.match_indices(end));
    let ends = ends.map(|(at, _)| at);
    let end = ends.filter(|at| text[..*at].chars().nth(MIN_NAME_CHARS - 1).is_some());
    let text = &text[..end.min().unwrap_or(text.len())];
    text.trim().trim_end_matches(['.', ':', ';'])
}

/// The start of `text` without the marks of Markdown, and with the text of
/// each link only.
pub(super) fn plain(text: &str) -> String {
    let end = text.char_indices().nth(MAX_PLAIN_CHARS);
    let text = &text[..end.map_or(text.len(), |(at, _)| at)];
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, link)) = rest.split_once('[') {
        plain.push_str(before);
        let parts = link.split_once("](");
        let parts = parts.and_then(|(name, link)| Some((name, link.split_once(')')?.1)));
        let (name, after) = parts.unwrap_or(("[", link));
        plain.push_str(name);
        rest = after;
    }
    plain.push_str(rest);
    let plain = plain.replace("**", "").replace('`', "");
    let plain = plain.replace(char::is_control, " ");
    plain.trim().to_owned()
}

/// `text` as long as a task may have it.
pub(super) fn cut(text: &str) -> String {
    if text.chars().count() <= MAX_TEXT_CHARS {
        return text.to_owned();
    }
    let start = text.chars().take(MAX_TEXT_CHARS - 1);
    start.chain([CUT]).collect()
}
