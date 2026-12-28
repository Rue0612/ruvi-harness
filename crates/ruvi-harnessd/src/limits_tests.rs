use super::*;

#[test]
fn a_choice_replaces_the_config_and_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let config = SpendCap {
        tokens: Some(10),
        cost_micros: Some(20),
    };
    let limits = Limits::of(&SharedDir::new(dir.path()));
    assert_eq!(limits.get().cap(config), config);
    limits
        .change(|saved| {
            saved.all.cost = Some(7);
            saved.each.tokens = Some(Chosen { cap: None });
        })
        .unwrap();

    let again = Limits::of(&SharedDir::new(dir.path())).get();
    let quotas = again.over(GlobalQuotas::default());
    assert_eq!(quotas.max_session_cost_micros, 7);
    assert_eq!(
        quotas.max_session_tokens,
        GlobalQuotas::default().max_session_tokens
    );
    assert_eq!(
        again.cap(config),
        SpendCap {
            tokens: None,
            cost_micros: Some(20),
        }
    );
}

#[test]
fn a_damaged_file_leaves_the_config() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(LIMITS_FILE), "{").unwrap();
    assert_eq!(
        Limits::of(&SharedDir::new(dir.path())).get(),
        Saved::default()
    );
}
