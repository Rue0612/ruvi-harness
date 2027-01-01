//! The window of spending limits against a fake daemon and a fake Ruvi.

use std::path::{Path, PathBuf};

use ruvi_plugin_sdk::protocol::methods as host_methods;

use super::*;
use crate::test_daemon::{Ruvi, fake};

const VIEW: u64 = 7;

fn list_payload(cost_cap: u64, token_cap: u64, each_from_config: bool) -> Value {
    json!({
        "all": {
            "cost": { "used": 12_500_000, "cap": cost_cap },
            "tokens": { "used": 1_200_000, "cap": token_cap },
        },
        "each": {
            "cost": { "cap": null, "fromConfig": each_from_config },
            "tokens": { "cap": null, "fromConfig": each_from_config },
        },
        "agent": {
            "id": "claude-1",
            "cost": { "used": 810_000, "cap": 5_000_000 },
            "tokens": { "used": 3_200, "cap": null },
        },
    })
}

fn press(action: &str, line: usize) -> Value {
    json!({ "view": VIEW, "action": action, "line": line })
}

fn line_text(view: &Value, line: usize) -> String {
    let spans = view["lines"][line].as_array().unwrap().iter();
    spans.map(|s| s["text"].as_str().unwrap()).collect()
}

fn cursor_of(view: &Value) -> usize {
    let cursor = view["cursor"]
        .as_u64()
        .expect("limits view must always set cursor to a selectable row");
    usize::try_from(cursor).unwrap()
}

async fn open(dir: &Path, ruvi: &mut Ruvi) -> (LimitsView, Value) {
    let view = LimitsView::default();
    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket = dir.join("daemon.sock").into();
    let opening =
        tokio::spawn(async move { shown.show(&host, socket, KeysConfig::default(), None).await });
    let opened = ruvi
        .take(host_methods::UI_OPEN, &json!({ "view": VIEW }))
        .await;
    opening.await.unwrap();
    (view, opened)
}

#[tokio::test]
async fn set_keeps_sub_view_open_and_cursor_focuses_selectable_cap_rows() {
    let dir = tempfile::tempdir().unwrap();
    let initial = list_payload(100_000_000, 5_000_000, false);
    let after_cost = list_payload(20_000_000, 5_000_000, false);
    let asked = fake(
        dir.path(),
        &[("limit/list", initial), ("limit/set", after_cost)],
    );
    let mut ruvi = Ruvi::new();
    let (view, opened) = open(dir.path(), &mut ruvi).await;

    // Root view starts on a selectable row and uses widened float width.
    assert_eq!(opened["width"], json!(WIDTH));
    assert_eq!(cursor_of(&opened), 0);

    // Open "All agents together" sub-view (row 3: Agent cost/tokens/blank, then All).
    assert_eq!(view.key(&ruvi.host, &press(CHOOSE, 3)), None);
    let sub = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(sub["title"], title(Whose::All));

    // Cursor lands on the current cost cap row ("$100.00 ... now"), not line 0 header.
    let sub_cursor = cursor_of(&sub);
    assert!(sub_cursor > 0, "cursor must not start on header row 0");
    let focused = line_text(&sub, sub_cursor);
    assert!(
        focused.contains("$100.00") && focused.contains("now"),
        "{focused}"
    );

    // Pick $20.00 directly from the expanded lower ladder.
    let pick_20 = {
        let open = view.lock();
        open.as_ref()
            .unwrap()
            .rows
            .iter()
            .position(|row| *row == Row::Pick(Figure::Cost, Some(20_000_000)))
            .expect("$20.00 step must be offered below $100.00 when $12.50 is used")
    };
    let set = view.key(&ruvi.host, &press(CHOOSE, pick_20)).unwrap();
    assert_eq!(
        set,
        Set {
            whose: Whose::All,
            figure: Figure::Cost,
            cap: Some(20_000_000),
        }
    );

    // Apply limit/set: view must stay on Whose::All and focus the new $20.00 cap row.
    let (setting, host) = (view.clone(), ruvi.host.clone());
    let done = tokio::spawn(async move { setting.set(&host, set).await });
    let refreshed = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    done.await.unwrap();

    assert_eq!(refreshed["title"], title(Whose::All));
    assert_eq!(view.lock().as_ref().unwrap().at, Some(Whose::All));
    let refreshed_cursor = cursor_of(&refreshed);
    let refreshed_line = line_text(&refreshed, refreshed_cursor);
    assert!(
        refreshed_line.contains("$20.00") && refreshed_line.contains("now"),
        "{refreshed_line}"
    );
    assert_eq!(*asked.lock().unwrap(), ["limit/list", "limit/set"]);

    // Pressing back returns to the root list.
    assert_eq!(view.key(&ruvi.host, &press(BACK, refreshed_cursor)), None);
    let root = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(root["title"], TITLE);
    assert_eq!(view.lock().as_ref().unwrap().at, None);
    assert_eq!(cursor_of(&root), 0);
}

