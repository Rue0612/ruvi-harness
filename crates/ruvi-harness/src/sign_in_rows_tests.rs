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
    let shown = screen(&[claude()], &Page::Agent(0), None, None);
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
    let shown = screen(&[one], &Page::Agent(0), None, None);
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
    let shown = screen(&[one], &Page::Agent(0), Some("still signed in"), None);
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
}

#[test]
fn an_address_that_did_not_open_is_shown_whole() {
    let address = format!("https://claude.com/{}", "a".repeat(200));
    let browser = Browser::Failed("no browser".to_owned(), address.clone());
    let shown = screen(&[claude()], &Page::Waiting(0, browser), None, None);
    let joined = text(&shown).replace('\n', "");
    assert!(joined.contains(&address), "{joined}");
}

#[test]
fn several_agents_are_listed() {
    let shown = screen(&[claude(), claude()], &Page::Agents, None, None);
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
fn a_narrow_window_cuts_the_address_the_account_and_the_path() {
    let address = format!("https://example.com/{}", "a".repeat(80));
    let browser = Browser::Failed("no browser".to_owned(), address.clone());
    let shown = screen(&[claude()], &Page::Waiting(0, browser), None, Some(30));
    let lines = text(&shown);
    let parts: String = lines
        .lines()
        .skip_while(|line| !line.starts_with("https"))
        .take_while(|line| !line.is_empty())
        .inspect(|line| assert!(line.len() <= 30, "{line}"))
        .collect();
    assert_eq!(parts, address);

    let mut one = claude();
    one.account = Some(Account {
        name: Some("somebody.with.a.long.address@example.com".to_owned()),
        ..Account::default()
    });
    let lines = text(&screen(&[one], &Page::Agent(0), None, Some(30)));
    assert!(lines.contains("Account        somebody.with.…"), "{lines}");
    assert!(lines.contains("Kept in        …"), "{lines}");
    let facts = lines.lines().take_while(|line| !line.starts_with("Sign"));
    assert!(facts.map(crate::fit::width).all(|columns| columns <= 30));
}

#[test]
fn a_code_can_be_pasted_when_the_driver_takes_one() {
    let mut one = claude();
    let waiting = Page::Waiting(0, Browser::Opened);
    let shown = screen(&[one.clone()], &waiting, None, None);
    assert!(!shown.rows.contains(&Row::PasteCode(0)));

    one.paste_code = true;
    let shown = screen(&[one.clone()], &waiting, None, None);
    assert!(shown.rows.contains(&Row::PasteCode(0)));
    assert_eq!(shown.field, None);

    let code = Page::Code(0, Browser::Opened);
    let shown = screen(&[one.clone()], &code, None, None);
    assert_eq!(shown.title, "Sign in to Claude with a code");
    // The field goes under the three steps, above the choices.
    let at = shown.field.unwrap();
    let above: String = text(&shown).lines().take(at).collect::<Vec<_>>().join("\n");
    assert!(
        above.contains("3. Paste it here and press Enter."),
        "{above}"
    );
    let below = [Row::Text, Row::OpenAgain, Row::ShowAddress, Row::Close];
    assert_eq!(&shown.rows[at..], below);

    let shown = screen(&[one], &Page::Checking(0), None, None);
    assert_eq!(shown.field, None);
    assert!(
        text(&shown).contains("Checking the code"),
        "{}",
        text(&shown)
    );
}

/// Ruvi may say that it opened a page that never showed up.
#[test]
fn the_address_can_be_asked_for_when_the_browser_shows_nothing() {
    let mut one = claude();
    one.paste_code = true;
    for page in [Page::Waiting, Page::Code] {
        let shown = screen(&[one.clone()], &page(0, Browser::Opened), None, None);
        assert!(shown.rows.contains(&Row::ShowAddress), "{}", text(&shown));
        let asked = page(0, Browser::ByHand(ADDRESS.to_owned()));
        let shown = screen(&[one.clone()], &asked, None, None);
        assert!(text(&shown).contains(ADDRESS), "{}", text(&shown));
        assert!(!text(&shown).contains("did not open"), "{}", text(&shown));
        assert!(!shown.rows.contains(&Row::ShowAddress));
    }
}

const ADDRESS: &str = "https://claude.com/authorize?code=true";
