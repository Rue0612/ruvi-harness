//! What the window of sign-ins shows.

use super::*;

fn claude() -> SignIn {
    SignIn {
        agent: "claude".to_owned(),
        name: "Claude".to_owned(),
        program: "Claude Code".to_owned(),
        kept_in: PathBuf::from("/data/sign-in/agent-claude/kept"),
        ..SignIn::default()
    }
}

fn text(screen: &Screen) -> String {
    let line = |spans: &Vec<Span>| spans.iter().map(|s| s.text.as_str()).collect::<String>();
    let lines: Vec<String> = screen.lines.iter().map(line).collect();
    lines.join("\n")
}

#[test]
fn it_says_whose_login_it_is_before_signing_in() {
    let shown = screen(&[claude()], &Page::Agent(0), None, None, None);
    assert_eq!(shown.title, "Set up Claude for the agents");
    let lines = text(&shown);
    assert!(lines.contains("The Claude you already use on this computer is not touched."));
    assert!(lines.contains("Sign in with your Claude plan"));
    assert!(shown.rows.contains(&Row::Start(0)) && shown.rows.contains(&Row::Close));
}

/// The harness opens no site by itself.
#[test]
fn a_missing_site_gives_the_line_to_write_and_no_sign_in() {
    let mut one = claude();
    let sites = ["api.anthropic.com", "platform.claude.com"];
    one.missing = Some(sites.map(str::to_owned).to_vec());
    let shown = screen(&[one], &Page::Agent(0), None, None, None);
    let lines = text(&shown);
    assert!(lines.contains("[plugin.ruvi-harness.config.agents.claude]"));
    let line = r#"sites = ["api.anthropic.com", "platform.claude.com"]"#;
    assert!(lines.contains(line), "{lines}");
    assert!(!shown.rows.contains(&Row::Start(0)));
}

#[test]
fn an_account_shows_who_where_and_the_way_out() {
    let mut one = claude();
    one.account = Some(Account {
        name: Some("you@example.com\u{1b}[31m".to_owned()),
        plan: Some("max".to_owned()),
        ends_at: None,
    });
    let shown = screen(&[one], &Page::Agent(0), Some("still signed in"), None, None);
    let lines = text(&shown);
    for part in [
        "you@example.com",
        "Claude Max",
        "/data/sign-in",
        "still signed in",
    ] {
        assert!(lines.contains(part), "{lines}");
    }
    assert!(!lines.contains('\u{1b}') && !lines.contains("Sign-in ends"));
    assert!(shown.rows.contains(&Row::SignOut(0)));
    assert!(shown.rows.contains(&Row::Close));
    assert!(!shown.rows.contains(&Row::Back));
}

/// An agent's program may tell a moment; the day is enough.
#[test]
fn the_end_of_a_sign_in_is_a_day() {
    for ends in ["2027-06-01T00:00:00Z", "2027-06-01"] {
        let mut one = claude();
        one.account = Some(Account {
            ends_at: Some(ends.to_owned()),
            ..Account::default()
        });
        let lines = text(&screen(&[one], &Page::Agent(0), None, None, None));
        let line = lines.lines().find(|line| line.contains("Sign-in ends"));
        assert!(line.unwrap().trim_end().ends_with(" 2027-06-01"), "{lines}");
    }
}

#[test]
fn multiple_agents_show_back_on_agent_pages() {
    let mut signed = claude();
    signed.account = Some(Account {
        name: Some("me".to_owned()),
        ..Account::default()
    });
    let mut missing = claude();
    missing.agent = "codex".to_owned();
    missing.missing = Some(vec!["login.example.com".to_owned()]);
    let plain = claude();

    let pair = [signed, missing];
    let on_signed = screen(&pair, &Page::Agent(0), None, None, None);
    assert!(on_signed.rows.contains(&Row::Back));
    assert!(on_signed.rows.contains(&Row::Close));
    assert!(text(&on_signed).contains("Back") && text(&on_signed).contains("Close"));

    let on_missing = screen(&pair, &Page::Agent(1), None, None, None);
    assert!(on_missing.rows.contains(&Row::Back));
    assert!(on_missing.rows.contains(&Row::Close));

    let on_plain = screen(&[plain, claude()], &Page::Agent(0), None, None, None);
    assert!(on_plain.rows.contains(&Row::Back));
    assert!(on_plain.rows.contains(&Row::Close));
}

