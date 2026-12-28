//! What to tell Ruvi when the map changes: only the cards and links that are
//! not the same (Ruvi's `ui/flow/update`).

use std::collections::HashMap;

use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};

/// What Ruvi shows.
pub struct Shown {
    /// The whole map, as an update.
    update: Value,
    /// Its cards say where they go.
    placed: bool,
    /// Ruvi did not take it, so it still shows an older one.
    refused: bool,
}

impl Shown {
    /// The map as it opened.
    pub fn new(update: Value, placed: bool) -> Self {
        Self {
            update,
            placed,
            refused: false,
        }
    }

    /// Sends the map `now`, unless Ruvi shows it already. One that Ruvi
    /// refuses goes again with the next news.
    pub async fn send(&mut self, host: &Host, now: Value, placed: bool) {
        let known = now == self.update;
        if known && !self.refused {
            return;
        }
        // The cards of the older map have no place of their own, so it goes
        // whole. So does one that doesn't fit what Ruvi has.
        let part = self.placed && placed && !self.refused;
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
            placed,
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

/// The update that makes the map `was` into `now`, both whole.
fn changes(was: &Value, now: &Value) -> Value {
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
