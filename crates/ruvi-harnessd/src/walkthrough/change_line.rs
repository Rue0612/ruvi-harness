//! The second line of a node in the review map: what kind of change it is, in
//! the color of that kind, which its box has too (decision 0126).

use serde_json::{Value, json};

use super::{Item, Runs, SameCode, Status, runs_by_path};

/// `{count} {noun}`, with an `s` unless there is one.
pub(super) fn counted(count: usize, noun: &str) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{s}")
}

/// `one` for a count of one, `many` for any other.
pub(super) const fn verb(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// A `card` of one line of `text`, in the theme's color for `style`.
pub(crate) fn card(text: &str, style: &str) -> Value {
    json!({ "lines": [[span(text, style)]] })
}

impl Status {
    /// The theme color of the change, as `ui/flow` names it.
    pub(crate) const fn style(self) -> &'static str {
        match self {
            Self::Added => "ok",
            Self::Changed => "info",
            Self::Removed => "risk",
        }
    }
}

/// What `item` changes, such as `+ new fn`. Ruvi itself marks what it `asks`
/// about in a file whose path says that it runs on its own.
pub(super) fn change_card(item: &Item, asks: bool) -> Value {
    let what = item.key.as_ref().map_or("file", |key| key.kind.as_str());
    let text = match item.status {
        _ if !item.also.is_empty() => "~ several changes".to_owned(),
        _ if item.same == Some(SameCode::Moved) => "~ moved".to_owned(),
        _ if item.same == Some(SameCode::Cosmetic) => "~ comments or formatting".to_owned(),
        Status::Added => format!("+ new {what}"),
        Status::Changed => "~ changed".to_owned(),
        Status::Removed => format!("− removed {what}"),
    };
    let style = if item.same == Some(SameCode::Moved) || !item.also.is_empty() {
        Status::Changed.style()
    } else {
        item.status.style()
    };
    let mut line = vec![span(&text, style)];
    // What the user must see even while the box is small, or before what the
    // agent says in it.
    // Only the title of a folder's box ends like this.
    let folder = item.title.ends_with('/');
    let ruvi_marks = asks && !folder && runs_by_path(&item.path).is_some_and(Runs::on_its_own);
    if item.runs.is_some() && !ruvi_marks {
        line.push(span(" · can run", "risk"));
    }
    if item.hidden {
        line.push(span(" · invisible characters", "risk"));
    }
    if item.untested {
        line.push(span(" · no test", "warn"));
    }
    json!({ "style": style, "lines": [line] })
}

/// The `size` of the whole change, and how many of its files run without
/// being called.
pub(super) fn summary_card(size: &str, runs: usize) -> Value {
    let mut line = vec![span(size, "muted")];
    if runs > 0 {
        let runs = format!(" · {} can run", counted(runs, "file"));
        line.push(span(&runs, "risk"));
    }
    json!({ "lines": [line] })
}

fn span(text: &str, style: &str) -> Value {
    json!({ "text": text, "style": style })
}
