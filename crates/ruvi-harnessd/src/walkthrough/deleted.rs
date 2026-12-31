//! The card of a file that goes: one for the whole file, because the user
//! answers for all of it at once, and it says where its code is now.

use std::collections::BTreeSet;

use collective::cartography::graph::NodeId;
use collective::cartography::symbol::SymbolKind;

use super::change_line::{counted, verb};
use super::{
    ChangedFile, Cohort, Item, Status, Turn, WalkthroughInput, add_line, callers, file_cohort,
    file_node_id, is_risk_path, lost_callers, node_of, symbol_cohort,
};

/// Files a card names as the new place of its code before it counts the rest.
const MAX_NAMED: usize = 3;

/// What happens to the code of the removed file at `path`.
#[derive(Default)]
struct Fate<'a> {
    /// Its symbols, and those with the same code in another file.
    symbols: usize,
    moved: usize,
    /// The files the moved ones are in now.
    now_in: BTreeSet<&'a str>,
    /// Unchanged symbols elsewhere that still name what is gone.
    users: BTreeSet<NodeId>,
    /// Calls from unchanged code that don't find what moved.
    lost: usize,
    /// Tests that are not in another file now.
    tests: usize,
}

impl<'a> Fate<'a> {
    fn of(input: &WalkthroughInput<'_>, turn: &'a Turn<'_>, path: &str) -> Self {
        let mut fate = Self::default();
        let keys = turn.changed.iter().filter(|key| key.path == path);
        for key in keys {
            fate.symbols += 1;
            let users = node_of(input.base, key).map(|node| callers(input.base, node));
            let users = users.into_iter().flatten().filter(|user| {
                let user = input.base.key(*user);
                user.is_some_and(|user| !turn.changed.contains(&user))
            });
            if let Some(new) = turn.moves.to(key) {
                fate.moved += 1;
                fate.now_in.insert(&new.path);
                let users: Vec<NodeId> = users.collect();
                fate.lost += lost_callers(input, new, &users);
                continue;
            }
            fate.users.extend(users);
            let cohort = symbol_cohort(&key.path, &key.qualname, key.kind);
            let is_test = cohort == Cohort::TestsDocs
                && matches!(key.kind, SymbolKind::Fn | SymbolKind::Method);
            fate.tests += usize::from(is_test);
        }
        fate
    }

    /// Where the code is now, in one line; empty when nothing moved.
    fn place(&self) -> String {
        let mut files: Vec<String> = self.now_in.iter().map(|&path| path.to_owned()).collect();
        if files.len() > MAX_NAMED {
            let rest = counted(files.len() - MAX_NAMED, "more file");
            files.truncate(MAX_NAMED);
            files.push(rest);
        }
        let files = files.join(", ");
        match self.moved {
            0 => String::new(),
            all if all == self.symbols => format!("All its code is now in {files}."),
            some => format!(
                "{some} of its {} {} now in {files}; the rest goes.",
                counted(self.symbols, "symbol"),
                verb(some, "is", "are")
            ),
        }
    }
}

/// The card of `file`, which goes.
pub(super) fn item(input: &WalkthroughInput<'_>, turn: &Turn<'_>, file: &ChangedFile) -> Item {
    let fate = Fate::of(input, turn, &file.path);
    let mut body = match &file.same_text {
        Some(new) => format!("Its text is now in {new}, unchanged."),
        None => fate.place(),
    };
    let users = fate.users.len();
    if users > 0 {
        let name = verb(users, "names", "name");
        let users = counted(users, "caller");
        add_line(
            &mut body,
            &format!("{users} outside this change still {name} what is gone."),
        );
    }
    if fate.lost > 0 {
        let find = verb(fate.lost, "doesn't", "don't");
        let lost = counted(fate.lost, "caller");
        add_line(
            &mut body,
            &format!("{lost} outside this change {find} find it there."),
        );
    }
    if users == 0 && fate.lost == 0 && fate.symbols > 0 {
        add_line(&mut body, "Nothing outside this change misses it.");
    }
    if fate.tests > 0 {
        let go = verb(fate.tests, "goes", "go");
        add_line(
            &mut body,
            &format!("{} {go} with it.", counted(fate.tests, "test")),
        );
    }
    Item {
        id: file_node_id(&file.path),
        path: file.path.clone(),
        title: file.path.clone(),
        body,
        status: Status::Removed,
        cohort: file_cohort(&file.path),
        risk: users > 0 || fate.lost > 0 || fate.tests > 0 || is_risk_path(&file.path),
        untested: false,
        same: None,
        hidden: false,
        folder: false,
        runs: None,
        lines: None,
        node: None,
        key: None,
        also: BTreeSet::new(),
    }
}
