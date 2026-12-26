use super::*;
use crate::plan::Item;

fn contract(item: &str, signature: &str) -> Contract {
    let item = Item::parse(item).unwrap();
    Contract {
        name: format!("the-{}", item.symbol().unwrap().replace("::", "-")),
        item,
        signature: signature.to_owned(),
    }
}

fn files(files: &[(&str, &str)]) -> Files {
    let own = |(path, text): &(&str, &str)| ((*path).to_owned(), (*text).to_owned());
    files.iter().map(own).collect()
}

/// A helper that says `state` of every contract.
fn says(state: CodeState) -> impl Fn(&ContractsAsk) -> Option<Vec<Finding>> {
    move |ask| {
        let finding = |c: &AskedContract| Finding::Good {
            function: c.signature.contains("fn "),
            code: state,
        };
        Some(ask.contracts.iter().map(finding).collect())
    }
}

#[test]
fn a_task_keeps_each_contract_once() {
    let mut plan = Plan::from_toml(Plan::EXAMPLE).unwrap();
    let sides_of = |plan: &Plan, at: usize| -> Vec<Side> {
        let sides = sides(plan, &plan.tasks[at]);
        sides.into_iter().map(|(side, _)| side).collect()
    };
    assert_eq!(sides_of(&plan, 0), [Side::Owner]);
    assert_eq!(sides_of(&plan, 1), [Side::User]);
    // It uses the contract, and now also changes its code.
    plan.tasks[1].after = vec!["save-tokens".to_owned()];
    let code = plan.tasks[0].owns[0].clone();
    plan.tasks[1].owns.push(code);
    assert_eq!(sides_of(&plan, 1), [Side::Owner]);
}

#[test]
fn a_new_file_gets_the_stubs_and_is_declared() {
    let one = contract(
        "a/src/chats/tokens.rs::Tokens",
        "pub struct Tokens { pub sent: u64 }",
    );
    let two = contract(
        "a/src/chats/tokens.rs::Tokens::add",
        "pub fn add(&mut self, sent: u64)",
    );
    let contracts = [&one, &two];
    let read = files_to_read(&contracts);
    let read: Vec<&str> = read.iter().map(String::as_str).collect();
    assert_eq!(
        read,
        [
            "a/src/chats.rs",
            "a/src/chats/mod.rs",
            "a/src/chats/tokens.rs"
        ]
    );
    let old = files(&[(
        "a/src/chats/mod.rs",
        "//! Chats.\n\nmod files;\n#[cfg(test)]\nmod zebra;\n\nfn a() {}\n",
    )]);
    let changed = with_stubs(&contracts, &old, says(CodeState::Missing)).unwrap();
    let new = files(&[
        (
            "a/src/chats/mod.rs",
            "//! Chats.\n\nmod files;\npub mod tokens;\n#[cfg(test)]\nmod zebra;\n\nfn a() {}\n",
        ),
        (
            "a/src/chats/tokens.rs",
            "pub struct Tokens { pub sent: u64 }\n\nimpl Tokens {\n    pub fn add(&mut self, \
             sent: u64) {\n        todo!()\n    }\n}\n",
        ),
    ]);
    assert_eq!(changed, new);
}

#[test]
fn only_what_differs_is_replaced() {
    let old = files(&[("src/a.rs", "/// Docs.\nfn a() { 1 }\nfn b() {}")]);
    let a = contract("src/a.rs::a", "fn a(b: u8)");
    let different = says(CodeState::Different { start: 10, end: 22 });
    let changed = with_stubs(&[&a], &old, different).unwrap();
    let text = "/// Docs.\nfn a(b: u8) {\n    todo!()\n}\nfn b() {}\n";
    assert_eq!(changed, files(&[("src/a.rs", text)]));
    for has in [CodeState::Same, CodeState::Empty] {
        let changed = with_stubs(&[&a], &old, says(has)).unwrap();
        assert_eq!(changed, Files::new());
    }
}

#[test]
fn a_plan_that_can_have_no_stubs_is_refused() {
    let a = contract("src/deep/a.rs::a", "fn a()");
    let none = Files::new();
    let error = |ask: &dyn Fn(&ContractsAsk) -> Option<Vec<Finding>>| {
        with_stubs(&[&a], &none, ask).unwrap_err()
    };
    let module = StubError::Module("src/deep/a.rs".to_owned());
    assert_eq!(error(&says(CodeState::Missing)), module);
    let file = StubError::File("the-a".to_owned(), "src/deep/a.rs".to_owned());
    assert_eq!(error(&says(CodeState::Twice)), file);
    assert_eq!(error(&says(CodeState::Unreadable)), file);
    assert_eq!(error(&|_| None), StubError::NoAnswer);
    let bad = BadSignature::HasBody;
    let signature = StubError::Signature("the-a".to_owned(), bad);
    assert_eq!(error(&|_| Some(vec![Finding::Bad(bad)])), signature);
}

#[test]
fn a_module_is_declared_once_by_the_file_above_it() {
    let parents = |path| Module::of(path).map(|m| (m.name, m.parents));
    let named = |name: &str, parents: [&str; 2]| {
        Some((name.to_owned(), parents.map(str::to_owned).to_vec()))
    };
    assert_eq!(parents("src/lib.rs"), None);
    assert_eq!(parents("a/src/main.rs"), None);
    let roots = ["a/src/lib.rs", "a/src/main.rs"];
    assert_eq!(parents("a/src/chats.rs"), named("chats", roots));
    assert_eq!(parents("a/src/chats/mod.rs"), named("chats", roots));

    assert_eq!(declare("mod b;\n", "b", false), None);
    assert_eq!(declare("pub(crate) mod b;", "b", false), None);
    let put = |code| declare(code, "b", false).unwrap();
    assert_eq!(put(""), "mod b;\n");
    assert_eq!(put("fn a() {}"), "fn a() {}\nmod b;\n");
    assert_eq!(put("mod c;\nmod a;\n"), "mod c;\nmod a;\nmod b;\n");
    let nested = "mod x {\n    mod b;\n}\n";
    assert_eq!(put(nested), format!("{nested}mod b;\n"), "only the top");
}

#[test]
fn each_side_hears_what_it_broke() {
    let a = contract("src/a.rs::a", "fn a(b: u8)");
    let told = |side, state| {
        let failure = broken(&[(side, &a)], &Files::new(), says(state)).unwrap();
        failure.map(|failure| failure.message)
    };
    let different = CodeState::Different { start: 0, end: 1 };
    assert_eq!(told(Side::Owner, CodeState::Same), None);
    assert_eq!(told(Side::User, CodeState::Same), None);
    assert_eq!(told(Side::User, CodeState::Empty), None);
    let empty = told(Side::Owner, CodeState::Empty).unwrap();
    assert!(empty.contains("no code yet"), "{empty}");
    assert_eq!(
        told(Side::Owner, different).unwrap(),
        "`src/a.rs::a` has another signature. Other agents use it, so it must be: fn a(b: u8)"
    );
    assert_eq!(
        told(Side::User, CodeState::Missing).unwrap(),
        "`src/a.rs::a` is gone. Another agent writes it, so put it back as: fn a(b: u8)"
    );
    let none = broken(&[(Side::Owner, &a)], &Files::new(), |_| None);
    assert_eq!(none, Err(StubError::NoAnswer));
}
