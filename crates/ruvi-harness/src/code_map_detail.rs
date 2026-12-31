//! What the code map says beside the card of one part (harness decision
//! `0115`): what the part is for, and what changed in it.

use ruvi_harnessd::backend::permission::cut_chars;
use serde_json::{Value, json};

use crate::agents_map_cards::{DEFAULT, WARN};
use crate::code_map_cards::Part;

/// The most functions of each kind that stand for a change without a title.
const MAX_FUNCTIONS: usize = 4;
/// The longest text that Ruvi takes.
const MAX_CHARS: usize = 512;
/// The heading of what changed.
const CHANGED: &str = "what changed";
/// Between the names of a path.
const PATH: &str = "::";

fn row(label: &str, text: &str) -> Value {
    let style = if label.is_empty() { DEFAULT } else { WARN };
    json!({ "label": label, "style": style, "text": cut_chars(text, MAX_CHARS) })
}

/// `a, b, c and 4 more`. One more is named, as it takes no more room.
fn list(names: &[&str], most: usize) -> String {
    let most = most + usize::from(names.len() == most + 1);
    let shown = names[..most.min(names.len())].join(", ");
    match names.len().saturating_sub(most) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// The name of a symbol, with its type when it is inside of one: three
/// functions named `new` are not the same.
fn with_type(name: &str) -> &str {
    let Some((before, _)) = name.rsplit_once(PATH) else {
        return name;
    };
    let start = before.rfind(PATH).map_or(0, |at| at + PATH.len());
    if name[start..].starts_with(char::is_uppercase) {
        &name[start..]
    } else {
        &name[before.len() + PATH.len()..]
    }
}

/// What the functions say when no commit does: which are new, different or
/// gone, one line for each.
fn by_functions(part: &Part) -> Vec<String> {
    let kinds = [
        ("new", "added"),
        ("different", "changed"),
        ("gone", "removed"),
    ];
    let said = kinds.iter().filter_map(|(word, change)| {
        let of_kind = part.changed.iter().filter(|c| c.change == *change);
        let names: Vec<&str> = of_kind.map(|c| with_type(&c.name)).collect();
        (!names.is_empty()).then(|| format!("{word}: {}", list(&names, MAX_FUNCTIONS)))
    });
    said.collect()
}

/// The texts beside the card of `part`.
pub fn detail(part: &Part) -> Vec<Value> {
    let about = part.about.as_ref().or(part.file.as_ref());
    let mut rows: Vec<_> = about.map(|about| row("", about)).into_iter().collect();
    if part.changed.is_empty() {
        return rows;
    }
    let mut said = part.titles.clone();
    if said.is_empty() {
        said = by_functions(part);
    }
    if part.more_titles > 0 {
        said.push(format!("and {} more", part.more_titles));
    }
    let label = |at| if at == 0 { CHANGED } else { "" };
    let said = said.iter().enumerate();
    rows.extend(said.map(|(at, text)| row(label(at), text)));
    rows
}

#[cfg(test)]
#[path = "code_map_detail_tests.rs"]
mod tests;
