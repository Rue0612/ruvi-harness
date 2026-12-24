use super::*;

fn entry(start: u32, end: u32) -> FnStubs {
    FnStubs {
        qualname: "f".to_owned(),
        kind: SymbolKind::Fn,
        start,
        end,
        stubs: vec![Stub::True],
    }
}

#[test]
fn only_a_braced_range_of_a_function_inside_the_blob_is_kept() {
    let blob = "fn f() -> bool { x }";
    let good = entry(15, 20);
    let outside = entry(15, 200);
    let not_a_body = entry(0, 6);
    let reversed = entry(20, 15);
    let kind = FnStubs {
        kind: SymbolKind::Struct,
        ..entry(15, 20)
    };
    let no_stubs = FnStubs {
        stubs: Vec::new(),
        ..entry(15, 20)
    };
    let result = StubsResult {
        functions: vec![outside, good.clone(), not_a_body, reversed, kind, no_stubs],
    };

    assert_eq!(validate_stubs(result, blob), [good]);
}

#[test]
fn a_body_answers_with_its_expression_and_allows_unused() {
    assert_eq!(Stub::OkUnit.body(), "{\n#![allow(unused)]\nOk(())\n}");
}
