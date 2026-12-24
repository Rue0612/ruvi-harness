use collective::cartography::stubs::{FnStubs, Stub};

use crate::stubs::stubs_of;

fn found(source: &str) -> Vec<FnStubs> {
    stubs_of(source.as_bytes()).functions
}

fn body<'a>(source: &'a str, function: &FnStubs) -> &'a str {
    &source[function.start as usize..function.end as usize]
}

#[test]
fn each_return_type_gets_bodies_that_can_build() {
    let source = "
        fn unit() { work(); }
        fn flag() -> bool { check() }
        fn count() -> usize { self.len() }
        fn save() -> Result<()> { write() }
        fn load() -> Result<Store, Error> { read() }
        fn find() -> Option<u8> { search() }
        fn name() -> &'static str { \"x\" }
        fn store() -> Store { build() }
        fn borrow(&self) -> &Store { &self.0 }
        fn lazy() -> impl Iterator { work() }
    ";

    let stubs: Vec<(String, Vec<Stub>)> = found(source)
        .into_iter()
        .map(|f| (f.qualname, f.stubs))
        .collect();

    let expected: [(&str, &[Stub]); 8] = [
        ("unit", &[Stub::Unit]),
        ("flag", &[Stub::True, Stub::False]),
        ("count", &[Stub::Zero, Stub::One]),
        ("save", &[Stub::OkUnit]),
        ("load", &[Stub::OkDefault]),
        ("find", &[Stub::NoneValue]),
        ("name", &[Stub::EmptyStr]),
        ("store", &[Stub::Default]),
    ];
    assert_eq!(
        stubs,
        expected.map(|(name, stubs)| (name.to_owned(), stubs.to_vec()))
    );
}

#[test]
fn a_body_that_already_is_the_stub_is_not_tried() {
    let source = "fn a() -> bool { true } fn b() {} fn c() -> Option<u8> { None }";

    let stubs: Vec<(String, Vec<Stub>)> = found(source)
        .into_iter()
        .map(|f| (f.qualname, f.stubs))
        .collect();

    assert_eq!(stubs, [("a".to_owned(), vec![Stub::False])]);
}

#[test]
fn methods_are_named_as_their_symbols_and_ranges_count_bytes() {
    let source = "\u{feff}// é\nmod m {\n    impl Store {\n        fn ok(&self) -> bool { \"é\".is_empty() }\n    }\n    trait T { fn t() -> bool; fn d() { go() } }\n}\n";

    let functions = found(source);

    let names: Vec<&str> = functions.iter().map(|f| f.qualname.as_str()).collect();
    assert_eq!(names, ["m::Store::ok", "m::T::d"]);
    assert_eq!(body(source, &functions[0]), "{ \"é\".is_empty() }");
    assert_eq!(body(source, &functions[1]), "{ go() }");
}

#[test]
fn a_file_that_does_not_parse_or_has_a_shebang_yields_nothing() {
    assert_eq!(found("fn a( {"), []);
    assert_eq!(found("#!/usr/bin/env run\nfn a() { b() }"), []);
}
