//! How a helper's skip answer becomes a skip cause.

use collective::cartography::wire::{SkipReason, SourcePosition};

use super::{SkipCause, skip_cause};

/// A parse error with a real place keeps it; the helper reads hostile
/// source, so a place on any other skip, or a place counted from 0, is
/// dropped and the plain reason is kept.
#[test]
fn only_a_real_parse_error_place_is_kept() {
    let at = SourcePosition { line: 2, column: 5 };
    assert_eq!(
        skip_cause(SkipReason::ParseError, Some(at)),
        SkipCause::ParseError(at)
    );
    assert_eq!(
        skip_cause(SkipReason::ParseError, None),
        SkipCause::Helper(SkipReason::ParseError)
    );
    assert_eq!(
        skip_cause(SkipReason::TooDeep, Some(at)),
        SkipCause::Helper(SkipReason::TooDeep)
    );
    for zero in [
        SourcePosition { line: 0, column: 5 },
        SourcePosition { line: 2, column: 0 },
    ] {
        assert_eq!(
            skip_cause(SkipReason::ParseError, Some(zero)),
            SkipCause::Helper(SkipReason::ParseError)
        );
    }
}
