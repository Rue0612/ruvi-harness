//! The window of everything that waits, from the plugin.

use serde_json::Value;

use super::super::tests::initialize;
use super::*;
use crate::test_daemon::Ruvi;

async fn opens(version: &str) -> Value {
    let (dir, mut ruvi) = (tempfile::tempdir().unwrap(), Ruvi::new());
    let mut plugin = Plugin::new(ruvi.host.clone());
    initialize(&mut plugin, &["ui"], dir.path(), &json!("/p"));
    ruvi.skip().await;
    plugin.session.as_mut().unwrap().version = version.to_owned();
    let scope = Scope {
        root: "/p".into(),
        team: None,
    };
    plugin.show_waits(scope, "p".to_owned());
    ruvi.call().await
}

/// An older Ruvi would send a yes for what was not on the screen.
#[tokio::test]
async fn it_opens_only_where_a_yes_waits_for_the_reading() {
    let old = opens("0.5.0").await;
    assert_eq!(old["method"], "ui/notify");
    assert_eq!(old["params"]["message"], OLD_RUVI);
    let new = opens("0.5.1").await;
    assert_eq!(new["method"], "ui/open");
    assert_eq!(new["params"]["title"], "p");
}
