//! The window of spending limits.

use std::path::PathBuf;

use super::*;

/// Empty lines and the note at the end take no cursor.
#[test]
fn only_the_limits_take_the_cursor() {
    let mut open = Open {
        view: 0,
        cols: None,
        socket: PathBuf::from("daemon.sock").into(),
        back: "<BS>".to_owned(),
        agent: None,
        limits: Limits::default(),
        at: None,
        rows: Vec::new(),
    };
    let view = open.list();
    let can = view.selectable.unwrap();
    assert_ne!(can, Vec::<usize>::new());
    for (at, line) in view.lines.iter().enumerate() {
        let text: String = line.iter().map(|span| span.text.as_str()).collect();
        let note = text.is_empty() || text.starts_with("Only you");
        assert_eq!(can.contains(&at), !note, "line {at}: {text:?}");
    }
}
