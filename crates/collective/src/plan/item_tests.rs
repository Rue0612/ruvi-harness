use super::{Item, ItemError};

fn item(text: &str) -> Item {
    Item::parse(text).unwrap()
}

#[test]
fn a_place_is_a_file_or_a_symbol_in_it() {
    let file = item("crates/a/src/lib.rs");
    assert_eq!((file.path(), file.symbol()), ("crates/a/src/lib.rs", None));
    let method = item("src/a.rs::<Disk<T> as Store>::save");
    assert_eq!(method.path(), "src/a.rs");
    assert_eq!(method.symbol(), Some("<Disk<T> as Store>::save"));
    assert_eq!(method.to_string(), "src/a.rs::<Disk<T> as Store>::save");
}

#[test]
fn a_place_has_one_spelling_and_stays_in_the_project() {
    for bad in [
        "",
        "/etc/passwd",
        "../a.rs",
        "src/../a.rs",
        "./src/a.rs",
        "src//a.rs",
        "src/",
        "src\\a.rs",
        "src/a\u{200b}.rs",
        "src/\u{430}.rs",
        "src/a b.rs",
    ] {
        assert_eq!(Item::parse(bad), Err(ItemError::Path), "{bad:?}");
    }
    for bad in [
        "src/a.rs::",
        "src/a.rs::A::",
        "src/a.rs:: A",
        "src/a.rs::A\u{200b}",
    ] {
        assert_eq!(Item::parse(bad), Err(ItemError::Symbol), "{bad:?}");
    }
    assert_eq!(Item::parse("README.md::Title"), Err(ItemError::NotRust));
    assert_eq!(Item::parse(&"a".repeat(999)), Err(ItemError::TooLong));
}

#[test]
fn a_place_has_what_is_inside_it() {
    let (file, store) = (item("src/a.rs"), item("src/a.rs::Store"));
    let (save, stores) = (item("src/a.rs::Store::save"), item("src/a.rs::Stores"));
    assert!(file.contains(&store) && store.contains(&save) && store.contains(&store));
    assert!(!save.contains(&store) && save.overlaps(&store));
    assert!(!store.overlaps(&stores));
    assert!(!store.overlaps(&item("src/b.rs::Store")));
}
