//! Tests for reference and import validation.

use super::refs::{
    FileRefs, Import, MAX_IMPORTS_PER_FILE, MAX_PATH_SEGMENTS, MAX_REFS_PER_FILE, MAX_SCOPE_BYTES,
    MAX_SEGMENT_BYTES, RefKind, RefsError, SymbolRef, validate_refs,
};
use super::written::{
    MAX_STEPS, MAX_TYPE_ARGS, MAX_TYPE_DEPTH, MAX_WRITTEN_PER_FILE, Receiver, Start, Step, Written,
    WrittenType,
};

fn reference(from: u32, path: &[&str]) -> SymbolRef {
    SymbolRef {
        from,
        kind: RefKind::Calls,
        path: path.iter().map(|s| (*s).to_owned()).collect(),
        on: None,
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
        written: Vec::new(),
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
        written: Vec::new(),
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
            written: Vec::new(),
        };
        assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadPath), "{path:?}");
        let refs = FileRefs {
            refs: vec![],
            imports: vec![import("", "a", &path)],
            written: Vec::new(),
        };
        assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadPath), "{path:?}");
    }
    let refs = FileRefs {
        refs: vec![],
        imports: vec![import("", &long_segment, &["a"])],
        written: Vec::new(),
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadPath));
}

#[test]
fn refuses_a_long_scope() {
    let refs = FileRefs {
        refs: vec![],
        imports: vec![import(&"m".repeat(MAX_SCOPE_BYTES + 1), "a", &["a"])],
        written: Vec::new(),
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadScope));
}

#[test]
fn refuses_too_many() {
    let refs = FileRefs {
        refs: vec![reference(0, &["f"]); MAX_REFS_PER_FILE + 1],
        imports: vec![],
        written: Vec::new(),
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::TooMany));
    let refs = FileRefs {
        refs: vec![],
        imports: vec![import("", "a", &["a"]); MAX_IMPORTS_PER_FILE + 1],
        written: Vec::new(),
    };
    assert_eq!(validate_refs(&refs, 1), Err(RefsError::TooMany));
}

/// `Vec<Vec<…>>`, with `levels` levels of arguments.
fn nested(levels: usize) -> WrittenType {
    let path = vec!["Vec".to_owned()];
    let args = levels.checked_sub(1).map(nested).into_iter().collect();
    WrittenType { path, args }
}

fn written(of: u32, field: &str, ty: WrittenType) -> FileRefs {
    let field = field.to_owned();
    FileRefs {
        written: vec![Written { of, field, ty }],
        ..FileRefs::default()
    }
}

fn called_on(on: Receiver) -> FileRefs {
    FileRefs {
        refs: vec![SymbolRef {
            on: Some(on),
            ..reference(0, &["save"])
        }],
        ..FileRefs::default()
    }
}

#[test]
fn a_written_type_keeps_to_the_limits() {
    let ok = written(0, "store", nested(MAX_TYPE_DEPTH));
    assert_eq!(validate_refs(&ok, 1), Ok(()));
    let of_nothing = written(1, "", nested(0));
    assert_eq!(validate_refs(&of_nothing, 1), Err(RefsError::UnknownSymbol));

    let wide = WrittenType {
        args: vec![nested(0); MAX_TYPE_ARGS + 1],
        ..nested(0)
    };
    let unnamed = WrittenType {
        path: vec![String::new()],
        args: Vec::new(),
    };
    let long_field = "x".repeat(MAX_SEGMENT_BYTES + 1);
    for refs in [
        written(0, "", nested(MAX_TYPE_DEPTH + 1)),
        written(0, "", wide),
        written(0, "", unnamed),
        written(0, &long_field, nested(0)),
    ] {
        assert_eq!(validate_refs(&refs, 1), Err(RefsError::BadType));
    }

    let mut many = written(0, "", nested(0));
    many.written = vec![many.written[0].clone(); MAX_WRITTEN_PER_FILE + 1];
    assert!(validate_refs(&many, 1).is_err());
}

#[test]
fn what_a_method_is_called_on_keeps_to_the_limits() {
    let steps = |count| Receiver {
        start: Some(Start::Type(nested(0))),
        steps: vec![Step::Inner; count],
    };
    assert_eq!(validate_refs(&called_on(steps(MAX_STEPS)), 1), Ok(()));
    let from = |start| Receiver {
        start: Some(start),
        steps: Vec::new(),
    };
    for on in [
        steps(MAX_STEPS + 1),
        from(Start::Type(nested(MAX_TYPE_DEPTH + 1))),
        from(Start::Item(vec!["a".to_owned(); MAX_PATH_SEGMENTS + 1])),
        Receiver {
            start: None,
            steps: vec![Step::Field(String::new())],
        },
    ] {
        assert_eq!(validate_refs(&called_on(on), 1), Err(RefsError::BadType));
    }
}
