use ruvi_harnessd::socket::DEFAULT_SOCKET_NAME;

use super::*;
use crate::test_daemon::{Ruvi, fake_calls};

fn text(lines: &[Vec<Span>]) -> Vec<String> {
    let line = |line: &Vec<Span>| line.iter().map(|s| s.text.as_str()).collect();
    lines.iter().map(line).collect()
}

#[test]
fn the_key_goes_through_the_choices_and_off() {
    let mut now = Saved::default();
    let mut seen = Vec::new();
    for _ in 0..4 {
        now.choose(next(now, &[1, 2, 5], 3).unwrap());
        seen.push(now.failing);
    }
    // 3 is not one of them: it goes to the next one.
    assert_eq!(seen, [Some(5), None, Some(1), Some(2)]);
    now.choose(next(now, &[1], 0).unwrap());
    assert!(!now.needs_you && now.plan && now.done);
    assert_eq!(count_on(now), "3 of 4 on");
    assert_eq!(next(now, &[1], 4), None);
}

#[test]
fn a_narrow_window_keeps_the_values() {
    let wide = text(&lines(Saved::default(), &[1, 3], None));
    assert!(wide[0].contains("a question or a review"), "{}", wide[0]);
    let narrow = text(&lines(Saved::default(), &[1, 3], Some(50)));
    assert!(!narrow[0].contains("a question"), "{}", narrow[0]);
    assert!(narrow[3].ends_with("after 3 tries"), "{}", narrow[3]);
    assert!(narrow[..4].iter().all(|line| fit::width(line) <= 50));
}

#[tokio::test]
async fn the_daemon_keeps_a_change_and_the_window_shows_it() {
    let dir = tempfile::tempdir().unwrap();
    let off = Saved {
        done: false,
        ..Saved::default()
    };
    let answers = [
        ("notice/list", json!(Saved::default())),
        ("notice/set", json!(off)),
    ];
    let calls = fake_calls(dir.path(), &answers);
    let mut ruvi = Ruvi::new();
    let (view, host) = (NoticesView::default(), ruvi.host.clone());
    let socket: Daemon = dir.path().join(DEFAULT_SOCKET_NAME).into();
    let opening = view.clone();
    let opens = tokio::spawn(async move { opening.show(&host, socket, vec![1]).await });
    let opened = ruvi.take(methods::UI_OPEN, &json!({ "view": 4 })).await;
    // The notes under the rows take no cursor.
    assert_eq!(opened["selectable"], json!([0, 1, 2, 3]));
    let keys = opened["keys"].as_array().unwrap();
    assert!(
        keys.iter()
            .any(|k| k["key"] == "<CR>" && k["action"] == CHANGE),
        "{keys:?}"
    );
    assert!(
        keys.iter()
            .any(|k| k["key"] == "<Space>" && k["action"] == CHANGE),
        "{keys:?}"
    );
    opens.await.unwrap();

    // Reopening while already open updates the existing float in place.
    let (reopening, host, socket2) = (
        view.clone(),
        ruvi.host.clone(),
        Daemon::from(dir.path().join(DEFAULT_SOCKET_NAME)),
    );
    let reopens = tokio::spawn(async move { reopening.show(&host, socket2, vec![1]).await });
    let updated = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 4);
    reopens.await.unwrap();

    let key = |view: u64, line: usize| json!({ "view": view, "action": CHANGE, "line": line });
    assert_eq!(view.key(&key(5, 2)), None);
    assert_eq!(view.key(&key(4, ROWS.len())), None);
    let at = view.key(&key(4, 2)).unwrap();
    let (setting, host) = (view.clone(), ruvi.host.clone());
    let sets = tokio::spawn(async move { setting.set(&host, at).await });
    let shown = ruvi.take(methods::UI_UPDATE, &Value::Null).await;
    sets.await.unwrap();
    assert_eq!(shown["lines"][2][2]["text"], "off");
    let sent = calls.lock().unwrap().last().unwrap()["params"].clone();
    assert_eq!(sent, json!({ "notice": "done", "on": false }));

    view.closed(&json!({ "view": 4 }));
    assert_eq!(view.key(&key(4, 2)), None);
}
