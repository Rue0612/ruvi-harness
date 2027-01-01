use super::*;

/// Ten parts: `net_*` and `disk_*` use only their own kind.
fn parts() -> Parts {
    let mut parts = Parts::new();
    for kind in ["net", "disk"] {
        for name in ["a", "b", "c", "d", "e"] {
            let part = Part {
                files: vec![format!("src/{kind}/{name}.rs")],
                needs: [format!("{kind}{}", if name == "a" { "b" } else { "a" })].into(),
                ..Part::default()
            };
            parts.insert(format!("{kind}{name}"), part);
        }
    }
    parts
}

fn evidence(parts: &Parts) -> Evidence<'_> {
    let mut evidence = Evidence {
        files: files_of(parts.values()).collect(),
        ..Evidence::default()
    };
    for part in parts.values() {
        for need in &part.needs {
            let to = &parts[need].files[0];
            evidence.uses.insert((&part.files[0], to), 1);
        }
    }
    evidence
}

fn names<'a>(held: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    held.into_iter().map(str::to_owned).collect()
}

#[test]
fn parts_that_work_together_share_a_folder() {
    let parts = parts();
    let folders = suggest_folders(&parts, &evidence(&parts));
    assert_eq!(folders.keys().collect::<Vec<_>>(), ["disk", "net"]);
    assert_eq!(
        folders["net"],
        names(["neta", "netb", "netc", "netd", "nete"])
    );
    let held: usize = folders.values().map(BTreeSet::len).sum();
    assert_eq!(held, parts.len(), "each part once");
}

#[test]
fn a_part_is_in_the_folder_with_its_name() {
    let mut parts = parts();
    let mut net = parts.remove("neta").unwrap();
    net.files = vec!["src/disk/z.rs".to_owned()];
    parts.insert("net".to_owned(), net);
    for part in parts.values_mut() {
        part.needs.remove("neta");
    }
    let folders = suggest_folders(&parts, &evidence(&parts));
    assert!(folders["net"].contains("net"), "{folders:?}");
}

#[test]
fn few_parts_need_no_folder() {
    let mut parts = parts();
    parts.pop_last();
    for part in parts.values_mut() {
        part.needs.remove("nete");
    }
    assert_eq!(parts.len(), FEW_PARTS);
    assert_eq!(suggest_folders(&parts, &evidence(&parts)), Folders::new());
}

#[test]
fn a_new_part_goes_where_its_links_are_and_the_others_stay() {
    let mut parts = parts();
    let known: BTreeSet<String> = parts.keys().cloned().collect();
    // As the user keeps them, not as the code would say.
    let before = Folders::from([
        ("first".to_owned(), names(["neta", "diska", "gone"])),
        ("second".to_owned(), names(["netb", "diskb"])),
        ("empty".to_owned(), names(["gone too"])),
    ]);
    let linked = |needs: &str| Part {
        needs: names([needs]),
        ..Part::default()
    };
    parts.insert("new".to_owned(), linked("diskb"));
    parts.insert("other".to_owned(), linked("netc"));
    let now = follow_code(&before, &parts, &known);
    let expected = Folders::from([
        ("first".to_owned(), names(["neta", "diska"])),
        ("second".to_owned(), names(["netb", "diskb", "new"])),
    ]);
    assert_eq!(now, expected);
}
