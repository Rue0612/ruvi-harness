//! Real sandboxes for the tests: only Ruvi's service makes them, so it has to
//! run (`scripts/with-ruvi-service.sh`).

use ruvi_harness_sandbox::SERVICES_ENV;

/// Whether Ruvi's service is there for `test`. In Linux CI it must be: there
/// a test without it fails instead of being skipped.
pub fn is_there(test: &str) -> bool {
    let there = std::env::var_os(SERVICES_ENV).is_some();
    if !there {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none() || !cfg!(target_os = "linux"),
            "Ruvi's service must run in CI"
        );
        println!("skipped {test}: Ruvi's service isn't running");
    }
    there
}
