//! Exactly which sandbox each part of the daemon asks for, against what is
//! written in `sandboxes/recorded`. A change in one of those files is a change
//! in what a sandbox lets through.
//!
//! The daemon runs for real, with this test in the place of Ruvi's service.
//! `RUVI_SANDBOXES_RECORD=1` writes the files again.

#[cfg(target_os = "linux")]
#[path = "sandboxes/place.rs"]
mod place;
#[cfg(target_os = "linux")]
mod plain_service;
#[cfg(target_os = "linux")]
#[path = "sandboxes/service.rs"]
mod service;
#[cfg(target_os = "linux")]
#[path = "sandboxes/uses.rs"]
mod uses;

#[cfg(target_os = "linux")]
fn main() {
    if std::env::var_os(place::DAEMON_ENV).is_none() {
        place::run_again();
        return;
    }
    let place = place::Place::here();
    if std::env::var_os(place::PLANTED_ENV).is_some() {
        uses::never_from_where_it_is(&place);
        return;
    }
    let uses: [(&str, place::Ask); 16] = [
        ("agent", uses::agent),
        ("command", uses::command),
        ("allowed_command", uses::allowed_command),
        ("added_tool", uses::added_tool),
        ("added_tool_without_rights", uses::added_tool_without_rights),
        ("picture", uses::picture),
        ("plain_command", uses::plain_command),
        ("sign_in", uses::sign_in),
        ("sign_in_in_the_browser", uses::sign_in_in_the_browser),
        ("model_check", uses::model_check),
        ("plan_check", uses::plan_check),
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
