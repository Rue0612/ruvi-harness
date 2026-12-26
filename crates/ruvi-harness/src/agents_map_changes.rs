//! What to tell Ruvi when the map changes: only the cards and links that are
//! not the same (Ruvi's `ui/flow/update`).

use std::collections::HashMap;

use serde_json::{Value, json};

type Key<'a> = (&'a str, &'a str);

fn by<'a>(list: &'a Value, key: impl Fn(&'a Value) -> Key<'a>) -> HashMap<Key<'a>, &'a Value> {
    let items = list.as_array().into_iter().flatten();
    items.map(|item| (key(item), item)).collect()
}

fn word<'a>(item: &'a Value, field: &str) -> &'a str {
    item[field].as_str().unwrap_or_default()
}

/// The items of `now` that `was` does not have like that, and the keys of
/// those that are gone.
fn differ<'a>(
    was: &'a Value,
    now: &'a Value,
    key: impl Fn(&'a Value) -> Key<'a> + Copy,
) -> (Vec<&'a Value>, Vec<Key<'a>>) {
    let (old, new) = (by(was, key), by(now, key));
    let items = now.as_array().into_iter().flatten();
    let changed = items.filter(|item| old.get(&key(item)) != Some(item));
    let gone = old.keys().filter(|key| !new.contains_key(*key)).copied();
    (changed.collect(), gone.collect())
}

/// The update that makes the map `was` into `now`, both whole.
pub fn changes(was: &Value, now: &Value) -> Value {
    let (nodes, gone) = differ(&was["nodes"], &now["nodes"], |node| (word(node, "id"), ""));
    let ends = |edge| (word(edge, "from"), word(edge, "to"));
    let (edges, unlinked) = differ(&was["edges"], &now["edges"], ends);
    let unlinked = unlinked.iter();
    let unlinked = unlinked.map(|(from, to)| json!({ "from": from, "to": to }));
    json!({
        "flow": now["flow"],
        "upsertNodes": nodes,
        "removeNodes": gone.iter().map(|(id, _)| id).collect::<Vec<_>>(),
        "upsertEdges": edges,
        "removeEdges": unlinked.collect::<Vec<_>>(),
        "summary": now["summary"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_is_sent() {
        let node = |id: &str, title: &str| json!({ "id": id, "title": title });
        let edge = |to: &str, style: &str| json!({ "from": "a", "to": to, "style": style });
        let was = json!({ "flow": 1, "summary": [],
            "nodes": [node("a", "A"), node("b", "B"), node("c", "C")],
            "edges": [edge("b", "ok"), edge("c", "ok")] });
        let now = json!({ "flow": 1, "summary": ["x"],
            "nodes": [node("a", "A"), node("b", "new"), node("d", "D")],
            "edges": [edge("b", "warn"), edge("d", "ok")] });
        let update = changes(&was, &now);
        assert_eq!(
            update["upsertNodes"],
            json!([node("b", "new"), node("d", "D")])
        );
        assert_eq!(update["removeNodes"], json!(["c"]));
        assert_eq!(
            update["upsertEdges"],
            json!([edge("b", "warn"), edge("d", "ok")])
        );
        assert_eq!(update["removeEdges"], json!([{ "from": "a", "to": "c" }]));
        assert_eq!(update["summary"], json!(["x"]));
    }
}