#[tokio::test]
async fn pick_falls_back_to_first_selectable_row_when_caps_come_from_config() {
    let dir = tempfile::tempdir().unwrap();
    let payload = list_payload(25_000_000, 2_000_000, true);
    fake(dir.path(), &[("limit/list", payload)]);
    let mut ruvi = Ruvi::new();
    let (view, _opened) = open(dir.path(), &mut ruvi).await;

    // Open "Each new agent" where both figures are from_config (no "now" marker).
    let each_row = {
        let open = view.lock();
        open.as_ref()
            .unwrap()
            .rows
            .iter()
            .position(|row| *row == Row::Open(Whose::Each))
            .unwrap()
    };
    assert_eq!(view.key(&ruvi.host, &press(CHOOSE, each_row)), None);
    let sub = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(sub["title"], title(Whose::Each));

    // Line 0 is the "money" Row::Text header; cursor falls back to line 1 (first Pick row).
    let sub_cursor = cursor_of(&sub);
    assert_eq!(sub_cursor, 1);
    assert_ne!(view.lock().as_ref().unwrap().rows[sub_cursor], Row::Text);
}

#[test]
fn widened_float_fits_widest_root_rows_on_80_column_terminal() {
    // Ruvi float geometry on 80 columns: outer = 80 * WIDTH / 100,
    // inner = outer - 2 (border), text = inner - 2 (padding) - 2 (list marker).
    let outer = usize::from(80u16 * u16::from(WIDTH) / 100);
    let text_width = outer - 6;

    let limits_data: Limits =
        serde_json::from_value(list_payload(25_000_000, 2_000_000, false)).unwrap();
    let screen = limits(&limits_data, Some(u16::try_from(text_width).unwrap()));
    for line in &screen.lines {
        let full: String = line.iter().map(|s| s.text.as_str()).collect();
        assert!(
            full.chars().count() <= text_width,
            "row clipped on 80-col terminal ({} > {text_width}): {full:?}",
            full.chars().count()
        );
    }
}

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
        focus: None,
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

#[tokio::test]
async fn showing_twice_reuses_the_existing_float() {
    let dir = tempfile::tempdir().unwrap();
    let limits = json!({
        "all": { "cost": { "used": 0 }, "tokens": { "used": 0 } },
        "each": { "cost": {}, "tokens": {} }
    });
    fake(dir.path(), &[("limit/list", limits)]);
    let mut ruvi = Ruvi::new();
    let view = LimitsView::default();

    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket: Daemon = dir.path().join("daemon.sock").into();
    let first = tokio::spawn(async move {
        shown.show(&host, socket, KeysConfig::default(), None).await;
    });
    ruvi.take(host_methods::UI_OPEN, &json!({ "view": 6 }))
        .await;
    first.await.unwrap();

    let (shown, host) = (view.clone(), ruvi.host.clone());
    let socket: Daemon = dir.path().join("daemon.sock").into();
    let second = tokio::spawn(async move {
        shown.show(&host, socket, KeysConfig::default(), None).await;
    });
    let updated = ruvi.take(host_methods::UI_UPDATE, &Value::Null).await;
    assert_eq!(updated["view"], 6);
    second.await.unwrap();
}
