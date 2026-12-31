//! What the code map shows (harness decision `0115`): a card for each part
//! of a program, which folder it is in, where it is from above and who uses
//! whom. Ruvi makes the screens from them (`layout: "modules"`). A card has a
//! name, and a dot when the part changed; the rest is beside the card of the
//! one part the user opens ([`crate::code_map_detail`]).

use std::collections::{BTreeMap, BTreeSet};

use ruvi_harnessd::backend::permission::cut_chars;
use ruvi_harnessd::config::KeysConfig;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents_map_cards::{
    DEFAULT, MAX_MENU_TEXT, MAX_TEXT, MUTED, WARN, card_key, count, span,
};
use crate::code_map_detail::detail;

/// What the cards send.
pub const FILE: &str = "file";
pub const NEXT: &str = "next";
pub const ORGANIZE: &str = "organize";
pub const KEEP: &str = "keep";
pub const BACK: &str = "back";
/// How the action that shows another program starts; its place in the list
/// comes after.
const PROGRAM: &str = "program-";
/// How the ids of the cards start.
const PART: &str = "part-";
const FOLDER: &str = "folder-";
/// After the name of a folder.
const FOLDER_END: char = '/';
/// After the name of the program, before what is said of its folders.
const AFTER_PROGRAM: &str = " › ";
/// On the cards of what changed, and in the key that goes to the next one.
const CHANGED: &str = "●";
/// The heading of the other programs in the menu of a card.
const PROGRAMS: &str = "Programs";
/// The most cards of a flow, folders and links: what Ruvi takes.
const MAX_CARDS: usize = 512;
const MAX_FOLDERS: usize = 32;
const MAX_LINKS: usize = 1024;
/// The furthest column and row that Ruvi takes.
const MAX_PLACE: usize = 64;
/// The most programs in the menu of a card, which takes 16 actions.
const MAX_PROGRAMS: usize = 13;

/// One symbol that changed, as `code/map` answers.
#[derive(Clone, Debug, Deserialize)]
pub struct Changed {
    pub name: String,
    pub change: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub name: String,
    pub about: Option<String>,
    pub file: Option<String>,
    /// Its column and row from above.
    pub place: Option<(usize, usize)>,
    pub needs: BTreeSet<String>,
    pub changed: Vec<Changed>,
    /// What the commits since the last look say they did.
    pub titles: Vec<String>,
    /// How many more there are.
    pub more_titles: usize,
}

impl Part {
    fn has_changed(&self) -> bool {
        !self.changed.is_empty()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Program {
    /// Its directory, empty at the root of the project.
    pub dir: String,
    /// The parts in each folder of the map, by its name.
    pub folders: BTreeMap<String, Vec<String>>,
    pub parts: Vec<Part>,
}

impl Program {
    fn changed(&self) -> usize {
        self.parts.iter().filter(|p| p.has_changed()).count()
    }
}

/// The answer of `code/map`.
#[derive(Clone, Debug, Deserialize)]
pub struct Code {
    pub commit: String,
    pub programs: Vec<Program>,
}

impl Code {
    /// The program to open on: the one with the most parts that changed,
    /// else the largest.
    pub fn first(&self) -> Option<usize> {
        let size = |program: &Program| (program.changed(), program.parts.len());
        let programs = self.programs.iter().enumerate();
        programs
            .max_by_key(|(at, program)| (size(program), std::cmp::Reverse(*at)))
            .map(|(at, _)| at)
    }
}

/// All that the screen shows.
pub struct Shown<'a> {
    /// The name of the project.
    pub project: &'a str,
    pub code: &'a Code,
    /// Which program.
    pub program: usize,
    /// Who suggested its folders, while they are not the user's.
    pub suggested_by: Option<&'a str>,
    pub keys: &'a KeysConfig,
}

/// The program an action asks for.
pub fn program_of(action: &str) -> Option<usize> {
    action.strip_prefix(PROGRAM)?.parse().ok()
}

fn action(id: &str, label: &str, key: &str) -> Value {
    json!({ "id": id, "label": cut_chars(label, MAX_MENU_TEXT), "key": card_key(key) })
}

fn part_id(at: usize) -> String {
    format!("{PART}{at}")
}

fn folder_id(at: usize) -> String {
    format!("{FOLDER}{at}")
}

impl Shown<'_> {
    fn parts(&self) -> &[Part] {
        let program = self.code.programs.get(self.program);
        let parts = program.map_or(&[][..], |program| &program.parts);
        &parts[..parts.len().min(MAX_CARDS - MAX_FOLDERS)]
    }

