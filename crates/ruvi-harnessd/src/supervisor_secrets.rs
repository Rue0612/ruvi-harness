//! `review/secrets`: looks for secrets in what Ruvi would push of a review
//! that nobody read (decision `0155`).
//!
//! It answers where one is, never what it is. What can't be checked is an
//! error, and the review is read as always.

use std::path::PathBuf;

use ruvi_harness_sandbox::{CanaryRegistry, ScanVerdict, SecretScanner};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::hidden_chars::without_hidden;
use crate::supervisor::{RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params};
use crate::worktrees::WorktreeStore;

/// What a place is called when its own name would show the secret.
const A_NAME: &str = "the name of a file";
const THE_TITLE: &str = "the title";
const THE_TEXT: &str = "the description";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecretsParams {
    repo_path: PathBuf,
    /// The agent that did the work.
    id: String,
    files: Vec<SentFile>,
    /// The title and the description of the pull request.
    title: String,
    text: String,
}

/// A file as the push would change it.
#[derive(Deserialize)]
struct SentFile {
    path: String,
    /// `None` for a new file.
    before: Option<String>,
    /// `None` for one that goes.
    after: Option<String>,
}

impl Supervisor {
    /// Answers `{ found }`: the places that have what looks like a secret.
    pub(crate) fn handle_review_secrets(&self, params: Value) -> RpcResult {
        let req: SecretsParams = parse_params(params)?;
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        let mut known = vec![self.project_secrets(&store, &req.id)?];
        // The agent saw these in the place of the real ones.
        let slot = self.agents.get(store.repo_root(), &req.id);
        known.extend(slot.map(|slot| (*slot.secrets).clone()));
        Ok(json!({ "found": found(&req, &known) }))
    }
}

/// The places of `req` with one of the `known` secrets, or the shape of one.
fn found(req: &SecretsParams, known: &[CanaryRegistry]) -> Vec<String> {
    let has = |text: &str| {
        // As it is written, and as it is read.
        let seen = without_hidden(text);
        let mut all = known.iter().map(SecretScanner::new);
        all.any(|scanner| {
            let mut texts = [text, &seen].into_iter();
            texts.any(|text| scanner.scan_str(text) != ScanVerdict::Clean)
        })
    };
    let mut found = Vec::new();
    for file in &req.files {
        if has(&file.path) {
            found.push(A_NAME.to_owned());
        } else if let Some(after) = &file.after
            && has(&added(file.before.as_deref().unwrap_or_default(), after))
        {
            found.push(file.path.clone());
        }
    }
    if has(&req.title) {
        found.push(THE_TITLE.to_owned());
    }
    if has(&req.text) {
        found.push(THE_TEXT.to_owned());
    }
    found
}

/// The lines of `after` between those that start and that end both texts.
///
/// **Safest:** it has every added line, and also the old ones between two
/// changes. A secret there only means that the user reads the review.
fn added(before: &str, after: &str) -> String {
    let (old, new): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let same = |(a, b): &(&&str, &&str)| a == b;
    let start = old.iter().zip(&new).take_while(same).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = old.iter().rev().zip(new.iter().rev());
    let end = end.take_while(same).count();
    new[..new.len() - end].join("\n")
}

#[cfg(test)]
#[path = "supervisor_secrets_tests.rs"]
mod tests;
