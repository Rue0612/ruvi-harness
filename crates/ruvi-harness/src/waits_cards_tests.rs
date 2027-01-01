use serde_json::json;

use super::*;
use crate::team_list::Ask;
use crate::waits_list::{Goes, Opens};

const COLS: usize = 60;

fn ask(more: &serde_json::Value) -> Ask {
    let mut ask = json!({ "tool": "Bash", "summary": "cargo bench", "hash": "h",
        "input": "{\"command\":\"cargo bench\"}", "reason": "Measure it." });
    for (key, value) in more.as_object().unwrap() {
        ask[key] = value.clone();
    }
    serde_json::from_value(ask).unwrap()
}

fn request(id: &str, ask: Ask) -> Request {
    Request {
        id: id.to_owned(),
        agent: "c-4".to_owned(),
        place: "Core · c-4 · steps".to_owned(),
        what: What::Call {
            ask,
            answer: Takes::Daemon("team/allow", json!({})),
        },
        goes: Goes::Pending,
    }
}

fn all(asks: Vec<Ask>) -> Everything {
    let asks = asks.into_iter().enumerate();
    Everything {
        requests: asks
            .map(|(at, ask)| request(&at.to_string(), ask))
            .collect(),
        opens: vec![Opens {
            id: "plan".to_owned(),
            label: "Plan",
            text: "Marks in two files".to_owned(),
            place: "Core".to_owned(),
            goes: Goes::Pending,
        }],
    }
}

fn draw_with(
    all: &Everything,
    answers: &Answers,
    cols: Option<usize>,
    confirm: Option<Confirm<'_>>,
) -> View {
    let keys = KeysConfig::default();
    view(&Shown {
        name: "ruvi",
        all,
        answers,
        cols,
        keys: &keys,
        now: Instant::now(),
        confirm,
    })
}

fn draw(all: &Everything, answers: &Answers, cols: Option<usize>) -> View {
    draw_with(all, answers, cols, None)
}

fn text(view: &View) -> Vec<String> {
    let line = |line: &Vec<Span>| line.iter().map(|s| s.text.as_str()).collect::<String>();
    view.lines
        .iter()
        .map(|l| line(l).trim_end().to_owned())
        .collect()
}

fn key<'a>(view: &'a View, action: &str) -> Option<&'a ruvi_plugin_sdk::protocol::ViewKey> {
    view.keys.iter().find(|key| key.action == action)
}

#[test]
fn a_request_is_whole_with_its_reason_and_nothing_chosen() {
    let view = draw(&all(vec![ask(&json!({}))]), &Answers::new(), Some(COLS));
    let line = |left: &str, right: &str| {
        let gap = COLS - fit::width(left) - fit::width(right);
        format!("{left}{:gap$}{right}", "")
    };
    assert_eq!(
        text(&view),
        [
            "Answer here  0 of 1 answered, nothing sent yet".to_owned(),
            line("Allow Bash?", "Core · c-4 · steps"),
            "c-4 says: “Measure it.”".to_owned(),
            " cargo bench".to_owned(),
            " Input: {\"command\":\"cargo bench\"}".to_owned(),
            "Your answer:  y Allow once   d Deny".to_owned(),
            String::new(),
            "Open one after the other".to_owned(),
            line("Plan     Marks in two files", "Core"),
        ]
    );
    assert_eq!(view.title.as_deref(), Some("ruvi: 2 need you"));
    let cards: Vec<_> = view
        .cards
        .iter()
        .map(|c| (&*c.id, c.first, c.last, c.waits))
        .collect();
    assert_eq!(cards, [("0", 1, 5, true), ("plan", 8, 8, true)]);
    // A yes counts only for what was read. Nothing is there to send.
    assert!(key(&view, ALLOW).unwrap().reads);
    assert!(!key(&view, DENY).unwrap().reads);
    assert_eq!(key(&view, SEND), None);
}

