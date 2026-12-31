use super::check::MAX_TEXT_CHARS;
use super::{Decision, Problem, Roadmap, decision_number};

fn title(file: &str, start: &[u8]) -> String {
    Decision::from_file(file, start).unwrap().title
}

#[test]
fn only_a_markdown_file_that_begins_with_a_number_is_a_decision() {
    assert_eq!(decision_number("0107-the-plan.md"), Some("0107"));
    assert_eq!(decision_number("12345678-long.md"), Some("12345678"));
    for other in [
        "README.md",
        "0107.md",
        "0107-plan.txt",
        "0107-.md",
        "0107--_.md",
        "0107 plan.md",
        "123456789-too-long.md",
        "-a.md",
        "٠١-a.md",
        "0107-a\u{202e}b.md",
        "0107-a\nb.md",
        "0107-a b.md",
    ] {
        assert_eq!(decision_number(other), None, "{other:?}");
    }
}

#[test]
fn the_title_is_the_first_heading_without_its_number() {
    let file = "0107-a-name.md";
    for start in [
        "# 0107. The plan of a project\n\n# Not this",
        "---\nstatus: ok\n---\n\n# 0107: The plan of a project\r\n",
        "# 0107 - The [plan](x.md) of a `project`",
        "# The plan of a project",
        "# ADR 0107: The plan of a project",
        "# ADR-0107: The plan of a project",
    ] {
        assert_eq!(title(file, start.as_bytes()), "The plan of a project");
    }
    assert_eq!(title(file, b"# 2026 in review"), "2026 in review");
}

#[test]
fn without_a_heading_the_title_comes_from_the_name() {
    for start in [
        &b""[..],
        b"text",
        b"## 0107. Small",
        b"# 0107.",
        b"# \xff\xff",
    ] {
        assert_eq!(title("0107-a-short-name.md", start), "a short name");
    }
}

#[test]
fn a_long_title_is_cut() {
    let long = format!("# {}", "é".repeat(MAX_TEXT_CHARS + 1));
    let title = title("1-a.md", long.as_bytes());
    assert_eq!(title.chars().count(), MAX_TEXT_CHARS);
    assert!(title.ends_with('…'));
}

#[test]
fn a_task_may_have_the_number_of_a_decision() {
    let with = |adr: &str| Roadmap::from_toml(&format!("[[task]]\nname = \"n\"\nadr = \"{adr}\""));
    let plan = with("0107").unwrap();
    assert_eq!(plan.check(), []);
    assert_eq!(plan.tasks[0].adr.as_deref(), Some("0107"));
    assert_eq!(Roadmap::from_toml(&plan.to_toml().unwrap()).unwrap(), plan);
    for wrong in ["", "ADR 1", "0107-a.md", "123456789"] {
        assert_eq!(with(wrong).unwrap().check(), [Problem::Adr(1)], "{wrong}");
    }
}

#[test]
fn an_imported_task_gets_the_first_decision_it_links_to() {
    let text = "\
- [ ] One ([decision 0107](./docs/decisions/0107-a.md)), then ([0119](docs/decisions/0119-b.md))
- [ ] Two ([Ruvi 0116](https://example.com/docs/decisions/0116-c.md))
- [ ] Three ([all](./docs/decisions/README.md)), ([one](docs/decisions/0012-d.md#why))
- [ ] Four, in docs/decisions/0001-e.md
- [ ] Five ([open](./docs/decisions/0001-e.md
";
    let plan = Roadmap::from_markdown(text);
    assert_eq!(plan.check(), []);
    let adrs: Vec<_> = plan.tasks.iter().map(|task| task.adr.as_deref()).collect();
    assert_eq!(adrs, [Some("0107"), None, Some("0012"), None, None]);
}
