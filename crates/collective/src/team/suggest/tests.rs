use super::paths::paths;
use super::{Evidence, MIN_MODULES, Suggestion, suggest};
use crate::plan::Item;
use crate::team::areas::{Areas, MAX_AREAS, MAX_PATHS, WantedArea};
use std::collections::BTreeSet;

fn items(paths: &[&str]) -> Vec<Item> {
    paths.iter().map(|p| Item::parse(p).unwrap()).collect()
}

/// Commits that change the pair in [`history`].
const COMMITS: usize = 10;

fn found<'a>(
    files: &[&'a str],
    uses: &[(&'a str, &'a str)],
    history: &[Vec<String>],
) -> Suggestion {
    suggest(&Evidence {
        files: files.to_vec(),
        uses: uses.iter().map(|&pair| (pair, 1)).collect(),
        history,
    })
}

/// Each area as `name: path path`.
fn lines(suggestion: &Suggestion) -> Vec<String> {
    let areas = suggestion.areas.iter();
    areas
        .map(|area| {
            let paths: Vec<String> = area.paths.iter().map(ToString::to_string).collect();
            format!("{}: {}", area.name, paths.join(" "))
        })
        .collect()
}

fn history(commit: &[&str]) -> Vec<Vec<String>> {
    vec![commit.iter().map(|&path| path.to_owned()).collect(); COMMITS]
}

const FLAT: [&str; 8] = [
    "src/chat.rs",
    "src/chat_input.rs",
    "src/chat_input_tests.rs",
    "src/chat_list.rs",
    "src/git.rs",
    "src/git_reader.rs",
    "src/git_signs.rs",
    "tests/end_to_end.rs",
];

#[test]
fn each_directory_with_its_own_code_is_an_area() {
    let files = [
        "Cargo.toml",
        "crates/chat/src/input.rs",
        "crates/chat/src/lib.rs",
        "crates/chat/src/list.rs",
        "crates/chat/tests/keys.rs",
        "crates/git_reader/src/lib.rs",
        "crates/git_reader/src/pool.rs",
        "crates/git_reader/src/shim.rs",
        "crates/git_reader/src/version.rs",
    ];
    let suggestion = found(&files, &[], &[]);
    assert_eq!(
        lines(&suggestion),
        ["Git reader: crates/git_reader", "Chat: crates/chat"]
    );
}

#[test]
fn near_names_split_a_flat_directory() {
    let suggestion = found(&FLAT, &[], &[]);
    assert_eq!(
        lines(&suggestion),
        [
            "Chat: src",
            "Git: src/git.rs src/git_reader.rs src/git_signs.rs"
        ]
    );
}

/// What ties the files of [`FLAT`] by itself.
const TIES: [(&str, &str); 4] = [
    ("src/chat.rs", "src/chat_input.rs"),
    ("src/chat.rs", "src/chat_list.rs"),
    ("src/git_reader.rs", "src/git.rs"),
    ("src/git_signs.rs", "src/git.rs"),
];
/// A file whose name says nothing.
const NEW: &str = "src/zebra.rs";

/// The area of [`NEW`] when it uses `needs`, or changes with `changed`.
fn area_of_new(needs: Option<&str>, changed: Option<&str>) -> String {
    let files = [&FLAT[..], &[NEW]].concat();
    let uses: Vec<_> = TIES.into_iter().chain(needs.map(|to| (NEW, to))).collect();
    let commits = TIES.into_iter().chain(changed.map(|with| (NEW, with)));
    let history: Vec<Vec<String>> = commits
        .map(|(a, b)| vec![a.to_owned(), b.to_owned()])
        .collect();
    let wanted = found(&files, &uses, &history).areas.into_iter();
    let wanted = wanted.map(|area| WantedArea {
        id: None,
        name: area.name,
        paths: area.paths,
        with: None,
    });
    let areas = Areas::default().changed(wanted.collect(), &BTreeSet::new(), BTreeSet::new());
    areas.unwrap().of(NEW).unwrap().name.clone()
}

#[test]
fn a_file_goes_where_its_uses_and_its_changes_are() {
    assert_eq!(area_of_new(Some("src/git.rs"), None), "Git");
    assert_eq!(area_of_new(Some("src/chat.rs"), None), "Chat");
    assert_eq!(area_of_new(None, Some("src/git.rs")), "Git");
    assert_eq!(area_of_new(None, Some("src/chat.rs")), "Chat");
}

