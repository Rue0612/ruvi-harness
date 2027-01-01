use std::path::Path;

use super::*;

fn key(root: &str) -> ChatKey {
    ChatKey::new(Path::new(root), "code-map-0").unwrap()
}

#[test]
fn a_stop_reaches_every_request_of_its_project_and_no_later_one() {
    let all = Organizing::default();
    let (one, waits) = (all.enter(&key("/a")), all.enter(&key("/a")));
    let other = all.enter(&key("/b"));
    all.stop(&key("/a"));
    assert!(one.is_stopped() && waits.is_stopped());
    assert!(!other.is_stopped());
    assert!(!all.enter(&key("/a")).is_stopped());
    drop((one, waits, other));
    assert!(all.lock().is_empty());
}
