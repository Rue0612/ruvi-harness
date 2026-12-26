//! Whether code keeps the contracts of a team's plan, as the parser helper
//! answers it (`ruvi-harness-indexer --contracts`, decision `0035`).
//!
//! The helper reads hostile source, so it never sends text: an answer is one
//! of the fixed [`CodeState`]s or [`BadSignature`]s, and a byte range that
//! [`validate`] checks against the text the daemon sent.

use serde::{Deserialize, Serialize};

use crate::plan::Contract;

/// What the helper gets in one frame, as JSON: one file, and the contracts
/// that are in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractsAsk {
    /// The file's text; empty for a file that does not exist.
    pub code: String,
    /// Its contracts.
    pub contracts: Vec<AskedContract>,
}

/// One contract, as the helper needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedContract {
    /// Its symbol in the file, such as `Store::save`.
    pub symbol: String,
    /// Its signature.
    pub signature: String,
}

impl AskedContract {
    /// What to ask about `contract`.
    #[must_use]
    pub fn new(contract: &Contract) -> Self {
        Self {
            symbol: contract.item.symbol().unwrap_or_default().to_owned(),
            signature: contract.signature.clone(),
        }
    }
}

/// The helper's answer: a finding for each contract, in the same order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractsResult {
    /// The findings.
    pub findings: Vec<Finding>,
}

/// What the helper says of one contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finding {
    /// The plan's signature can't be used.
    Bad(BadSignature),
    /// The signature is good.
    Good {
        /// Whether it is a function, which needs a body.
        function: bool,
        /// How the file's code compares with it.
        code: CodeState,
    },
}

/// Why a signature can't be a contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum BadSignature {
    /// Not the signature of a function, or a whole type or trait.
    #[error("must be the signature of one function, or one whole type or trait, in valid Rust")]
    NotRust,
    /// It names something else than the contract's symbol.
    #[error("must have the name of the contract's symbol")]
    OtherName,
    /// It has a function's body.
    #[error("must have no body: names and types only")]
    HasBody,
    /// A method of something else than a type without parameters.
    #[error("can be a method only of a type without parameters, outside any inline module")]
    Parent,
    /// It returns `impl Trait`, so an empty stub could not build.
    #[error("must not return `impl Trait`, since an empty function could not build")]
    ReturnsImpl,
}

/// How code compares with the signature of a contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeState {
    /// The parser refused the file.
    Unreadable,
    /// The file does not have it.
    Missing,
    /// The file has more than one.
    Twice,
    /// It has this signature and code of its own.
    Same,
    /// It has this signature, and its body is still the stub's.
    Empty,
    /// It has another signature.
    Different {
        /// Byte offset where it starts, after its comments and attributes.
        start: u32,
        /// Byte offset just past its end.
        end: u32,
    },
}

/// The findings of `result`, when they answer `ask` and every range fits the
/// text that was sent. Anything else is refused whole (fail closed).
#[must_use]
pub fn validate(result: ContractsResult, ask: &ContractsAsk) -> Option<Vec<Finding>> {
    let fits = |finding: &Finding| match finding {
        Finding::Good {
            code: CodeState::Different { start, end },
            ..
        } => usize::try_from(*start)
            .ok()
            .zip(usize::try_from(*end).ok())
            .and_then(|(start, end)| ask.code.get(start..end))
            .is_some_and(|code| !code.is_empty()),
        _ => true,
    };
    let whole = result.findings.len() == ask.contracts.len();
    (whole && result.findings.iter().all(fits)).then_some(result.findings)
}

#[cfg(test)]
#[path = "contracts_tests.rs"]
mod tests;
