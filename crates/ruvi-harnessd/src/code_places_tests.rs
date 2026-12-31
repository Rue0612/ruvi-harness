use collective::cartography::parts::Part;

use super::*;

fn held(folders: &[(&str, &[&str])]) -> Folders {
    let one = |(name, parts): &(&str, &[&str])| {
        let parts = parts.iter().map(|part| (*part).to_owned()).collect();
        ((*name).to_owned(), parts)
    };
    folders.iter().map(one).collect()
}

fn program(parts: &[(&str, &[&str])]) -> BTreeMap<String, Parts> {
    let part = |(name, needs): &(&str, &[&str])| {
        let needs = needs.iter().map(|need| (*need).to_owned()).collect();
        let part = Part {
            needs,
            ..Part::default()
        };
        ((*name).to_owned(), part)
    };
    BTreeMap::from([("app".to_owned(), parts.iter().map(part).collect())])
}

#[test]
fn places_stay_and_are_written_only_when_one_changes() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().join("code-map");
    let saved = SavedPlaces::new(SharedDir::new(&dir), "key");
    let before = saved.of(
        &program(&[("a", &["b"]), ("b", &[]), ("c", &["b"])]),
        |_| Folders::new(),
    );
    assert_eq!(before["app"].places.len(), 3);
    let file = dir.join("key.places.json");
    let written = || std::fs::metadata(&file).unwrap().modified().unwrap();
    let (first, text) = (written(), std::fs::read_to_string(&file).unwrap());
    assert!(!text.contains("needs"), "names and places only: {text}");

    // One more part, and its link, leaves the others where they are.
    let _ = saved.of(
        &program(&[("a", &["b"]), ("b", &[]), ("c", &["b"])]),
        |_| Folders::new(),
    );
    assert_eq!(written(), first);
    let more = [("a", &["b"][..]), ("b", &[]), ("c", &["b"]), ("d", &["c"])];
    let after = saved.of(&program(&more), |_| Folders::new());
    for (name, place) in &before["app"].places {
        assert_eq!(after["app"].places[name], *place);
    }

    std::fs::write(&file, "{ damaged").unwrap();
    assert_eq!(
        saved.of(&program(&more), |_| Folders::new())["app"]
            .places
            .len(),
        4
    );
}

#[test]
fn a_program_gets_its_folders_once() {
    let dir = tempfile::tempdir().unwrap();
    let saved = SavedPlaces::new(SharedDir::new(dir.path()), "key");
    let first = held(&[("one", &["a", "b"])]);
    let two = program(&[("a", &["b"]), ("b", &[])]);
    let kept = saved.of(&two, |_| first.clone());
    assert_eq!(kept["app"].folders, first);
    let more = program(&[("a", &["b"]), ("b", &[]), ("c", &["b"])]);
    let kept = saved.of(&more, |_| panic!("it has them"));
    assert_eq!(kept["app"].folders, held(&[("one", &["a", "b", "c"])]));
}

#[test]
fn folders_that_the_user_keeps_are_there_the_next_time() {
    let dir = tempfile::tempdir().unwrap();
    let saved = SavedPlaces::new(SharedDir::new(&dir.path().join("code-map")), "key");
    let code = program(&[("a", &[]), ("b", &[]), ("c", &["b"])]);
    let kept = held(&[("mine", &["a", "b", "gone"])]);
    assert!(
        !saved.keep_folders("app", kept.clone()).unwrap(),
        "no map yet"
    );
    let first = saved.of(&code, |_| held(&[("first", &["a", "c"])]));
    assert!(!saved.keep_folders("other", kept.clone()).unwrap());
    assert!(saved.keep_folders("app", kept).unwrap());
    let next = saved.of(&code, |_| panic!("the user's folders are not made anew"));
    assert_eq!(next["app"].folders, held(&[("mine", &["a", "b"])]));
    assert_eq!(next["app"].folders, saved.folders_of("app"));
    assert_eq!(
        next["app"].places, first["app"].places,
        "from above all stays"
    );
}

/// Two windows of Ruvi: one keeps folders while the other reads the code.
#[test]
fn folders_kept_meanwhile_stay() {
    let dir = tempfile::tempdir().unwrap();
    let saved = SavedPlaces::new(SharedDir::new(dir.path()), "key");
    let mut programs = program(&[("a", &[]), ("b", &[])]);
    let _ = saved.of(&programs, |_| Folders::new());
    let kept = held(&[("work", &["a", "b"])]);
    programs.insert("new".to_owned(), programs["app"].clone());
    let _ = saved.of(&programs, |_| {
        assert!(saved.keep_folders("app", kept.clone()).unwrap());
        Folders::new()
    });
    assert_eq!(saved.folders_of("app"), kept);
    // The next look has both.
    let both = saved.of(&programs, |_| Folders::new());
    assert_eq!(both["app"].folders, kept);
    assert!(both.contains_key("new"));
}
