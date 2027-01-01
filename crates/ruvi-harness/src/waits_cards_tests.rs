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

fn draw(all: &Everything, answers: &Answers, cols: Option<usize>) -> View {
    draw_with(all, answers, cols, None)
}

fn draw_with(
    all: &Everything,
    answers: &Answers,
    cols: Option<usize>,
    discard: Option<Discard<'_>>,
) -> View {
    let keys = KeysConfig::default();
    view(&Shown {
        name: "ruvi",
        all,
        answers,
        cols,
        keys: &keys,
        discard,
        now: Instant::now(),
    })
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
    assert_eq!(key(&shown, OPEN).unwrap().desc, "open (drops marks)");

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

#[test]
fn heading_line_reports_truthful_counts_across_send_states() {
    let all = all(vec![ask(&json!({})), ask(&json!({}))]);

    // All sending: no "nothing sent yet" and no "0 of 0".
    let sending = Answers::from([
        ("0".to_owned(), Answer::Sending(Choice::Allow)),
        ("1".to_owned(), Answer::Sending(Choice::Deny)),
    ]);
    assert_eq!(
        text(&draw(&all, &sending, Some(COLS)))[0],
        "Answer here  2 sending"
    );

    // Mixed sending and sent with none left.
    let mixed = Answers::from([
        ("0".to_owned(), Answer::Sending(Choice::Allow)),
        ("1".to_owned(), Answer::Sent(Choice::Deny)),
    ]);
    assert_eq!(
        text(&draw(&all, &mixed, Some(COLS)))[0],
        "Answer here  1 sending, 1 sent"
    );

    // All sent.
    let sent = Answers::from([
        ("0".to_owned(), Answer::Sent(Choice::Allow)),
        ("1".to_owned(), Answer::Sent(Choice::Deny)),
    ]);
    assert_eq!(
        text(&draw(&all, &sent, Some(COLS)))[0],
        "Answer here  2 sent"
    );

    // One marked left, one already sent.
    let partial = Answers::from([
        ("0".to_owned(), Answer::Marked(Choice::Allow)),
        ("1".to_owned(), Answer::Sent(Choice::Deny)),
    ]);
    assert_eq!(
        text(&draw(&all, &partial, Some(COLS)))[0],
        "Answer here  1 of 1 answered, 1 sent"
    );

    // Only failed: nothing is sending or sent.
    let failed = Answers::from([("0".to_owned(), Answer::Failed("timeout".to_owned()))]);
    assert_eq!(
        text(&draw(&all, &failed, Some(COLS)))[0],
        "Answer here  0 of 2 answered, nothing sent yet"
    );
}

#[test]
fn discard_banner_and_confirm_cancel_keys_render_when_marks_exist() {
    let all = all(vec![ask(&json!({})), ask(&json!({}))]);
    let one_mark = Answers::from([("0".to_owned(), Answer::Marked(Choice::Allow))]);
    let open_prompt = draw_with(&all, &one_mark, Some(COLS), Some(Discard::Open));
    let lines = text(&open_prompt);
    assert_eq!(lines[0], "Discard 1 unsent mark and open this item?");
    assert_eq!(
        lines[1],
        "<CR> Discard and open   <BS> Keep marks   S Send 1"
    );
    assert_eq!(open_prompt.lines[0][0].style, Style::Warn);
    assert_eq!(lines[3], "Answer here  1 of 2 answered, nothing sent yet");
    assert_eq!(open_prompt.cards[0].first, 4);
    assert!(key(&open_prompt, OPEN).is_none());
    assert_eq!(
        key(&open_prompt, CONFIRM).unwrap().desc,
        "discard marks and open"
    );
    assert_eq!(key(&open_prompt, CANCEL).unwrap().desc, "keep marks");

    let two_marks = Answers::from([
        ("0".to_owned(), Answer::Marked(Choice::Allow)),
        ("1".to_owned(), Answer::Marked(Choice::Deny)),
    ]);
    let scope_prompt = draw_with(&all, &two_marks, Some(COLS), Some(Discard::Scope("Core")));
    let lines = text(&scope_prompt);
    assert_eq!(lines[0], "Discard 2 unsent marks and switch to Core?");
    assert_eq!(
        lines[1],
        "<CR> Discard and switch   <BS> Keep marks   S Send 2"
    );
    assert_eq!(
        key(&scope_prompt, CONFIRM).unwrap().desc,
        "discard marks and switch"
    );
    assert_eq!(key(&scope_prompt, CANCEL).unwrap().desc, "keep marks");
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