#[test]
fn an_answer_is_a_mark_until_it_is_sent() {
    let all = all(vec![ask(&json!({})), ask(&json!({})), ask(&json!({}))]);
    let mut answers = Answers::new();
    answers.insert("0".to_owned(), Answer::Marked(Choice::Allow));
    answers.insert("1".to_owned(), Answer::Marked(Choice::Deny));
    let shown = draw(&all, &answers, Some(COLS));
    let lines = text(&shown);
    assert_eq!(lines[0], "Answer here  2 of 3 answered, nothing sent yet");
    assert_eq!((&*lines[5], &*lines[11]), ("✓ Allow once", "✗ Deny"));
    let waits: Vec<_> = shown.cards.iter().map(|card| card.waits).collect();
    assert_eq!(waits, [false, false, true, true]);
    assert_eq!(key(&shown, SEND).unwrap().desc, "send 2");
    assert_eq!(key(&shown, OPEN).unwrap().desc, "open (drops 2)");

    answers.insert("0".to_owned(), Answer::Sending(Choice::Allow));
    answers.insert("1".to_owned(), Answer::Sent(Choice::Deny));
    let why = "it doesn't wait any more".to_owned();
    answers.insert("2".to_owned(), Answer::Failed(why));
    let shown = draw(&all, &answers, Some(COLS));
    let lines = text(&shown);
    assert_eq!(lines[0], "Answer here  0 of 1 answered, 1 sending, 1 sent");
    assert_eq!(lines[5], "Sending: Allow once");
    assert_eq!(lines[11], "Sent: Deny");
    assert_eq!(
        lines[17],
        "Your answer did not arrive: it doesn't wait any more"
    );
    assert_eq!(lines[18], "Your answer:  y Allow once   d Deny");
    assert!(shown.cards[2].waits);
    assert_eq!(key(&shown, SEND), None);
    assert_eq!(key(&shown, OPEN).unwrap().desc, "open it");
}

#[test]
fn no_reason_is_said_and_a_new_name_shows_its_contract() {
    let name = ask(&json!({
        "tool": ruvi_harnessd::agent_team_forms::TOOL_TEAM_FORM, "reason": "",
        "summary": "New name `Cells` in contract `width`\nNow: fn width() -> usize",
        "input": "{\"signature\":\"fn width() -> Cells\"}",
    }));
    let view = draw(&all(vec![name]), &Answers::new(), Some(COLS));
    let lines = text(&view);
    assert_eq!(
        lines[1],
        "New name `Cells` in contract `width`?     Core · c-4 · steps"
    );
    assert_eq!(lines[2], "c-4 gave no reason");
    assert_eq!(lines[3], " Now: fn width() -> usize");
    assert_eq!(lines[4], " Asked: fn width() -> Cells");
    assert_eq!(view.lines[2][0].style, Style::Warn);
}

/// Every character of a long one is on some row, in a box of one width.
#[test]
fn a_long_request_takes_the_rows_it_needs() {
    let long = "cargo test ".repeat(20);
    let ask = ask(&json!({ "summary": long, "input": "" }));
    let view = draw(&all(vec![ask]), &Answers::new(), Some(COLS));
    let rows = view.lines[3..]
        .iter()
        .take_while(|line| line[0].bg.is_some());
    let rows: Vec<String> = rows
        .map(|line| line.iter().map(|s| s.text.as_str()).collect())
        .collect();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| fit::width(row) == COLS), "{rows:?}");
    let whole: String = rows.iter().map(|row| &row[1..COLS - 1]).collect();
    assert_eq!(whole.trim_end(), long.trim_end());
}

#[test]
fn one_too_long_to_show_can_only_be_denied() {
    let ask = ask(&json!({ "input": "x".repeat(100_000) }));
    assert!(!can_allow(&ask));
    let view = draw(&all(vec![ask]), &Answers::new(), Some(COLS));
    let lines = text(&view);
    assert!(lines.contains(&TOO_LONG.to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"Your answer:  d Deny".to_owned()),
        "{lines:?}"
    );
}

