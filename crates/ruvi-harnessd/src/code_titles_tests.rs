use collective::cartography::parts::Part;

use super::*;

fn commit(title: &str, paths: &[&str]) -> TitledCommit {
    TitledCommit {
        title: title.to_owned(),
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
    }
}

#[test]
fn a_part_gets_the_titles_that_are_most_about_it() {
    let part = |file: &str| Part {
        files: vec![file.to_owned()],
        ..Part::default()
    };
    let parts = ["a", "b"].map(|name| (name.to_owned(), part(&format!("src/{name}.rs"))));
    let programs = BTreeMap::from([(String::new(), Parts::from(parts))]);
    let commits = [
        commit("Move everything", &["src/a.rs", "src/b.rs"]),
        commit("fix(ui): keep the cursor", &["src/a.rs", "README.md"]),
        commit("docs: say more", &["src/a.rs"]),
        commit("Read a: list", &["src/a.rs"]),
        commit("One more", &["src/a.rs"]),
        commit("Checkpoint", &["src/a.rs"]),
        commit("Elsewhere", &["other.rs"]),
    ];
    let titles = by_part(&commits, "Checkpoint", &programs);
    let of = |name| titles.get(&("", name)).cloned().unwrap_or_default();
    assert_eq!(of("a").first, ["Keep the cursor", "Read a: list"]);
    assert_eq!((of("a").more, of("b").more), (2, 0));
    assert_eq!(of("b").first, ["Move everything"]);
}

/// It comes from the repository, so nothing in it may hide.
#[test]
fn a_title_shows_what_it_hides() {
    assert_eq!(sentence("fix: a\u{202e}b").as_deref(), Some("A\\u202eb"));
    assert_eq!(sentence("  "), None);
}
