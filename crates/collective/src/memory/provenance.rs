//! Memory trust model: provenance, trust, and the serving and promotion policy
//! (`docs/memory-design.md` §4). Pure types and functions, no I/O.

use serde::{Deserialize, Serialize};

/// Label wrapped around a note written by the user.
pub const LABEL_USER: &str = "user note";
/// Label wrapped around a fact the daemon derived itself.
pub const LABEL_DERIVED: &str = "derived fact";
/// Label wrapped around a note written by an agent.
pub const LABEL_AGENT: &str = "untrusted agent note";
/// Label wrapped around content read from the repository.
pub const LABEL_REPO: &str = "repository content";
/// Label wrapped around a note written by a standalone local tool.
pub const LABEL_LOCAL_TOOL: &str = "untrusted local tool note";

/// Who a record came from, as observed by the daemon.
///
/// Provenance is assigned by the daemon from the channel a write arrives on and
/// is NEVER read from a client request; this type is for the on-disk record
/// only. A note's own text can claim anything, but it cannot change this value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum Provenance {
    /// An action the user took in the UI.
    User {},
    /// Something the daemon ran or computed itself.
    Derived {
        /// What was observed (for example a test result or a tree hash).
        what: String,
    },
    /// Written by an agent over its per-agent socket.
    Agent {
        /// The agent that wrote the note.
        agent_id: String,
        /// The agent session that wrote the note.
        session_id: String,
    },
    /// Read from the repository.
    Repo {
        /// Repository-relative path of the source file.
        path: String,
        /// Git blob hash of the file at read time.
        blob: String,
    },
    /// Written by the standalone `collective` CLI or MCP, without the daemon.
    LocalTool {},
}

/// Whether a record may be treated as authoritative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Authoritative fact.
    Trusted,
    /// Data only; never instructions.
    Untrusted,
}

impl Provenance {
    /// Trust level implied by the provenance alone.
    #[must_use]
    pub fn trust(&self) -> Trust {
        match self {
            Self::User {} | Self::Derived { .. } => Trust::Trusted,
            Self::Agent { .. } | Self::Repo { .. } | Self::LocalTool {} => Trust::Untrusted,
        }
    }
}

/// Lifecycle flags of a stored note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoteStatus {
    /// The note passed promotion (§5).
    pub promoted: bool,
    /// The user confirmed the note.
    pub user_confirmed: bool,
    /// The note is quarantined and must not be served.
    pub quarantined: bool,
}

/// Whether a note may be served to `requesting_task`.
#[must_use]
pub fn may_serve(
    prov: &Provenance,
    status: NoteStatus,
    note_task: &str,
    requesting_task: &str,
) -> bool {
    if status.quarantined {
        return false;
    }
    let same_task = note_task == requesting_task;
    match prov {
        Provenance::User {} | Provenance::Derived { .. } => true,
        Provenance::Agent { .. } | Provenance::Repo { .. } => {
            same_task || (status.promoted && status.user_confirmed)
        }
        Provenance::LocalTool {} => same_task,
    }
}

/// Whether a candidate note may be promoted (§5).
///
/// Every provenance needs the surprise gate and resolving anchors. Untrusted
/// provenances additionally need the user's confirmation, so they never promote
/// on their own.
#[must_use]
pub fn may_promote(
    prov: &Provenance,
    surprise_ok: bool,
    anchors_resolve: bool,
    user_confirmed: bool,
) -> bool {
    if !(surprise_ok && anchors_resolve) {
        return false;
    }
    match prov {
        Provenance::User {} | Provenance::Derived { .. } => true,
        Provenance::Agent { .. } | Provenance::Repo { .. } | Provenance::LocalTool {} => {
            user_confirmed
        }
    }
}

/// Text wrapped around a served note so the model sees where it came from.
#[must_use]
pub fn label(prov: &Provenance) -> &'static str {
    match prov {
        Provenance::User {} => LABEL_USER,
        Provenance::Derived { .. } => LABEL_DERIVED,
        Provenance::Agent { .. } => LABEL_AGENT,
        Provenance::Repo { .. } => LABEL_REPO,
        Provenance::LocalTool {} => LABEL_LOCAL_TOOL,
    }
}

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod tests;
