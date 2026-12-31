use super::*;

/// `(number, stage, status, needs)` of each task.
fn rows(all: &[(&str, &str, &str, &[&str])]) -> Vec<Row> {
    let row = |(number, stage, status, needs): &(&str, &str, &str, &[&str])| {
        json!({ "task": { "id": format!("id-{number}"), "number": number,
            "name": format!("Do {number}"), "stage": stage, "needs": needs },
            "status": status })
    };
    let all: Vec<Value> = all.iter().map(row).collect();
    serde_json::from_value(json!(all)).unwrap()
}

fn node<'v>(flow: &'v Value, title: &str) -> &'v Value {
    let nodes = flow["nodes"].as_array().unwrap();
    nodes.iter().find(|node| node["title"] == title).unwrap()
}

fn text(line: &Value) -> String {
    let runs = line.as_array().unwrap().iter();
    runs.map(|run| run["text"].as_str().unwrap()).collect()
}

fn lines(node: &Value) -> Vec<String> {
    node["card"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(text)
        .collect()
}

fn linked(flow: &Value, from: &str, to: &str) -> bool {
    let (from, to) = (&node(flow, from)["id"], &node(flow, to)["id"]);
    let edges = flow["edges"].as_array().unwrap();
    edges
        .iter()
        .any(|edge| edge["from"] == *from && edge["to"] == *to)
}

#[test]
fn each_task_is_in_its_stage_and_its_column() {
    let flow = cards(
        "ruvi",
        &rows(&[
            ("T1", "Now", "doing", &[]),
            ("T2", "Now", "waits", &["T1", "T3"]),
            ("T3", "Later", "review", &[]),
            ("T4", "Later", "done", &[]),
        ]),
    );
    let columns: Vec<_> = flow["columns"].as_array().unwrap().iter().collect();
    let labels: Vec<_> = columns.iter().map(|column| &column["label"]).collect();
    assert_eq!(
        labels,
        ["Waits", "Can start", "Working", "Needs you", "Done"]
    );
    let styles: Vec<_> = columns.iter().map(|column| &column["style"]).collect();
    assert_eq!(styles, [MUTED, ACCENT, INFO, WARN, OK]);
    let waits = |title| node(&flow, title)["card"]["waits"] == true;
    assert!(waits("Do T3"));
    assert!(
        !waits("Do T1") && !waits("Later"),
        "only the card to answer"
    );
    let two = node(&flow, "Do T2");
    assert_eq!(two["group"], "Waits");
    assert_eq!(two["card"]["map"], "stage-0");
    assert_eq!(lines(two), ["nobody", "Needs: T1, T3"]);
    assert_eq!(lines(node(&flow, "Do T1")), ["nobody", "Then: T2"]);
    assert_eq!(node(&flow, "Do T3")["card"]["map"], "stage-1");
    // Beside what it needs there, and not beside a task of another stage.
    assert!(linked(&flow, "Do T1", "Do T2"));
    assert!(!linked(&flow, "Do T3", "Do T2"));
    assert_eq!(node(&flow, "ruvi")["group"], Value::Null, "map only");
    let said = "3 open · 1 working";
    assert_eq!(text(&flow["summary"]), said);
}

#[test]
fn an_empty_plan_offers_the_copy() {
    let flow = cards("ruvi", &[]);
    let plan = node(&flow, "ruvi");
    assert_eq!(lines(plan), ["No tasks yet"]);
    assert_eq!(plan["actions"][0]["id"], IMPORT);
}

/// Also with a stage for each task.
#[test]
fn the_largest_plan_fits_in_what_ruvi_takes() {
    let numbers: Vec<String> = (0..500).map(|n| format!("T{n}")).collect();
    let all: Vec<_> = numbers
        .iter()
        .map(|number| (number.as_str(), number.as_str(), "free", &[] as &[&str]))
        .collect();
    let flow = cards("ruvi", &rows(&all));
    let nodes = flow["nodes"].as_array().unwrap();
    assert!(nodes.len() <= MAX_CARDS, "{}", nodes.len());
    let ids: BTreeSet<_> = nodes.iter().map(|node| node["id"].as_str()).collect();
    assert_eq!(ids.len(), nodes.len());
    let said = text(&flow["summary"]);
    assert!(said.ends_with("not shown"), "{said}");
}

#[test]
fn all_the_text_of_a_task_is_there_to_read() {
    let rows = rows(&[("T2", "Now", "waits", &["T1", "T3"])]);
    let id = node(&cards("ruvi", &rows), "Do T2")["id"].clone();
    let texts = texts(&rows);
    assert_eq!(texts[id.as_str().unwrap()], "T2 Do T2 · needs T1, T3");
}
