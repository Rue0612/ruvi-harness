//! What to tell Ruvi when the map changes: only the cards and links that are
//! not the same (Ruvi's `ui/flow/update`).

use std::collections::{HashMap, HashSet};

use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};

/// What Ruvi shows.
pub struct Shown {
    /// The whole map, as an update.
    update: Value,
    /// Ruvi did not take it, so it still shows an older one.
    refused: bool,
}

impl Shown {
    /// The map as it opened.
    pub fn new(update: Value) -> Self {
        Self {
            update,
            refused: false,
        }
    }

    /// Sends the map `now`, unless Ruvi shows it already. One that Ruvi
    /// refuses goes again with the next news.
    pub async fn send(&mut self, host: &Host, now: Value) {
        let known = now == self.update;
        if known && !self.refused {
            return;
        }
        // One that doesn't fit what Ruvi has goes whole.
        let part = !self.refused;
        let mut sent = Ok(());
        if part {
            sent = update(host, &changes(&self.update, &now)).await;
        }
        if !part || sent.is_err() {
            sent = update(host, &now).await;
        }
        if let Err(err) = &sent
            && !known
        {
            eprintln!("ruvi-harness: cannot update the map: {err}");
        }
        *self = Self {
            update: now,
            refused: sent.is_err(),
        };
    }
}

async fn update(host: &Host, news: &Value) -> Result<(), HostError> {
    let sent = host.request::<_, Value>(methods::UI_FLOW_UPDATE, news);
    sent.await.map(drop)
}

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

/// Whether the cards of `now` are in its order after Ruvi takes the news: those
/// of `was` that stay, then the new ones.
fn keeps_order(was: &Value, now: &Value) -> bool {
    let ids = |map: &Value| -> Vec<String> {
        let nodes = map["nodes"].as_array().into_iter().flatten();
        nodes.map(|node| word(node, "id").to_owned()).collect()
    };
    let (old, new) = (ids(was), ids(now));
    let (known, still): (HashSet<_>, HashSet<_>) = (old.iter().collect(), new.iter().collect());
    let stay = old.iter().filter(|id| still.contains(id));
    let more = new.iter().filter(|id| !known.contains(id));
    stay.chain(more).eq(&new)
}

/// The update that makes the map `was` into `now`, both whole.
fn changes(was: &Value, now: &Value) -> Value {
    if !keeps_order(was, now) {
        return now.clone();
    }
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
        "folders": now["folders"],
        "mapFolders": now["mapFolders"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_is_sent() {
        let node = |id: &str, title: &str| json!({ "id": id, "title": title });
        let edge = |to: &str, style: &str| json!({ "from": "a", "to": to, "style": style });
        let was = json!({ "flow": 1, "summary": [], "folders": [],
            "nodes": [node("a", "A"), node("b", "B"), node("c", "C")],
            "edges": [edge("b", "ok"), edge("c", "ok")] });
        let now = json!({ "flow": 1, "summary": ["x"], "folders": ["a"], "mapFolders": ["d"],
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
        assert_eq!(update["folders"], json!(["a"]));
        assert_eq!(update["mapFolders"], json!(["d"]));
    }

    /// A folder has its cards in the order of the map, and Ruvi puts a new
    /// card last.
    #[test]
    fn a_card_that_is_not_the_last_sends_the_whole_map() {
        let map = |ids: &[&str]| {
            let nodes: Vec<_> = ids.iter().map(|id| json!({ "id": id })).collect();
            json!({ "flow": 1, "nodes": nodes, "edges": [], "summary": [], "folders": [] })
        };
        let was = map(&["a", "b", "c"]);
        for now in [map(&["a", "x", "b", "c"]), map(&["b", "a", "c"])] {
            assert_eq!(changes(&was, &now), now);
        }
        for now in [map(&["a", "b", "c", "x"]), map(&["a", "c"])] {
            assert!(changes(&was, &now)["nodes"].is_null());
        }
    }
}
