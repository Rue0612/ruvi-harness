//! Exactly which sandbox each part of the daemon asks for, against what is
//! written in `sandboxes/recorded`. A change in one of those files is a change
//! in what a sandbox lets through.
//!
//! The daemon runs for real, with this binary in the place of `bwrap`, so no
//! `bwrap` is needed. `RUVI_SANDBOXES_RECORD=1` writes the files again.

#[cfg(target_os = "linux")]
#[path = "sandboxes/fake_bwrap.rs"]
mod fake_bwrap;
#[cfg(target_os = "linux")]
#[path = "sandboxes/place.rs"]
mod place;
#[cfg(target_os = "linux")]
#[path = "sandboxes/uses.rs"]
mod uses;

#[cfg(target_os = "linux")]
fn main() {
    let me = std::path::PathBuf::from(std::env::args_os().next().unwrap());
    if me.file_name().is_some_and(|name| name == "bwrap") {
        fake_bwrap::run(&me);
    }
    if std::env::var_os(fake_bwrap::DAEMON_ENV).is_none() {
        place::run_again();
        return;
    }
    let place = place::Place::here();
    if std::env::var_os(place::PLANTED_ENV).is_some() {
        uses::never_from_where_it_is(&place);
        return;
    }
    let uses: [(&str, place::Ask); 11] = [
        ("agent", uses::agent),
        ("command", uses::command),
        ("plain_command", uses::plain_command),
        ("sign_in", uses::sign_in),
        ("sign_in_in_the_browser", uses::sign_in_in_the_browser),
        ("model_check", uses::model_check),
        ("indexer", uses::indexer),
        (place::PROOFS, uses::proofs),
        ("file_merge", uses::file_merge),
        ("git_reader", uses::git_reader),
        ("git_reader_of_a_copy", uses::git_reader_of_a_copy),
    ];
    let changed: Vec<&str> = uses
        .into_iter()
        .filter(|(name, ask)| !place.asks_as_recorded(name, *ask))
        .map(|(name, _)| name)
        .collect();
    assert!(changed.is_empty(), "sandboxes that changed: {changed:?}");
    uses::never_by_an_installed_program(&place);
    println!("sandboxes: all {} are as recorded", uses.len());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("skipped sandboxes: they need Linux");
}
