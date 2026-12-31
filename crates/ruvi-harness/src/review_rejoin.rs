//! An open review joined again with the user's files, after they changed
//! (`docs/collective-design.md` §8, Ruvi's decision 0050).

use ruvi_harnessd::chats::sent::SentCode;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use ruvi_plugin_sdk::protocol::{STALE_VERSION, methods};

use crate::review::{Work, assemble_review, nodes_of};
use crate::review_points::point_into;
use crate::review_proofs::OpenedReview;
use crate::review_pull_text::Pull;
use crate::review_wire::base;

/// How often a join starts over because the user was typing in the file.
const MAX_TRIES: usize = 3;

/// Joins the work of `opened` with the user's files as they are now, and
/// updates the review in Ruvi and in its chat. Returns it as it is now, or
/// `None` when that changes nothing.
///
/// # Errors
/// When a file can't be read or joined, or Ruvi refuses the update. The
/// review is as it was then.
pub(crate) async fn rejoin(
    host: &Host,
    opened: &OpenedReview,
) -> Result<Option<OpenedReview>, String> {
    let mut tries = 1;
    loop {
        let on = opened.pull.sent.of(&opened.work.target);
        let files = assemble_review(host, &opened.work, on.as_ref()).await?;
        if let Some(err) = files.join_failed {
            // Without the join the agent's changes would vanish from the tab.
            return Err(err);
        }
        if files.proposed == opened.files.proposed && on == opened.pull.on {
            return Ok(None);
        }
        let changes = if files.proposed.is_empty() {
            // Ruvi can't show a review of no file, nor close one.
            nothing_in(
                &opened.work,
                opened.files.proposed_paths.iter(),
                on.as_ref(),
            )
        } else {
            files.proposed.clone()
        };
        let mut pull = Pull {
            on,
            ..opened.pull.clone()
        };
        pull.told = pull.wire(&opened.work, &opened.nodes);
        let update = json!({
            "review": opened.review,
            "description": opened.work.summary(&files).unwrap_or_default(),
            "changes": changes,
            "pullRequest": pull.told,
        });
        match host
            .request::<_, Value>(methods::REVIEW_UPDATE, &update)
            .await
        {
            Ok(_) => {
                let note = opened.work.note(opened.review, &files);
                opened.outcomes.updated(opened.review, note);
                return Ok(Some(OpenedReview {
                    files,
                    pull,
                    ..opened.clone()
                }));
            }
            Err(err) if err.code == STALE_VERSION && tries < MAX_TRIES => tries += 1,
            Err(err) => return Err(err.message),
        }
    }
}

/// Changes that propose nothing for each of `paths` in the review of `work`:
/// its description says why, and the user can end it. A file that `on` has
/// starts from there.
pub(crate) fn nothing_in<'a>(
    work: &Work,
    paths: impl Iterator<Item = &'a String>,
    on: Option<&SentCode>,
) -> Vec<Value> {
    let root = &work.target.project_root;
    paths
        .map(|path| {
            let mut change = json!({ "path": root.join(path), "edits": [] });
            if let Some(file) = on.and_then(|on| on.file(path)) {
                change["base"] = base(file.after.as_deref());
            }
            change
        })
        .collect()
}

/// Points `raw_nodes`, as the daemon sent them, into `joined`, and returns
/// the ones that differ from `before`.
pub(crate) fn changed_nodes(
    joined: &mut OpenedReview,
    raw_nodes: Vec<Value>,
    before: &[Value],
) -> Vec<Value> {
    let mut flow = json!({ "nodes": raw_nodes });
    point_into(&mut flow, &json!(joined.review), &joined.files);
    let nodes = nodes_of(&flow);
    let changed = nodes.iter().filter(|node| !before.contains(node));
    let changed = changed.cloned().collect();
    (joined.raw_nodes, joined.nodes) = (raw_nodes, nodes);
    changed
}
