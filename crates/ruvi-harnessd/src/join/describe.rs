//! Hold reasons in words, for the user.

use super::{HoldReason, SymbolHoldReason};

/// Why a file was held, as the review and its map say it.
pub(crate) fn describe_hold_reason(reason: &HoldReason) -> String {
    match reason {
        HoldReason::BothAdded => "added on both sides".to_owned(),
        HoldReason::DeleteModifyConflict => {
            "deleted on one side and changed on the other".to_owned()
        }
        HoldReason::Binary => "binary".to_owned(),
        HoldReason::TooLarge => "too large to join".to_owned(),
        HoldReason::LineConflict => "line conflict on both sides".to_owned(),
        HoldReason::SymbolCheck(SymbolHoldReason::ParseFailed { side }) => {
            format!("symbol check could not parse {side}")
        }
        HoldReason::SymbolCheck(SymbolHoldReason::AmbiguousSymbol {
            side,
            qualname,
            kind,
        }) => {
            format!("ambiguous symbol {kind} {qualname} in {side}")
        }
        HoldReason::SymbolCheck(SymbolHoldReason::HashMismatch { qualname, kind }) => {
            format!("symbol check mismatch on {kind} {qualname}")
        }
        HoldReason::SymbolCheck(SymbolHoldReason::DeleteModifyConflict { qualname, kind }) => {
            format!("symbol {kind} {qualname} deleted on one side and changed on the other")
        }
    }
}
