use super::*;

fn part(titles: &[&str], more: usize, changed: &[(&str, &str)]) -> Part {
    let changed = changed
        .iter()
        .map(|(name, change)| json!({ "name": name, "change": change }));
    serde_json::from_value(json!({
        "name": "core", "about": "What it is for", "file": "src/core.rs", "place": null,
        "needs": [], "changed": changed.collect::<Vec<_>>(),
        "titles": titles, "moreTitles": more,
    }))
    .unwrap()
}

fn texts(part: &Part) -> Vec<String> {
    let rows = detail(part);
    let text = |row: &Value| {
        let of = |field: &str| row[field].as_str().unwrap().to_owned();
        format!("{}|{}", of("label"), of("text"))
    };
    rows.iter().map(text).collect()
}

#[test]
fn the_commits_say_what_changed_one_in_a_line() {
    let part = part(&["Add a list", "Fix a crash"], 4, &[("run", "changed")]);
    assert_eq!(
        texts(&part),
        [
            "|What it is for",
            "what changed|Add a list",
            "|Fix a crash",
            "|and 4 more"
        ]
    );
}

#[test]
fn functions_stand_for_a_change_with_no_commit_that_says_it() {
    let names = ["a::Store::new", "load", "b", "c", "d", "e"];
    let mut changed: Vec<_> = names.map(|name| (name, "added")).into();
    changed.push(("old", "removed"));
    assert_eq!(
        texts(&part(&[], 0, &changed)),
        [
            "|What it is for",
            "what changed|new: Store::new, load, b, c and 2 more",
            "|gone: old"
        ]
    );
}

#[test]
fn a_part_without_a_comment_says_its_file() {
    let mut part = part(&[], 0, &[]);
    part.about = None;
    assert_eq!(texts(&part), ["|src/core.rs"]);
}