#[test]
fn what_an_agent_writes_stays_visible_and_in_its_box() {
    let ask = ask(&json!({ "summary": "ls\nrm \u{202e}x", "input": "", "reason": "a\u{200b}b" }));
    let lines = text(&draw(&all(vec![ask]), &Answers::new(), None));
    assert_eq!(lines[2], r"c-4 says: “a\u200bb”");
    assert_eq!(lines[3..5], [" ls", r" rm \u202ex"]);
}

#[test]
fn a_narrow_window_gives_the_place_its_own_line() {
    let lines = text(&draw(
        &all(vec![ask(&json!({}))]),
        &Answers::new(),
        Some(25),
    ));
    assert_eq!(lines[1..3], ["Allow Bash?", "Core · c-4 · steps"]);
}

#[test]
fn an_empty_window_says_so() {
    let view = draw(&Everything::default(), &Answers::new(), Some(COLS));
    assert_eq!(text(&view), ["Nothing waits for you here."]);
    assert_eq!((view.cards.len(), view.keys.len()), (0, 0));
    assert_eq!(view.title.as_deref(), Some("ruvi"));
}

#[test]
fn it_covers_the_map_with_few_lines_too() {
    let view = draw(&Everything::default(), &Answers::new(), None);
    assert_eq!(view.kind, ViewKind::PanelRight);
    assert_eq!((view.width, view.height), (Some(100), Some(100)));
}

fn wants(command: Option<&str>) -> Everything {
    let access = json!({ "id": "c-4", "repoRoot": "/p", "request": "r-1",
        "why": "Count\u{202e} it.", "command": command });
    let mut all = all(Vec::new());
    all.requests = vec![Request {
        id: "r".to_owned(),
        agent: "c-4".to_owned(),
        place: "Core · c-4".to_owned(),
        what: What::Access(serde_json::from_value(access).unwrap()),
        goes: Goes::Pending,
    }];
    all
}

fn marked(always: bool) -> Answers {
    let command = Choice::Command(Allowed {
        command: "./count.sh".to_owned(),
        seen: "s".to_owned(),
        always,
    });
    Answers::from([("r".to_owned(), Answer::Marked(command))])
}

#[test]
fn who_asks_for_a_command_is_a_card_where_you_write_it() {
    let all = wants(None);
    let view = draw(&all, &Answers::new(), Some(COLS));
    let lines = text(&view);
    assert!(lines[1].starts_with("Asks for access"));
    assert_eq!(lines[2], r"c-4 says: “Count\u202e it.”");
    assert_eq!(lines[3], "Your answer:  w Write the command   d Deny");
    assert!(
        key(&view, ALLOW).is_none(),
        "there is no command to allow yet"
    );
    assert_eq!(key(&view, WRITE).unwrap().key, "w");
    assert!(key(&view, CHANGE).is_none());

    let view = draw(&all, &marked(false), Some(COLS));
    let lines = text(&view);
    assert_eq!(lines[3].trim(), "You wrote: ./count.sh");
    assert_eq!(lines[4], "✓ Only this time");
    assert!(!view.cards[0].waits);
    let lines = text(&draw(&all, &marked(true), Some(COLS)));
    assert_eq!(lines[4], "✓ Always in this project");
}

#[test]
fn a_command_that_changed_is_a_card_that_opens_the_change() {
    let view = draw(&wants(Some("./gen.sh")), &Answers::new(), Some(COLS));
    let lines = text(&view);
    assert!(lines[1].starts_with("A command you allowed has changed"));
    assert!(lines.iter().any(|line| line.trim() == "./gen.sh"));
    assert!(lines.contains(&"Your answer:  s See the change   d Deny".to_owned()));
    assert_eq!(key(&view, CHANGE).unwrap().key, "s");
    assert!(key(&view, WRITE).is_none() && key(&view, ALLOW).is_none());
}

/// A question of an open chat, which is a no in `left`.
fn of_chat(left: Duration) -> Everything {
    let mut all = all(vec![ask(&json!({}))]);
    let What::Call { answer, .. } = &mut all.requests[0].what else {
        panic!("it is a call");
    };
    let until = Instant::now() + left;
    *answer = Takes::Chat { number: 1, until };
    all
}

