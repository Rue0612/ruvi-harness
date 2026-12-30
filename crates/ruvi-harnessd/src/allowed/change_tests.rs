use super::*;

fn file(text: &str) -> Named {
    Named::File(text.to_owned())
}

/// The change as text: ` same`, `+added`, `-removed` and `@skipped`.
fn shown(old: &str, new: &str) -> Vec<String> {
    let change = between("gen.sh", Some(&file(old)), &file(new));
    let line = |line: &Line| match line {
        Line::Same(text) => format!(" {text}"),
        Line::Added(text) => format!("+{text}"),
        Line::Removed(text) => format!("-{text}"),
        Line::Skipped(count) => format!("@{count}"),
    };
    change.lines.iter().map(line).collect()
}

#[test]
fn a_change_shows_with_the_lines_around_it() {
    let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let new = old.replace("5\n", "five\nand more\n");
    let lines = [
        "@1",
        " 2",
        " 3",
        " 4",
        "-5",
        "+five",
        "+and more",
        " 6",
        " 7",
        " 8",
        "@2",
    ];
    assert_eq!(shown(old, &new), lines);
    assert_eq!(shown("a\nb\nc", "b\nc\nd"), ["-a", " b", " c", "+d"]);
}

/// Nothing that differs can stay unseen.
#[test]
fn the_smallest_changes_show() {
    assert_eq!(shown("a\n", "a"), [" a", "-"]);
    assert_eq!(shown("a", "a\r"), ["-a", "+a\r"]);
    assert_eq!(shown("a", "a "), ["-a", "+a "]);
    assert_eq!(shown("", "a"), ["-", "+a"]);
}

/// Both texts can be put together again from what the user reads.
#[test]
fn a_change_is_whole() {
    let old = "a\nb\na\nc\nb\nb\na\n";
    for new in ["", "c\nb\na\n", "x\na\nb\nb\nc\n", "a\na\na\na", old] {
        let (old, new): (Vec<_>, Vec<_>) = (old.split('\n').collect(), new.split('\n').collect());
        let (mut was, mut now) = (Vec::new(), Vec::new());
        for line in compare(&old, &new) {
            match line {
                Line::Same(text) => {
                    was.push(text.clone());
                    now.push(text);
                }
                Line::Removed(text) => was.push(text),
                Line::Added(text) => now.push(text),
                Line::Skipped(_) => panic!("nothing is left out yet"),
            }
        }
        assert_eq!((was, now), (owned(&old), owned(&new)));
    }
}

fn owned(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn a_file_that_comes_or_goes_shows_whole() {
    let new = between("gen.sh", Some(&Named::Missing), &file("a\nb"));
    assert_eq!((new.was, new.now), (Kind::Missing, Kind::File));
    let added = ["a", "b"].map(|line| Line::Added(line.to_owned()));
    assert_eq!(new.lines, added);
    assert_eq!(between("gen.sh", None, &file("a\nb")).was, Kind::Other);

    let gone = between("gen.sh", Some(&file("a")), &Named::Directory);
    assert_eq!((gone.was, gone.now), (Kind::File, Kind::Directory));
    assert_eq!(gone.lines, [Line::Removed("a".to_owned())]);
}

/// More than fits is never cut: it can't be allowed.
#[test]
fn a_change_that_is_too_long_does_not_fit() {
    let change = |text: &str| [between("gen.sh", Some(&Named::Missing), &file(text))];
    assert!(fits(&change(&"a\n".repeat(MAX_LINES - 1))));
    assert!(!fits(&change(&"a\n".repeat(MAX_LINES))));
    assert!(!fits(&change(&"a".repeat(MAX_BYTES + 1))));
}

/// Two long files that share nothing are not compared line by line.
#[test]
fn a_long_change_takes_no_long_time() {
    let (old, new) = ("a\n".repeat(100_000), "b\n".repeat(100_000));
    let change = between("gen.sh", Some(&file(&old)), &file(&new));
    assert_eq!(change.lines.len(), 200_001);
}
