//! Tests for reference and import validation.

use super::refs::{
    FileRefs, Import, MAX_IMPORTS_PER_FILE, MAX_PATH_SEGMENTS, MAX_REFS_PER_FILE, MAX_SCOPE_BYTES,
    MAX_SEGMENT_BYTES, RefKind, RefsError, SymbolRef, validate_refs,
};

fn reference(from: u32, path: &[&str]) -> SymbolRef {
    SymbolRef {
        from,
        kind: RefKind::Calls,
        path: path.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn import(scope: &str, alias: &str, path: &[&str]) -> Import {
    Import {
        scope: scope.to_owned(),
        alias: alias.to_owned(),
        path: path.iter().map(|s| (*s).to_owned()).collect(),
    }
}

#[test]
fn accepts_well_formed_lists() {
    let refs = FileRefs {
        refs: vec![reference(0, &["Vec", "new"]), reference(1, &["helper"])],
        imports: vec![
            import("", "Map", &["std", "collections", "HashMap"]),
            import("tests", "", &["super"]),
        ],
    };
    assert_eq!(validate_refs(&refs, 2), Ok(()));
    assert!(refs.imports[1].is_glob());
    assert!(!refs.imports[0].is_glob());
}

#[test]
fn refuses_a_reference_past_the_symbols() {
    let refs = FileRefs {
        refs: vec![reference(2, &["f"])],
        imports: vec![],
    };
    assert_eq!(validate_refs(&refs, 2), Err(RefsError::UnknownSymbol));
}

#[test]
fn refuses_bad_paths() {
    let long_segment = "x".repeat(MAX_SEGMENT_BYTES + 1);
    let too_many: Vec<&str> = vec!["a"; MAX_PATH_SEGMENTS + 1];
    for path in [vec![], vec![""], vec![long_segment.as_str()], too_many] {
        let refs = FileRefs {
            refs: vec![reference(0, &path)],
            imports: vec![],
        };
        assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadPath), "{path:?}");
        let refs = FileRefs {
            refs: vec![],
            imports: vec![import("", "a", &path)],
        };
        assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadPath), "{path:?}");
    }
    let refs = FileRefs {
        refs: vec![],
        imports: vec![import("", &long_segment, &["a"])],
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadPath));
}

#[test]
fn refuses_a_long_scope() {
    let refs = FileRefs {
        refs: vec![],
        imports: vec![import(&"m".repeat(MAX_SCOPE_BYTES + 1), "a", &["a"])],
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadScope));
}

#[test]
fn refuses_too_many() {
    let refs = FileRefs {
        refs: vec![reference(0, &["f"]); MAX_REFS_PER_FILE + 1],
        imports: vec![],
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::TooMany));
    let refs = FileRefs {
        refs: vec![],
        imports: vec![import("", "a", &["a"]); MAX_IMPORTS_PER_FILE + 1],
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::TooMany));
}