#[test]
fn a_question_of_a_chat_says_when_it_becomes_a_no() {
    let all = of_chat(MINUTE * 4);
    let said = |answer: Option<Answer>| {
        let answers = answer.map(|answer| ("0".to_owned(), answer));
        let view = draw(&all, &answers.into_iter().collect(), Some(COLS));
        let card = &view.cards[0];
        let lines = text(&view);
        let mut inside = lines[card.first..=card.last].iter();
        inside.find(|line| line.contains("it is a no")).cloned()
    };
    let waits = "With no answer within 4 min, it is a no";
    assert_eq!(said(None).as_deref(), Some(waits));
    let failed = Answer::Failed("x".to_owned());
    assert_eq!(said(Some(failed)).as_deref(), Some(waits));
    let marked = "Not sent within 4 min, it is a no";
    let yes = Answer::Marked(Choice::Allow);
    assert_eq!(said(Some(yes)).as_deref(), Some(marked));
    assert_eq!(said(Some(Answer::Marked(Choice::Deny))), None);
    assert_eq!(said(Some(Answer::Sent(Choice::Allow))), None);
}

#[test]
fn the_minutes_change_with_the_time() {
    let now = Instant::now();
    let mut all = of_chat(Duration::ZERO);
    let mut next = |left| {
        let until = now + Duration::from_secs(left);
        let What::Call { answer, .. } = &mut all.requests[0].what else {
            panic!("it is a call");
        };
        *answer = Takes::Chat { number: 1, until };
        next_minute(&all, now)
    };
    assert_eq!(next(130), Some(Duration::from_secs(10)));
    assert_eq!(next(120), Some(MINUTE));
    assert_eq!(next(0), Some(MINUTE), "never at once again and again");
    assert_eq!(next_minute(&self::all(vec![ask(&json!({}))]), now), None);
}

#[test]
fn an_opened_item_wraps_place_instead_of_erasing_text_when_narrow() {
    let all = all(Vec::new());
    let place = &all.opens[0].place;
    let taken = LABEL_COLUMNS + GAP + fit::width(place);

    // At cols == taken and cols == taken + 1..=11, room < LEAST_TEXT_COLUMNS,
    // so text stays intact and place wraps onto a second row.
    for extra in 0..LEAST_TEXT_COLUMNS {
        let cols = taken + extra;
        let view = draw(&all, &Answers::new(), Some(cols));
        let lines = text(&view);
        assert_eq!(
            lines,
            [
                "Open one after the other",
                "Plan     Marks in two files",
                "Core",
            ],
            "cols={cols} (taken + {extra}) should wrap place instead of truncating text"
        );
        let card = &view.cards[0];
        assert_eq!((&*card.id, card.first, card.last), ("plan", 1, 2));
    }
}

#[test]
fn an_opened_item_stays_single_row_when_wide_or_text_fits() {
    let all = all(Vec::new());
    let place = &all.opens[0].place;
    let taken = LABEL_COLUMNS + GAP + fit::width(place);

    // At the exact threshold cols == taken + LEAST_TEXT_COLUMNS, truncation
    // keeps at least LEAST_TEXT_COLUMNS of text on a single row.
    let threshold = taken + LEAST_TEXT_COLUMNS;
    let view = draw(&all, &Answers::new(), Some(threshold));
    let lines = text(&view);
    assert_eq!(
        lines,
        ["Open one after the other", "Plan     Marks in tw…  Core"]
    );
    let card = &view.cards[0];
    assert_eq!((&*card.id, card.first, card.last), ("plan", 1, 1));

    // When text is short enough to fit alongside place even below the
    // threshold, it stays on one row without truncation.
    let mut short = all;
    short.opens[0].text = "Fix".to_owned();
    let cols = taken + 5;
    let view = draw(&short, &Answers::new(), Some(cols));
    let lines = text(&view);
    assert_eq!(lines, ["Open one after the other", "Plan     Fix    Core"]);
    let card = &view.cards[0];
    assert_eq!((&*card.id, card.first, card.last), ("plan", 1, 1));
}