#[test]
fn signing_out_page_shows_loading_message_without_action_rows() {
    let shown = screen(&[claude()], &Page::SigningOut(0), None, None, None);
    assert_eq!(shown.title, "Sign out of Claude");
    let lines = text(&shown);
    assert!(lines.contains("Signing out of Claude"), "{lines}");
    assert!(lines.contains("Waiting for Claude Code"), "{lines}");
    assert!(shown.rows.iter().all(|row| *row == Row::Text));
}

/// Whole in one line, so Ruvi wraps it and copies it as one.
#[test]
fn the_address_is_shown_with_a_choice_that_copies_it() {
    let mut one = claude();
    one.paste_code = true;
    let address = format!("https://claude.com/{}", "a".repeat(200));
    let states = [
        Browser::Asking,
        Browser::Opened,
        Browser::Refused,
        Browser::Failed("no browser".to_owned()),
    ];
    for browser in states {
        for page in [Page::Waiting, Page::Code] {
            let page = page(0, browser.clone());
            let shown = screen(&[one.clone()], &page, None, Some(30), Some(&address));
            let copy = shown.copy.unwrap();
            let line: String = shown.lines[copy.text].iter().map(|s| &*s.text).collect();
            assert_eq!(line, address);
            assert_eq!(shown.rows[copy.text], Row::Text);
            let choice = copy.choice.unwrap();
            assert_eq!(shown.rows[choice], Row::Copy);
            assert_eq!(shown.lines[choice][0].text, "Copy the address");
        }
    }
    let waiting = Page::Waiting(0, Browser::NoPage);
    assert_eq!(screen(&[one], &waiting, None, None, None).copy, None);
}

#[test]
fn several_agents_are_listed() {
    let shown = screen(&[claude(), claude()], &Page::Agents, None, None, None);
    assert_eq!(&shown.rows[1..], [Row::Show(0), Row::Show(1)]);
    assert!(text(&shown).contains("not signed in"));
}

#[test]
fn a_long_path_loses_its_middle() {
    let path = Path::new("/data/share/ruvi/plugin-data/ruvi-harness/sign-in/agent-claude/kept");
    assert_eq!(
        short(path, PATH_COLUMNS),
        "/data/share/ruvi/…/agent-claude/kept"
    );
    assert_eq!(short(Path::new("/data/kept"), PATH_COLUMNS), "/data/kept");
}

#[test]
fn a_narrow_window_cuts_the_account_and_the_path() {
    let mut one = claude();
    one.account = Some(Account {
        name: Some("somebody.with.a.long.address@example.com".to_owned()),
        ..Account::default()
    });
    let lines = text(&screen(&[one], &Page::Agent(0), None, Some(30), None));
    assert!(lines.contains("Account        somebody.with.…"), "{lines}");
    assert!(lines.contains("Kept in        …"), "{lines}");
    let facts = lines.lines().take_while(|line| !line.starts_with("Sign"));
    assert!(facts.map(crate::fit::width).all(|columns| columns <= 30));
}

#[test]
fn a_code_can_be_pasted_when_the_driver_takes_one() {
    let mut one = claude();
    let waiting = Page::Waiting(0, Browser::Opened);
    let shown = screen(&[one.clone()], &waiting, None, None, None);
    assert!(!shown.rows.contains(&Row::PasteCode(0)));

    one.paste_code = true;
    let shown = screen(&[one.clone()], &waiting, None, None, None);
    assert!(shown.rows.contains(&Row::PasteCode(0)));
    assert_eq!(shown.field, None);

    let code = Page::Code(0, Browser::Opened);
    let shown = screen(&[one.clone()], &code, None, None, None);
    assert_eq!(shown.title, "Sign in to Claude with a code");
    // The field goes under the three steps, above the choices.
    let at = shown.field.unwrap();
    let above: String = text(&shown).lines().take(at).collect::<Vec<_>>().join("\n");
    assert!(
        above.contains("3. Paste it here and press Enter."),
        "{above}"
    );
    let below = [Row::Text, Row::OpenAgain, Row::Close];
    assert_eq!(&shown.rows[at..], below);

    let shown = screen(&[one], &Page::Checking(0), None, None, None);
    assert_eq!(shown.field, None);
    assert!(
        text(&shown).contains("Checking the code"),
        "{}",
        text(&shown)
    );
}
