use super::*;

pub fn access() -> Access {
    Access {
        id: "claude-1".to_owned(),
        repo_root: "/p".into(),
        request: "request-1".to_owned(),
        why: "make the icons".to_owned(),
        command: None,
        task: None,
    }
}

/// The question about an allowed command that stopped.
pub fn changed() -> Access {
    Access {
        why: String::new(),
        command: Some("./gen.sh --all".to_owned()),
        ..access()
    }
}

fn text(screen: &Screen) -> String {
    let line = |line: &Vec<Span>| line.iter().map(|s| s.text.as_str()).collect::<String>();
    screen.lines.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn change(was: Kind, now: Kind, lines: Vec<Line>) -> Change {
    Change {
        path: "gen.sh".to_owned(),
        was,
        now,
        lines,
    }
}

fn allow_page(access: &Access, changes: Vec<Change>) -> Screen {
    let checked = Checked {
        command: "./gen.sh --all".to_owned(),
        seen: "abc".to_owned(),
        changes,
    };
    screen(access, &Page::Allow(checked))
}

#[test]
fn the_words_of_the_agent_are_a_quote_over_the_field() {
    let page = Page::Write {
        problem: None,
        wrote: None,
    };
    let screen = screen(&access(), &page);
    assert_eq!(screen.title, "claude-1 asks for access");
    let at = screen.field.unwrap();
    let above = &screen.lines[..at];
    assert_eq!(above[1][0].text, ITS_WORDS);
    assert_eq!(above[2][0].text, "“make the icons”");
    // The only choice allows nothing.
    let choices: Vec<_> = screen.rows.iter().filter(|r| **r != Row::Text).collect();
    assert_eq!(choices, [&Row::Deny]);
}

#[test]
fn the_exact_command_is_shown_before_it_is_allowed() {
    let screen = allow_page(&access(), vec![]);
    assert!(text(&screen).contains("\n./gen.sh --all\n"));
    assert!(!text(&screen).contains("icons"), "nothing of the agent");
    assert_eq!(screen.rows[screen.cursor.unwrap()], Row::Once);
}

/// The agent may have written the file that the command runs.
#[test]
fn a_file_that_is_not_the_users_shows_and_allows_nothing_by_accident() {
    let added = vec![Line::Added("rm -r docs".to_owned())];
    let screen = allow_page(&access(), vec![change(Kind::Missing, Kind::File, added)]);
    let text = text(&screen);
    let told = "gen.sh is not in your project. All of it is new:\n+rm -r docs\n";
    assert!(text.contains(told), "{text}");
    assert_eq!(screen.rows[screen.cursor.unwrap()], Row::Read);
    assert!(screen.rows.contains(&Row::Change));

    let gone = change(Kind::Directory, Kind::Missing, vec![]);
    let screen = allow_page(&access(), vec![gone]);
    assert_eq!(screen.rows[screen.cursor.unwrap()], Row::Deny);
}

#[test]
fn a_changed_command_shows_what_changed() {
    let line = |text: &str| text.to_owned();
    let lines = vec![
        Line::Skipped(7),
        Line::Same(line("lalrpop src")),
        Line::Removed(line("exit")),
        Line::Added(line("rm -r tests")),
    ];
    let screen = allow_page(&changed(), vec![change(Kind::File, Kind::File, lines)]);
    assert_eq!(screen.title, HAS_CHANGED);
    let shown = "gen.sh is not as it was when you allowed this. This is what differs:\n\
        … 7 more lines, the same\n lalrpop src\n-exit\n+rm -r tests\n";
    assert!(text(&screen).contains(shown), "{}", text(&screen));
    let style = |start: &str| {
        let line = screen.lines.iter().find(|l| l[0].text.starts_with(start));
        line.unwrap()[0].style
    };
    assert_eq!((style("+"), style("-")), (Style::Ok, Style::Error));
    assert!(text(&screen).contains("Always, with this new file"));
    assert!(!screen.rows.contains(&Row::Change), "it is about this one");
}

/// What draws nothing, or hides what is around it, still shows.
#[test]
fn nothing_in_a_change_is_hidden() {
    let lines = vec![Line::Added("\ta\r\u{202e}b\u{1b}[8m".to_owned())];
    let screen = allow_page(&changed(), vec![change(Kind::File, Kind::File, lines)]);
    let shown = "+→   a\\u000d\\u202eb\\u001b[8m";
    assert!(text(&screen).contains(shown), "{}", text(&screen));
}

#[test]
fn a_command_that_cant_be_allowed_says_why() {
    let page = Page::Write {
        problem: Some("no shell".to_owned()),
        wrote: Some("a | b".to_owned()),
    };
    let text = text(&screen(&access(), &page));
    assert!(
        text.contains("Not allowed: no shell\nYou wrote: a | b"),
        "{text}"
    );
}