#[test]
fn heading_reports_sending_and_sent_counts_truthfully() {
    let all = all(vec![ask(&json!({})), ask(&json!({}))]);
    let heading = |answers: &Answers| text(&draw(&all, answers, Some(COLS)))[0].clone();

    assert_eq!(
        heading(&Answers::new()),
        "Answer here  0 of 2 answered, nothing sent yet"
    );
    let failed = Answers::from([("0".to_owned(), Answer::Failed("err".to_owned()))]);
    assert_eq!(
        heading(&failed),
        "Answer here  0 of 2 answered, nothing sent yet"
    );
    let all_sending = Answers::from([
        ("0".to_owned(), Answer::Sending(Choice::Allow)),
        ("1".to_owned(), Answer::Sending(Choice::Deny)),
    ]);
    assert_eq!(heading(&all_sending), "Answer here  2 sending");
    let one_sending = Answers::from([("0".to_owned(), Answer::Sending(Choice::Allow))]);
    assert_eq!(
        heading(&one_sending),
        "Answer here  0 of 1 answered, 1 sending"
    );
    let sending_and_sent = Answers::from([
        ("0".to_owned(), Answer::Sending(Choice::Allow)),
        ("1".to_owned(), Answer::Sent(Choice::Deny)),
    ]);
    assert_eq!(heading(&sending_and_sent), "Answer here  1 sending, 1 sent");
    let all_sent = Answers::from([
        ("0".to_owned(), Answer::Sent(Choice::Allow)),
        ("1".to_owned(), Answer::Sent(Choice::Deny)),
    ]);
    assert_eq!(heading(&all_sent), "Answer here  2 sent");
    let marked_and_sent = Answers::from([
        ("0".to_owned(), Answer::Marked(Choice::Allow)),
        ("1".to_owned(), Answer::Sent(Choice::Deny)),
    ]);
    assert_eq!(
        heading(&marked_and_sent),
        "Answer here  1 of 1 answered, 1 sent"
    );
}

#[test]
fn inline_confirmation_banner_and_keys_for_open_and_switch() {
    let all = all(vec![ask(&json!({})), ask(&json!({}))]);
    let mut answers = Answers::from([("0".to_owned(), Answer::Marked(Choice::Allow))]);

    let open_one = draw_with(&all, &answers, Some(COLS), Some(Confirm::Open));
    let lines = text(&open_one);
    assert_eq!(lines[0], "Discard 1 unsent mark to open this item?");
    assert_eq!(open_one.lines[0][0].style, Style::Warn);
    assert_eq!(lines[1], "<CR> Discard & open   <BS> Keep marks   S Send 1");
    assert_eq!(lines[2], "");
    assert_eq!(lines[3], "Answer here  1 of 2 answered, nothing sent yet");
    assert_eq!(open_one.cards[0].first, 4);
    assert_eq!(key(&open_one, OPEN), None);
    assert_eq!(key(&open_one, CONFIRM).unwrap().desc, "discard & open");
    assert_eq!(key(&open_one, CANCEL).unwrap().desc, "cancel");
    assert_eq!(key(&open_one, SEND).unwrap().desc, "send 1");

    answers.insert("1".to_owned(), Answer::Marked(Choice::Deny));
    let switch = draw_with(&all, &answers, Some(COLS), Some(Confirm::Switch("Core")));
    let lines = text(&switch);
    assert_eq!(lines[0], "Discard 2 unsent marks and switch to Core?");
    assert_eq!(
        lines[1],
        "<CR> Discard & switch   <BS> Keep marks   S Send 2"
    );
    assert_eq!(key(&switch, CONFIRM).unwrap().desc, "discard & switch");
    assert_eq!(key(&switch, CANCEL).unwrap().desc, "cancel");

    let no_marks = draw_with(&all, &Answers::new(), Some(COLS), Some(Confirm::Open));
    assert_eq!(
        text(&no_marks)[0],
        "Answer here  0 of 2 answered, nothing sent yet"
    );
    assert_eq!(key(&no_marks, CONFIRM), None);
    assert_eq!(key(&no_marks, OPEN).unwrap().desc, "open it");
}
