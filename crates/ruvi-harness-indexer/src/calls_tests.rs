//! Whose method a call is, from source code to the links of the graph
//! (`docs/cartography-design.md` §4, Whose method).

use collective::cartography::graph::{EdgeKind, SymbolGraph};
use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::FileSymbols;
use collective::cartography::wire::BlobResult;

use crate::index::index_blob;

const LIB: &str = "src/lib.rs";

/// Two types that both have `save` and `len`, and what leads to them.
const TYPES: &str = r#"
    pub struct Disk { size: u32 }
    impl Disk {
        pub fn open() -> Result<Self, Error> { Ok(Self { size: 0 }) }
        pub fn save(&self) {}
        pub fn len(&self) -> usize { 0 }
        pub fn twin(&self) -> Tape { Tape }
    }
    pub struct Tape;
    impl Tape {
        pub fn save(&self) {}
        pub fn len(&self) -> usize { 0 }
    }
    pub struct Shelf {
        disk: Disk,
        tapes: Vec<Tape>,
        by_name: HashMap<String, Arc<Mutex<Disk>>>,
    }
    pub enum Slot { Full(Tape), Named { disk: Disk }, Empty }
    pub type Shared = Arc<Disk>;
    pub static MAIN: Disk = Disk { size: 1 };
    pub fn find(name: &str) -> Option<Tape> { None }
"#;

fn graph(files: &[(&str, &str)]) -> SymbolGraph {
    let indexed: Vec<(FileSymbols, FileRefs)> = files
        .iter()
        .map(|(path, source)| match index_blob(source.as_bytes()) {
            BlobResult::Ok { symbols, refs } => {
                let symbols = FileSymbols::new((*path).to_owned(), symbols).expect("valid");
                (symbols, refs)
            }
            BlobResult::Skipped { reason, .. } => panic!("skipped: {reason:?}"),
        })
        .collect();
    let inputs: Vec<_> = indexed.iter().map(|(s, r)| (s, r)).collect();
    SymbolGraph::build(&inputs)
}

/// The methods that `from` calls. A guess ends with `?`.
fn methods(graph: &SymbolGraph, from: &str) -> Vec<String> {
    let from = graph.find(LIB, from)[0];
    let calls = graph.outgoing(from).filter(|e| e.kind == EdgeKind::Calls);
    let mut found: Vec<String> = calls
        .filter_map(|edge| {
            let (_, symbol) = graph.symbol(edge.to)?;
            let mark = if edge.ambiguous { "?" } else { "" };
            (symbol.qualname.contains("::")).then(|| format!("{}{mark}", symbol.qualname))
        })
        .collect();
    found.sort();
    found
}

/// The methods that `caller` calls, beside [`TYPES`].
fn calls(caller: &str) -> Vec<String> {
    let source = format!("use std::sync::{{Arc, Mutex}};\n{TYPES}\n{caller}");
    methods(&graph(&[(LIB, &source)]), "caller")
}

/// Asserts that each body calls just the methods beside it.
fn assert_calls(cases: &[(&str, &[&str])]) {
    for (caller, expected) in cases {
        assert_eq!(calls(caller), *expected, "{caller}");
    }
}

#[test]
fn the_type_of_a_value_says_whose_method_it_is() {
    assert_calls(&[
        ("fn caller(x: &Disk) { x.save(); }", &["Disk::save"]),
        ("fn caller(x: &mut Tape) { x.len(); }", &["Tape::len"]),
        ("fn caller(x: &Shelf) { x.disk.save(); }", &["Disk::save"]),
        (
            "fn caller(x: &Shelf) { x.tapes[0].save(); }",
            &["Tape::save"],
        ),
        (
            "fn caller() { let x: Tape = make(); x.save(); }",
            &["Tape::save"],
        ),
        (
            "fn caller() { let x = Disk { size: 2 }; x.save(); }",
            &["Disk::save"],
        ),
        ("fn caller() { MAIN.save(); }", &["Disk::save"]),
        (
            "fn caller((_, x): (Disk, Tape)) { x.save(); }",
            &["Tape::save"],
        ),
    ]);
}

#[test]
fn what_a_function_gives_says_it_too() {
    assert_calls(&[
        (
            "fn caller() { find(\"a\").unwrap().save(); }",
            &["Tape::save"],
        ),
        (
            "fn caller() -> Result<(), Error> { let x = Disk::open()?; x.save(); Ok(()) }",
            &["Disk::open", "Disk::save"],
        ),
        (
            "fn caller(x: &Disk) { x.twin().save(); }",
            &["Disk::twin", "Tape::save"],
        ),
    ]);
}