    fn program_name(&self, at: usize) -> &str {
        let dir = self.code.programs.get(at).map_or("", |p| p.dir.as_str());
        let last = dir.rsplit('/').next().unwrap_or(dir);
        if last.is_empty() { self.project } else { last }
    }

    /// The folders of this program that have parts, by name, each with the
    /// places of its parts in the list. A part in two is in the first.
    fn folders(&self) -> Vec<(&str, BTreeSet<usize>)> {
        let Some(program) = self.code.programs.get(self.program) else {
            return Vec::new();
        };
        let mut left: BTreeMap<&str, usize> = self
            .parts()
            .iter()
            .enumerate()
            .map(|(at, part)| (part.name.as_str(), at))
            .collect();
        let mut found = Vec::new();
        for (name, parts) in &program.folders {
            let parts = parts.iter().filter_map(|part| left.remove(part.as_str()));
            found.push((name.as_str(), parts.collect::<BTreeSet<_>>()));
        }
        let found = found.into_iter();
        found
            .filter(|(_, parts)| !parts.is_empty())
            .take(MAX_FOLDERS)
            .collect()
    }

    /// The nodes, edges, folders and first line of the map.
    pub fn map(&self) -> Value {
        let folders = self.folders();
        let folder_of = |at: usize| folders.iter().position(|(_, parts)| parts.contains(&at));
        let parts = self.parts().iter().enumerate();
        let parts = parts.map(|(at, part)| self.part_card(at, part, folder_of(at)));
        let cards = folders.iter().enumerate();
        let cards = cards.map(|(at, (name, parts))| self.folder_card(at, name, parts));
        let mut summary = vec![span(self.program_name(self.program), MUTED)];
        if let Some(by) = self.suggested_by {
            let folders = count(folders.len(), "folder");
            summary.push(span(AFTER_PROGRAM, MUTED));
            summary.push(span(&format!("{folders} suggested by {by}"), DEFAULT));
        }
        json!({
            "nodes": cards.chain(parts).collect::<Vec<_>>(),
            "edges": self.links(),
            "folders": (0..folders.len()).map(folder_id).collect::<Vec<_>>(),
            "summary": summary,
        })
    }

    fn folder_card(&self, at: usize, name: &str, parts: &BTreeSet<usize>) -> Value {
        let changed = parts.iter().any(|&part| self.parts()[part].has_changed());
        let name = cut_chars(name, MAX_TEXT - 1);
        let mut card = json!({ "border": "folder" });
        if changed {
            card["status"] = span(CHANGED, WARN);
        }
        json!({
            "id": folder_id(at),
            "title": format!("{name}{FOLDER_END}"),
            "actions": self.actions(None),
            "card": card,
        })
    }

    fn part_card(&self, at: usize, part: &Part, folder: Option<usize>) -> Value {
        let mut card = json!({ "border": "none", "detail": detail(part) });
        if let Some((column, row)) = part.place
            && column.max(row) <= MAX_PLACE
        {
            card["place"] = json!({ "column": column, "row": row });
        }
        if let Some(folder) = folder {
            card["folder"] = json!(folder_id(folder));
        }
        if part.has_changed() {
            card["status"] = span(CHANGED, WARN);
        }
        json!({
            "id": part_id(at),
            "title": cut_chars(&part.name, MAX_TEXT),
            "actions": self.actions(Some(part)),
            "card": card,
        })
    }

