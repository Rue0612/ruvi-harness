//! What the pages of a plan say: the first about the whole of it, then one
//! for each task (harness decision `0045`).
//!
//! All of the text shows. Ruvi cuts a line at the window's edge, so a longer
//! one goes on in the next: a plan can't hide what it asks for.

use serde::Deserialize;

use crate::protocol_home::{Span, Style};

/// Longest line of a page, in columns: what fits in a terminal of 80.
const COLUMNS: usize = 76;
/// Columns of the longest bar.
const BAR: usize = 36;
const FULL: &str = "▄";
/// Columns of the names before a value.
const NAMES: usize = 18;
/// Columns of the numbers of the test's lines, with the gap after them.
const NUMBERS: usize = 6;
/// In the place of an empty list.
const NOTHING: &str = "nothing";

/// A plan, as the daemon's `team/plan` tells it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub goal: String,
    pub conventions: Vec<String>,
    pub contracts: Vec<Contract>,
    pub tasks: Vec<PlanTask>,
    /// Most tasks that can run at the same time.
    pub at_once: usize,
    /// Of the text, while it is a draft.
    #[serde(default)]
    pub hash: Option<String>,
    /// As it was written, while it is a draft.
    #[serde(default)]
    pub text: Option<String>,
    /// Of the first page, while it is a draft.
    #[serde(default)]
    pub page_hash: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Contract {
    pub name: String,
    /// Where it is: `src/a.rs::Name`.
    pub item: String,
    pub signature: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanTask {
    pub id: String,
    pub goal: String,
    pub size: String,
    pub owns: Vec<String>,
    pub provides: Vec<String>,
    pub needs: Vec<String>,
    pub after: Vec<String>,
    pub test: Test,
    /// When it starts and ends, in steps, with enough agents.
    #[serde(default)]
    pub span: Option<(u32, u32)>,
    /// Of its page, while the plan is a draft.
    #[serde(default)]
    pub hash: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Test {
    pub file: String,
    pub name: String,
    pub code: String,
}

type Line = Vec<Span>;

impl Plan {
    /// How many pages it has.
    pub const fn pages(&self) -> usize {
        self.tasks.len() + 1
    }

    /// The page of the task `id`, or the first one.
    pub fn page_of(&self, id: Option<&str>) -> usize {
        let at = self.tasks.iter().position(|task| Some(&*task.id) == id);
        at.map_or(0, |at| at + 1)
    }

    /// What the title says of `page`.
    pub fn title(&self, page: usize) -> String {
        let name = self.task(page).map_or("the plan", |task| &task.id);
        format!("{name}  {} of {}", page + 1, self.pages())
    }

    /// The hash of `page`, while the plan is a draft.
    pub fn hash_of(&self, page: usize) -> Option<&String> {
        match self.task(page) {
            Some(task) => task.hash.as_ref(),
            None => self.page_hash.as_ref(),
        }
    }

    fn task(&self, page: usize) -> Option<&PlanTask> {
        self.tasks.get(page.checked_sub(1)?)
    }

    pub fn lines(&self, page: usize) -> Vec<Line> {
        self.task(page)
            .map_or_else(|| self.whole(), |task| self.one(task))
    }

    /// The page of the whole plan: what every agent is told, and who waits
    /// for whom.
    fn whole(&self) -> Vec<Line> {
        let mut lines = vec![heading("GOAL")];
        lines.extend(wrapped("", &self.goal, Style::Normal));
        if !self.conventions.is_empty() {
            lines.extend([Vec::new(), heading("RULES FOR EVERY AGENT")]);
            for (at, rule) in self.conventions.iter().enumerate() {
                lines.extend(wrapped(&format!("{} ", at + 1), rule, Style::Normal));
            }
        }
        if !self.contracts.is_empty() {
            lines.extend([Vec::new(), heading("CONTRACTS")]);
            for (at, contract) in self.contracts.iter().enumerate() {
                if at > 0 {
                    lines.push(Vec::new());
                }
                lines.extend(self.contract(contract));
            }
        }
        lines.extend([Vec::new(), self.when_heading()]);
        lines.extend(self.when());
        lines
    }

    fn contract(&self, contract: &Contract) -> Vec<Line> {
        let who = |has: fn(&PlanTask) -> &[String]| {
            let tasks = self.tasks.iter();
            let tasks = tasks.filter(|task| has(task).contains(&contract.name));
            listed(&tasks.map(|task| &*task.id).collect::<Vec<_>>())
        };
        let mut lines = wrapped("", &contract.name, Style::Ok);
        lines.extend(wrapped("  in         ", &contract.item, Style::Muted));
        for line in contract.signature.lines() {
            lines.extend(wrapped("  ", line, Style::Normal));
        }
        let by = who(|task| &task.provides);
        lines.extend(wrapped("  written by ", &by, Style::Normal));
        let by = who(|task| &task.needs);
        lines.extend(wrapped("  used by    ", &by, Style::Normal));
        lines
    }

    fn when_heading(&self) -> Line {
        let at_once = format!(
            "   up to {} at once",
            crate::agents_map_cards::count(self.at_once, "agent")
        );
        vec![
            Span::new("WHO RUNS WHEN", Style::Muted),
            Span::new(at_once, Style::Muted),
        ]
    }

    /// A bar for each task, from when it can start to when it ends.
    fn when(&self) -> Vec<Line> {
        let ends = self.tasks.iter().filter_map(|task| task.span);
        let last = ends.map(|(_, end)| end as usize).max().unwrap_or(1).max(1);
        let mut lines = Vec::new();
        for task in &self.tasks {
            lines.extend(wrapped("", &task.id, Style::Normal));
            let Some((start, end)) = task.span else {
                continue;
            };
            let column = |step: u32| step as usize * BAR / last;
            let (from, to) = (column(start), column(end));
            let bar = FULL.repeat(to.saturating_sub(from).max(1));
            let style = if start == 0 {
                Style::Info
            } else {
                Style::Muted
            };
            let bar = vec![
                Span::new(" ".repeat(NAMES + from), Style::Normal),
                Span::new(bar, style),
            ];
            let Some(name) = lines.last_mut().filter(|_| width(&task.id) < NAMES) else {
                lines.push(bar);
                continue;
            };
            let gap = NAMES - width(&task.id) + from;
            name.push(Span::new(" ".repeat(gap), Style::Normal));
            name.extend(bar.into_iter().skip(1));
        }
        lines
    }

    /// The page of a task: all that its agent is told, and the test that it
    /// is not.
    fn one(&self, task: &PlanTask) -> Vec<Line> {
        let mut lines = wrapped("", &task.id, Style::Accent);
        lines.push(vec![Span::new(&*task.size, Style::Muted)]);
        lines.extend(wrapped("", &task.goal, Style::Normal));
        lines.push(Vec::new());
        let from = |name: &String| {
            let mut tasks = self.tasks.iter();
            let by = tasks.find(|task| task.provides.contains(name));
            by.map_or_else(|| name.clone(), |by| format!("{name} from {}", by.id))
        };
        let uses: Vec<String> = task.needs.iter().map(from).collect();
        for (name, values, style) in [
            ("Only it changes", &task.owns, Style::Normal),
            ("Gives", &task.provides, Style::Ok),
            ("Uses", &uses, Style::Ok),
            ("Waits for", &task.after, Style::Normal),
        ] {
            if values.is_empty() {
                lines.extend(wrapped(&format!("{name:NAMES$}"), NOTHING, Style::Muted));
            }
            for (at, value) in values.iter().enumerate() {
                let name = if at == 0 { name } else { "" };
                lines.extend(wrapped(&format!("{name:NAMES$}"), value, style));
            }
        }
        lines.push(Vec::new());
        lines.push(vec![
            Span::new("THE TEST THAT JUDGES IT", Style::Muted),
            Span::new("   its agent never sees it", Style::Warn),
        ]);
        let test = format!("{} in {}", task.test.name, task.test.file);
        lines.extend(wrapped("", &test, Style::Muted));
        for (at, line) in task.test.code.lines().enumerate() {
            let number = format!("{:>4}  ", at + 1);
            debug_assert_eq!(number.len(), NUMBERS);
            lines.extend(wrapped(&number, line, Style::Normal));
        }
        lines
    }
}

fn heading(text: &str) -> Line {
    vec![Span::new(text, Style::Muted)]
}

fn listed(names: &[&str]) -> String {
    if names.is_empty() {
        NOTHING.to_owned()
    } else {
        names.join(", ")
    }
}

/// Columns of `text`, or more: a character that is not ASCII may take two.
fn width(text: &str) -> usize {
    text.chars().map(columns).sum()
}

const fn columns(letter: char) -> usize {
    if letter.is_ascii() { 1 } else { 2 }
}

/// `text` after `before`, on as many lines as it takes. It breaks after a
/// space when there is one.
fn wrapped(before: &str, text: &str, style: Style) -> Vec<Line> {
    let room = COLUMNS - width(before);
    let mut lines = Vec::new();
    let mut rest = text;
    loop {
        let mut used = 0;
        let cut = rest.char_indices().find(|(_, letter)| {
            used += columns(*letter);
            used > room
        });
        let (now, later) = cut.map_or((rest, ""), |(at, _)| {
            let space = rest[..at].rfind(' ').map(|space| space + 1);
            // Indentation is no place to break.
            let word = space.filter(|end| !rest[..*end].trim().is_empty());
            rest.split_at(word.unwrap_or(at))
        });
        let start = if lines.is_empty() {
            before.to_owned()
        } else {
            " ".repeat(width(before))
        };
        let mut line = vec![Span::new(now, style)];
        if !start.is_empty() {
            line.insert(0, Span::new(start, Style::Muted));
        }
        lines.push(line);
        rest = later;
        if rest.is_empty() {
            return lines;
        }
    }
}

#[cfg(test)]
#[path = "plan_pages_tests.rs"]
pub mod tests;