#[test]
fn patterns_and_loops_take_a_value_out() {
    assert_calls(&[
        (
            "fn caller(x: &Shelf) { for t in &x.tapes { t.save(); } }",
            &["Tape::save"],
        ),
        (
            "fn caller() { if let Some(t) = find(\"a\") { t.save(); } }",
            &["Tape::save"],
        ),
        (
            "fn caller(x: Slot) { match x { Slot::Full(y) => y.save(), _ => {} } }",
            &["Tape::save"],
        ),
        (
            "fn caller(x: Slot) { match x { Slot::Named { disk } => disk.save(), _ => {} } }",
            &["Disk::save"],
        ),
        (
            "fn caller(Shelf { disk, .. }: Shelf) { disk.save(); }",
            &["Disk::save"],
        ),
    ]);
}

#[test]
fn a_wrapper_lends_the_methods_of_what_it_holds() {
    assert_calls(&[
        ("fn caller(x: Arc<Disk>) { x.save(); }", &["Disk::save"]),
        ("fn caller(x: Shared) { x.save(); }", &["Disk::save"]),
        (
            "fn caller(x: &Mutex<Disk>) { x.lock().unwrap().save(); }",
            &["Disk::save"],
        ),
        // A `Vec` lends nothing: this `len` is its own.
        ("fn caller(x: &Shelf) { x.tapes.len(); }", &[]),
        ("fn caller(x: &str) { x.len(); }", &[]),
    ]);
}

#[test]
fn an_inner_name_hides_an_outer_one() {
    assert_calls(&[
        (
            "fn caller(x: Disk) { let x = Tape; x.save(); }",
            &["Tape::save"],
        ),
        (
            "fn caller(x: Disk) { { let x = Tape; x.len(); } x.save(); }",
            &["Disk::save", "Tape::len"],
        ),
        // What `y` is isn't written, so the name of the method is all there is.
        (
            "fn caller(x: Disk) { y.iter().for_each(|x| x.save()); }",
            &["Disk::save?", "Tape::save?"],
        ),
    ]);
}

#[test]
fn a_value_the_code_says_nothing_of_is_a_guess() {
    assert_calls(&[
        (
            "fn caller() { elsewhere::make().save(); }",
            &["Disk::save?", "Tape::save?"],
        ),
        ("fn caller() { elsewhere::make().twin(); }", &["Disk::twin"]),
    ]);
}

#[test]
fn a_trait_has_its_own_method_and_perhaps_the_one_of_each_type() {
    let source = r"
        pub trait Store { fn put(&self); fn all(&self) { self.put(); } }
        pub struct Disk;
        impl Store for Disk { fn put(&self) {} }
        pub struct Tape;
        impl Store for Tape { fn put(&self) {} }
        fn held(x: &dyn Store) { x.put(); }
        fn given<S: Store>(x: S) { x.put(); }
        fn one(x: &Disk) { x.put(); }
        fn from_trait(x: &Disk) { x.all(); }
    ";
    let graph = graph(&[(LIB, source)]);
    let any = [
        "<Disk as Store>::put?",
        "<Tape as Store>::put?",
        "Store::put",
    ];
    assert_eq!(methods(&graph, "held"), any);
    assert_eq!(methods(&graph, "given"), any);
    assert_eq!(methods(&graph, "one"), ["<Disk as Store>::put"]);
    assert_eq!(methods(&graph, "from_trait"), ["Store::all"]);
}

#[test]
fn a_type_that_lends_another_keeps_the_link_by_name() {
    // `Guard` has no `save` of its own, but `Deref` may give it one.
    let source = r"
        pub struct Disk;
        impl Disk { pub fn save(&self) {} }
        pub struct Guard(Disk);
        impl Deref for Guard { type Target = Disk; fn deref(&self) -> &Disk { &self.0 } }
        fn caller(x: &Guard) { x.save(); }
    ";
    assert_eq!(methods(&graph(&[(LIB, source)]), "caller"), ["Disk::save"]);
}

#[test]
fn a_path_from_super_and_a_type_of_the_tests_dont_mix() {
    // `Disk` of `tests/` can't be named by the crate, so it is no candidate,
    // and `super::Disk` is the one of the parent module.
    let files = [
        (
            LIB,
            "mod inner { use super::Disk; fn caller(x: &Disk) { x.save(); } }
             pub struct Disk; impl Disk { pub fn save(&self) {} }",
        ),
        (
            "tests/disk.rs",
            "struct Disk; impl Disk { fn save(&self) {} }",
        ),
    ];
    assert_eq!(methods(&graph(&files), "inner::caller"), ["Disk::save"]);
}