#[test]
fn a_file_that_every_commit_changes_ties_nothing() {
    let suggestion = found(
        &FLAT,
        &[("src/git.rs", "src/chat.rs")],
        &history(&["src/chat_input.rs"]),
    );
    let busy: Vec<&str> = suggestion.busy.iter().map(Item::path).collect();
    assert_eq!(busy, ["src/chat_input.rs", "src/chat_input_tests.rs"]);
}

#[test]
fn a_sweep_over_the_project_says_nothing() {
    let files: Vec<String> = (0..20)
        .flat_map(|n| [format!("crates/a/m{n}.rs"), format!("crates/b/m{n}.rs")])
        .collect();
    let paths: Vec<&str> = files.iter().map(String::as_str).collect();
    let suggestion = found(&paths, &[], &history(&paths));
    assert_eq!(lines(&suggestion), ["A: crates/a", "B: crates/b"]);
    assert_eq!(suggestion.busy, []);
}

#[test]
fn an_area_whose_files_share_no_word_gets_a_number() {
    let files = ["src/apple.rs", "src/lemon.rs", "src/pear.rs"];
    assert_eq!(lines(&found(&files, &[], &[])), ["Team 1: src"]);
}

#[test]
fn nothing_to_group_suggests_nothing() {
    assert_eq!(found(&[], &[], &[]), Suggestion::default());
    let few = ["src/a.rs", "src/b.rs", "README.md", "docs/c.md"];
    assert!(few.len() > MIN_MODULES);
    assert_eq!(found(&few, &[], &[]), Suggestion::default());
}

#[test]
fn paths_that_a_plan_would_refuse_stay_out() {
    let mut files = FLAT.to_vec();
    files.extend(["src/chat\u{202e}.rs", "src/chat `x`.rs", "../chat.rs"]);
    assert_eq!(found(&files, &[], &[]), found(&FLAT, &[], &[]));
}

#[test]
fn the_user_can_take_any_suggestion_as_it_is() {
    // Many directories, and one flat directory that several areas share.
    let mut files = Vec::new();
    for dir in 0..MAX_AREAS + 5 {
        files.extend((0..MIN_MODULES).map(|n| format!("crates/d{dir}/{n}.rs")));
    }
    for n in 0..MAX_PATHS + 5 {
        files.extend(["w", "x", "y"].map(|word| format!("flat/{word}_{n}.rs")));
    }
    let paths: Vec<&str> = files.iter().map(String::as_str).collect();
    let suggestion = found(&paths, &[], &[]);
    assert!(suggestion.areas.len() > MAX_AREAS / 2);
    let wanted: Vec<WantedArea> =
        serde_json::from_value(serde_json::json!(suggestion.areas)).unwrap();
    let taken = Areas::default().changed(wanted, &BTreeSet::new(), BTreeSet::new());
    assert_eq!(taken.unwrap().list().len(), suggestion.areas.len());
}

#[test]
fn a_directory_is_taken_only_when_it_saves_paths() {
    let first = items(&["a/b/1.rs", "a/b/2.rs", "a/b/3.rs"]);
    let second = items(&["a/b/4.rs", "a/5.rs", "a/6.rs", "a/7.rs", "a/8.rs"]);
    let nobody = items(&["9.rs"]);
    let mut owned: Vec<_> = first.iter().map(|file| (file, Some(0))).collect();
    owned.extend(second.iter().map(|file| (file, Some(1))));
    owned.extend(nobody.iter().map(|file| (file, None)));
    let expected = [items(&["a/b"]), items(&["a", "a/b/4.rs"])];
    assert_eq!(paths(&owned, 2), expected);
}

#[test]
fn the_tests_of_a_crate_that_two_areas_share_go_with_the_larger() {
    let chat = items(&["c/a/src/chat/1.rs", "c/a/src/chat/2.rs", "c/b/src/3.rs"]);
    let git = items(&["c/a/src/git/4.rs"]);
    let tests = items(&["c/a/tests/5.rs"]);
    let mut owned: Vec<_> = chat.iter().map(|file| (file, Some(0))).collect();
    owned.push((&git[0], Some(1)));
    owned.push((&tests[0], None));
    let expected = [items(&["c"]), items(&["c/a/src/git"])];
    assert_eq!(paths(&owned, 2), expected);
    owned.retain(|(file, _)| file.path().starts_with("c/a/"));
    assert_eq!(paths(&owned, 2)[0], items(&["c"]));
}
