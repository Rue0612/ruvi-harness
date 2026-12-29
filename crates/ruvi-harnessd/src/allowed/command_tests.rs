use super::*;

fn words(text: &str) -> Vec<String> {
    let command = ExactCommand::parse(text).unwrap_or_else(|err| panic!("{text}: {err}"));
    let mut words = vec![command.program().to_owned()];
    words.extend_from_slice(command.args());
    words
}

fn refused(text: &str) -> CommandError {
    ExactCommand::parse(text).expect_err(text)
}

#[test]
fn a_command_is_a_program_and_its_arguments() {
    assert_eq!(words("  typos   docs/ "), ["typos", "docs/"]);
    assert_eq!(words("./scripts/gen.sh"), ["./scripts/gen.sh"]);
    assert_eq!(
        words("a 'b c' \"d  e\" f'g'h ''"),
        ["a", "b c", "d  e", "fgh", ""]
    );
    assert_eq!(words("rg 'a|b && $c' é"), ["rg", "a|b && $c", "é"]);
    assert_eq!(words("rg \"it's *\""), ["rg", "it's *"]);
}

/// What a shell would run in another way is refused, never passed on as text.
#[test]
fn what_only_a_shell_understands_is_refused() {
    let texts = [
        "a | b",
        "a && b",
        "a; b",
        "a > f",
        "a < f",
        "a $B",
        "a `b`",
        "a $(b)",
        "a *",
        "a ?",
        "a [b]",
        "a {b,c}",
        "a ~/b",
        "a \\ b",
        "a # b",
        "a !b",
        "a \"$B\"",
        "a \"`b`\"",
        "a \"\\b\"",
        "(a)",
        "a &",
    ];
    for text in texts {
        assert!(matches!(refused(text), CommandError::Shell(_)), "{text}");
    }
    assert_eq!(refused("a 'b"), CommandError::OpenQuote);
    assert_eq!(refused("a \"b'"), CommandError::OpenQuote);
    assert_eq!(refused("PATH=. a"), CommandError::Assignment);
}

/// The user reads the command to allow it, so nothing in it may be unseen.
#[test]
fn what_is_not_seen_is_refused() {
    for hidden in [
        '\n', '\r', '\t', '\0', '\u{1b}', '\u{200b}', '\u{202e}', '\u{a0}', '\u{3000}',
    ] {
        for text in [format!("a{hidden}b"), format!("a 'b{hidden}'")] {
            assert_eq!(refused(&text), CommandError::Hidden, "{text:?}");
        }
    }
}

#[test]
fn an_empty_or_endless_command_is_refused() {
    for text in ["", "   ", "''", "'' a"] {
        assert_eq!(refused(text), CommandError::Empty, "{text:?}");
    }
    assert!(ExactCommand::parse(&"a".repeat(MAX_COMMAND_BYTES)).is_ok());
    let long = "a".repeat(MAX_COMMAND_BYTES + 1);
    assert_eq!(refused(&long), CommandError::TooLong);
}

#[test]
fn every_word_that_can_be_a_path_is_watched() {
    let paths = |text| ExactCommand::parse(text).unwrap().paths().clone();
    let is = |text, wanted: &[&str]| {
        let wanted = wanted.iter().map(|path| (*path).to_owned()).collect();
        assert_eq!(paths(text), wanted, "{text}");
    };
    is("./scripts//gen.sh", &["scripts/gen.sh"]);
    is("typos docs/ .", &["docs"]);
    // A program without a `/` comes from the computer, never from the project.
    is("make test", &["test"]);
    is("a --config=./b.toml", &["--config=./b.toml", "b.toml"]);
}

/// A path that isn't watched could be a file of the agent's.
#[test]
fn a_path_that_can_not_be_watched_is_refused() {
    for text in ["/usr/bin/a", "a /home/b", "a --b=/home/c"] {
        assert!(matches!(refused(text), CommandError::Absolute(_)), "{text}");
    }
    for text in ["../a", "..", "a b/../../c", "a --b=../c", "a .."] {
        assert!(matches!(refused(text), CommandError::Outside(_)), "{text}");
    }
    for text in [
        "a .env",
        "a b/.env.local",
        "a .git/config",
        "a sub/.git/x",
        "a ./.claude/x",
        "a .cargo",
        "a --b=.envrc",
        "a .gitattributes",
        "a .ruvi",
        "a .mcp.json",
    ] {
        assert!(matches!(refused(text), CommandError::Guarded(_)), "{text}");
    }
    assert!(ExactCommand::parse("a .env.example HEAD..main").is_ok());
}

#[test]
fn quotes_and_spaces_do_not_make_another_command() {
    let parse = |text| ExactCommand::parse(text).unwrap();
    assert!(parse("a  'b'").is_same(&parse("a b")));
    assert!(!parse("a 'b c'").is_same(&parse("a b c")));
}
