//! The nodes of a walkthrough that point into its review.

use ruvi_harnessd::join::MarkedSymbol;
use ruvi_harnessd::walkthrough::{MAX_NODE_BODY_CHARS, clip, file_node_id, symbol_node_id};
use serde_json::{Value, json};

use crate::review_delete::GOES;
use crate::review_wire::Review;
use crate::review_words::with_line;

/// Points the walkthrough's review targets into review `id`. A node whose
/// file is not in the review loses its target and says why. Dual-edited symbols
/// (or file-level nodes for dual-edited files) are escalated to `risk`.
pub(crate) fn point_into(flow: &mut Value, id: &Value, review: &Review) {
    let Some(nodes) = flow["nodes"].as_array_mut() else {
        return;
    };
    for node in nodes {
        if node["target"]["kind"] != "review" {
            continue;
        }
        let file = node["target"]["file"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if review.proposed_paths.contains(&file) {
            node["target"]["review"] = id.clone();
            if let Some(symbols) = review.both_sides.get(&file) {
                mark_both_sides(node, &file, symbols);
            }
            if review.deletions.contains(&file) {
                add_to_body(node, GOES);
            }
            continue;
        }
        let gone = review.gone.iter().find(|(path, _)| *path == file);
        if let Some((_, why)) = gone.filter(|_| review.waits) {
            // The review has the file, with nothing to change.
            node["target"]["review"] = id.clone();
            add_to_body(node, &format!("Nothing to change now: {why}."));
            continue;
        }
        let why = review
            .held
            .iter()
            .chain(gone)
            .find(|(path, _)| *path == file)
            .map_or("not proposed", |(_, why)| why.as_str());
        add_to_body(node, &format!("Not in the review: {why}."));
        node["target"] = json!({ "kind": "none" });
    }
}

/// Escalates a walkthrough node to `risk` when it represents a dual-edited
/// symbol (or a collapsed file node containing dual-edited symbols).
fn mark_both_sides(node: &mut Value, file: &str, symbols: &[MarkedSymbol]) {
    let node_id = node["id"].as_str().unwrap_or_default();
    let is_node = |symbol: &MarkedSymbol| symbol_node_id(&symbol.key(file)) == node_id;
    let detail = if symbols.iter().any(is_node) {
        "Both sides changed this symbol.".to_owned()
    } else if node_id != file_node_id(file) {
        return;
    } else {
        let names = symbols
            .iter()
            .map(|sym| sym.qualname.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("Both sides changed: {names}.")
    };
    node["kind"] = json!("risk");
    let has_risk = node["tags"]
        .as_array()
        .is_some_and(|tags| tags.iter().any(|tag| tag == "risk"));
    if !has_risk {
        if let Some(tags) = node["tags"].as_array_mut() {
            tags.push(json!("risk"));
        } else {
            node["tags"] = json!(["risk"]);
        }
    }
    add_to_body(node, &detail);
}

/// Adds `line` to what `node` says.
fn add_to_body(node: &mut Value, line: &str) {
    let body = node["body"].as_str().unwrap_or_default();
    node["body"] = json!(clip(&with_line(body, line), MAX_NODE_BODY_CHARS));
}
