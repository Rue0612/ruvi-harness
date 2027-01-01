use super::check::MAX_TASKS;
use super::{MAX_ROADMAP_BYTES, Problem, Roadmap, RoadmapError, Source, Status};

fn read(text: &str) -> Roadmap {
    Roadmap::from_toml(text).unwrap()
}

/// One task for each `(number, needs)`.
fn tasks(all: &[(&str, &[&str])]) -> Roadmap {
    let text = all.iter().map(|(number, needs)| {
        format!("[[task]]\nnumber = \"{number}\"\nname = \"n\"\nneeds = {needs:?}\n")
    });
    read(&text.collect::<String>())
}

#[test]
fn the_example_passes_and_says_what_can_start() {
    let example = read(Roadmap::EXAMPLE);
    assert_eq!(example.check(), []);
    let statuses = [Status::Doing, Status::Waits, Status::Free];
    assert_eq!(example.statuses(), statuses);
    let source = Source {
        service: "jira".to_owned(),
        id: "RUVI-12".to_owned(),
    };
    assert_eq!(example.tasks[2].source, Some(source));
}

#[test]
fn a_task_is_free_once_all_it_needs_is_done() {
    let text = Roadmap::EXAMPLE.replace("\"doing\"", "\"done\"");
    assert_eq!(read(&text).statuses()[1], Status::Free);
    let review = Roadmap::EXAMPLE.replace("\"doing\"", "\"review\"");
    assert_eq!(read(&review).statuses()[1], Status::Waits);
}

#[test]
fn a_need_may_be_an_id() {
    let by_id = read(&Roadmap::EXAMPLE.replace("[\"T8.1\"]", "[\"k3f9\"]"));
    assert_eq!(by_id.check(), []);
    assert_eq!(by_id.statuses()[1], Status::Waits);
}

#[test]
fn what_is_written_reads_the_same() {
    let example = read(Roadmap::EXAMPLE);
    assert_eq!(read(&example.to_toml().unwrap()), example);
    assert_eq!(read(""), Roadmap::default());
    assert_eq!(read(&Roadmap::default().to_toml().unwrap()).tasks, []);
}

#[test]
fn only_missing_ids_are_filled_and_none_twice() {
    let mut example = read(Roadmap::EXAMPLE);
    // A number counts too: `needs` could mean either.
    let mut random = ["k3f9", "T8.2", "a", "a", "b"].into_iter();
    example.fill_ids(|| random.next().unwrap().to_owned());
    let ids: Vec<_> = example.tasks.iter().map(|t| t.id.as_deref()).collect();
    assert_eq!(ids, [Some("k3f9"), Some("a"), Some("b")]);
    assert_eq!(example.check(), []);
}

#[test]
fn a_circle_is_found_at_a_task_in_it() {
    let round = tasks(&[("a", &["b"]), ("b", &["c"]), ("c", &["b"]), ("d", &[])]);
    let [Problem::Circle(at)] = round.check()[..] else {
        panic!("{:?}", round.check());
    };
    assert!([2, 3].contains(&at), "task 1 only waits for the circle");
    assert_eq!(tasks(&[("a", &["a"])]).check(), [Problem::Circle(1)]);
    let shared = tasks(&[("a", &["b", "c"]), ("b", &["d"]), ("c", &["d"]), ("d", &[])]);
    assert_eq!(shared.check(), []);
}

#[test]
fn every_problem_is_found_at_once() {
    let source = "source = { service = \"jira\", id = \"1\" }";
    let text = format!(
        "[[task]]\nnumber = \"a\"\nname = \"two\\nlines\"\n{source}\n\
         [[task]]\nid = \"a\"\nname = \" \"\nneeds = [\"gone\"]\n{source}\n"
    );
    let limit = 200;
    let name = |task| Problem::Text {
        task,
        what: "name",
        limit,
    };
    let expected = [
        name(1),
        name(2),
        Problem::SameName {
            task: 2,
            name: "a".to_owned(),
        },
        Problem::SameSource(2),
        Problem::Unknown {
            task: 2,
            need: "gone".to_owned(),
        },
    ];
    assert_eq!(read(&text).check(), expected);
}

#[test]
fn what_is_too_big_or_not_the_format_is_refused() {
    let long = "#".repeat(MAX_ROADMAP_BYTES + 1);
    let long = Roadmap::from_toml(&long);
    assert!(matches!(long, Err(RoadmapError::TooLong(_))));
    for text in [
        "[[task]]",
        "[[task]]\nname = \"n\"\nstate = \"free\"",
        "x = 1",
    ] {
        let read = Roadmap::from_toml(text);
        assert!(matches!(read, Err(RoadmapError::Format(_))), "{text}");
    }
    let many = read(&"[[task]]\nname = \"n\"\n".repeat(MAX_TASKS + 1));
    assert_eq!(many.check(), [Problem::TooManyTasks(MAX_TASKS + 1)]);
}