    /// Who uses whom. Ruvi keeps this order in the rows of one part: those
    /// linked one way, then both ways, and in each those that changed first.
    fn links(&self) -> Vec<Value> {
        let parts = self.parts();
        let at: BTreeMap<&str, usize> = parts
            .iter()
            .enumerate()
            .map(|(at, part)| (part.name.as_str(), at))
            .collect();
        let of = |(from, part): (usize, &Part)| {
            let needs = part.needs.iter().filter_map(|name| at.get(name.as_str()));
            needs.map(|&to| (from, to)).collect::<Vec<_>>()
        };
        let mut links: Vec<_> = parts.iter().enumerate().flat_map(of).collect();
        links.sort_by_key(|&(from, to)| {
            let is_both = parts[to].needs.contains(&parts[from].name);
            let same = |at: usize| !parts[at].has_changed();
            (is_both, same(from), same(to), from, to)
        });
        links.truncate(MAX_LINKS);
        let link = |(from, to)| json!({ "from": part_id(from), "to": part_id(to) });
        links.into_iter().map(link).collect()
    }

    /// What each card can do. The first with no key is what `<CR>` does on
    /// the part that is open.
    fn actions(&self, part: Option<&Part>) -> Vec<Value> {
        let mut can = Vec::new();
        if part.is_some_and(|part| part.file.is_some()) {
            can.push(action(FILE, "open the file", ""));
        }
        let keys = self.keys;
        if self.suggested_by.is_some() {
            can.push(action(KEEP, "keep", &keys.code_map_keep));
            can.push(action(ORGANIZE, "organize again", &keys.code_map_organize));
            can.push(action(BACK, "undo", &keys.code_map_back));
            return can;
        }
        if self.parts().iter().any(Part::has_changed) {
            let label = format!("next {CHANGED} changed");
            can.push(action(NEXT, &label, &keys.code_map_next));
        }
        can.push(action(ORGANIZE, "organize", &keys.code_map_organize));
        let others = self.code.programs.iter().enumerate();
        let mut others: Vec<_> = others.filter(|&(at, _)| at != self.program).collect();
        others.sort_by_key(|(at, program)| (std::cmp::Reverse(program.changed()), *at));
        can.extend(others.into_iter().take(MAX_PROGRAMS).map(|(at, program)| {
            let name = self.program_name(at);
            let changed = if program.changed() > 0 {
                format!(" {CHANGED}")
            } else {
                String::new()
            };
            let mut go = action(&format!("{PROGRAM}{at}"), &format!("{name}{changed}"), "");
            go["section"] = json!(PROGRAMS);
            go
        }));
        can
    }

    /// The card of the part that changed after the card `node`, in the order
    /// of the folders and then of the parts in none, and round again.
    pub fn next_changed(&self, node: &str) -> Option<String> {
        let folders = self.folders();
        let mut order = Vec::new();
        for (at, (_, parts)) in folders.iter().enumerate() {
            order.push((folder_id(at), false));
            let parts = parts.iter();
            order.extend(parts.map(|&part| (part_id(part), self.parts()[part].has_changed())));
        }
        let loose = self.parts().iter().enumerate();
        let loose = loose.filter(|(at, _)| !folders.iter().any(|(_, parts)| parts.contains(at)));
        order.extend(loose.map(|(at, part)| (part_id(at), part.has_changed())));
        let after = order.iter().position(|(id, _)| id == node);
        order.rotate_left(after.map_or(0, |at| at + 1));
        let next = order.into_iter().find(|(_, changed)| *changed);
        next.map(|(id, _)| id)
    }

    /// The file of the card `node`.
    pub fn file_of(&self, node: &str) -> Option<&str> {
        let at: usize = node.strip_prefix(PART)?.parse().ok()?;
        self.parts().get(at)?.file.as_deref()
    }
}

#[cfg(test)]
#[path = "code_map_cards_tests.rs"]
mod tests;
