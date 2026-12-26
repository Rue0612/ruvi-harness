use collective::cartography::contracts::{
    AskedContract, BadSignature, CodeState, ContractsAsk, Finding,
};
use collective::cartography::wire;

use crate::contracts::contracts_of;

fn find(code: &str, symbol: &str, signature: &str) -> Finding {
    let ask = ContractsAsk {
        code: code.to_owned(),
        contracts: vec![AskedContract {
            symbol: symbol.to_owned(),
            signature: signature.to_owned(),
        }],
    };
    let findings = contracts_of(&wire::encode_json(&ask).unwrap()).findings;
    let [finding] = findings.as_slice() else {
        panic!("{findings:?}");
    };
    *finding
}

fn state(code: &str, symbol: &str, signature: &str) -> CodeState {
    match find(code, symbol, signature) {
        Finding::Good { code, .. } => code,
        bad @ Finding::Bad(_) => panic!("{bad:?}"),
    }
}

/// The part of `code` that has another signature.
fn differs<'a>(code: &'a str, symbol: &str, signature: &str) -> &'a str {
    match state(code, symbol, signature) {
        CodeState::Different { start, end } => &code[start as usize..end as usize],
        other => panic!("{other:?}"),
    }
}

fn bad(symbol: &str, signature: &str) -> BadSignature {
    match find("", symbol, signature) {
        Finding::Bad(why) => why,
        good @ Finding::Good { .. } => panic!("{good:?}"),
    }
}

#[test]
fn only_names_and_types_count() {
    let signature = "pub fn load(path: &std::path::Path, retries: u32) -> std::io::Result<Vec<u8>>";
    let code = "
        use std::{io, path::Path};
        /// Reads it.
        #[must_use]
        pub fn load(
            from: &Path,
            mut _tries: u32,
        ) -> io::Result<Vec<u8>> { std::fs::read(from) }
    ";
    assert_eq!(state(code, "load", signature), CodeState::Same);

    let signature = "pub struct ChatTokens { pub input: u64, pub output: u64 }";
    let code = "
        /// Tokens.
        #[derive(Clone, Debug)]
        pub struct ChatTokens {
            /// Read.
            pub input: u64,
            #[serde(default)]
            pub output: u64,
        }
    ";
    assert_eq!(state(code, "ChatTokens", signature), CodeState::Same);

    let signature = "pub trait Store { fn save(&self, text: &str) -> bool; }";
    let code = "pub trait Store { fn save(&self, t: &str) -> bool { t.is_empty() } }";
    assert_eq!(state(code, "Store", signature), CodeState::Same);
}

#[test]
fn another_signature_is_found_without_its_attributes() {
    let code = "/// Docs é.\n#[inline]\npub fn answer(of: u8) -> u64 { 1 }\n";
    for signature in [
        "pub fn answer(of: u8) -> u32",
        "pub fn answer(of: u8, to: u8) -> u64",
        "fn answer(of: u8) -> u64",
        "pub async fn answer(of: u8) -> u64",
        "pub fn answer(of: &u8) -> u64",
    ] {
        let found = differs(code, "answer", signature);
        assert_eq!(found, "pub fn answer(of: u8) -> u64 { 1 }", "{signature}");
    }
    let code = "#[derive(Clone)]\nstruct A { b: u8, c: u8 }";
    let found = differs(code, "A", "struct A { b: u8 }");
    assert_eq!(found, "struct A { b: u8, c: u8 }");
    let found = differs("\u{feff}fn a() {}", "a", "fn a(b: u8)");
    assert_eq!(found, "fn a() {}", "offsets count the byte order mark");
}

#[test]
fn a_method_is_one_of_its_type() {
    let signature = "pub fn save(&mut self, text: &str)";
    let code = "
        impl Other { pub fn save(&mut self, text: &str) {} }
        impl Backup for Store { fn save(&mut self, text: &str) {} }
        impl Store { pub fn load(&self) {} }
    ";
    assert_eq!(state(code, "Store::save", signature), CodeState::Missing);
    let code = "impl Store { pub fn save(&mut self, text: &str) { drop(text) } }";
    assert_eq!(state(code, "Store::save", signature), CodeState::Same);
    let found = differs(code, "Store::save", "pub fn save(&self, text: &str)");
    assert!(found.starts_with("pub fn save") && found.ends_with("drop(text) }"));
}

#[test]
fn the_state_of_the_code_is_told() {
    let signature = "fn run()";
    assert_eq!(state("", "run", signature), CodeState::Missing);
    assert_eq!(state("fn run() {", "run", signature), CodeState::Unreadable);
    assert_eq!(state("#!/bin/x\n", "run", signature), CodeState::Unreadable);
    let twice = "#[cfg(unix)] fn run() {}\n#[cfg(windows)] fn run() {}";
    assert_eq!(state(twice, "run", signature), CodeState::Twice);
    for stub in ["todo!()", "todo!();", "todo!(\"later\")"] {
        let code = format!("fn run() {{ {stub} }}");
        assert_eq!(state(&code, "run", signature), CodeState::Empty, "{stub}");
    }
    let started = "fn run() { let a = 1; todo!() }";
    assert_eq!(state(started, "run", signature), CodeState::Same);
}

#[test]
fn a_signature_that_cannot_be_a_stub_is_refused() {
    use BadSignature::{HasBody, NotRust, OtherName, Parent, ReturnsImpl};
    for (symbol, signature, why) in [
        ("run", "run the thing", NotRust),
        ("run", "fn run() {} fn other()", NotRust),
        ("run", "const run: u8 = 1;", NotRust),
        ("run", "fn run(a: \u{200b}u8)", NotRust),
        ("run", "fn walk()", OtherName),
        ("run", "fn run() { steal() }", HasBody),
        ("Run", "trait Run { fn a() { steal() } }", HasBody),
        ("run", "fn run(&self)", Parent),
        ("Vec<u8>::run", "fn run(&self)", Parent),
        ("<A as B>::run", "fn run(&self)", Parent),
        ("a::Run", "struct Run;", Parent),
        ("run", "fn run() -> impl Iterator<Item = u8>", ReturnsImpl),
        ("run", "fn run() -> Option<impl Fn()>", ReturnsImpl),
    ] {
        assert_eq!(bad(symbol, signature), why, "{signature}");
    }
    let deep = format!("fn run(a: {}u8{})", "(".repeat(1000), ")".repeat(1000));
    assert_eq!(bad("run", &deep), NotRust);
}

#[test]
fn a_frame_that_is_no_question_gets_no_findings() {
    assert_eq!(contracts_of(b"").findings, []);
    assert_eq!(contracts_of(b"fn run() {}").findings, []);
}
