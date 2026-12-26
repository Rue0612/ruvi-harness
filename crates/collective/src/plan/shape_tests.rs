use super::check_tests::example;
use super::{Plan, Size, TeamSize};

/// A plan of tasks `a`, `b`… with these sizes, each after the tasks at
/// these places.
fn plan(tasks: &[(Size, &[usize])]) -> Plan {
    let mut plan = example();
    let task = plan.tasks[0].clone();
    let id = |at: usize| format!("task-{at}");
    plan.tasks = (0..)
        .zip(tasks)
        .map(|(at, (size, after))| {
            let mut task = task.clone();
            task.id = id(at);
            task.size = *size;
            task.after = after.iter().map(|at| id(*at)).collect();
            task
        })
        .collect();
    plan
}

fn fits(tasks: &[(Size, &[usize])]) -> (usize, TeamSize) {
    let shape = plan(tasks).shape();
    (shape.at_once, shape.fits)
}

#[test]
fn one_task_or_steps_in_a_row_are_for_one_agent() {
    use Size::{Large, Small};
    assert_eq!(fits(&[(Large, &[])]), (1, TeamSize::OneAgent));
    let row: &[(Size, &[usize])] = &[(Large, &[]), (Large, &[0]), (Small, &[1])];
    assert_eq!(fits(row), (1, TeamSize::OneAgent));
}

#[test]
fn one_large_task_with_small_ones_is_for_one_agent() {
    use Size::{Large, Small};
    let shape = plan(&[(Large, &[]), (Small, &[])]).shape();
    assert_eq!(shape.at_once, 2);
    assert_eq!(shape.speedup_percent, 125);
    assert_eq!(shape.fits, TeamSize::OneAgent);
}

#[test]
fn tasks_at_the_same_time_are_for_a_team() {
    use Size::Medium;
    let two: &[(Size, &[usize])] = &[(Medium, &[]), (Medium, &[])];
    assert_eq!(fits(two), (2, TeamSize::OneTeam));
    assert_eq!(
        fits(&[(Medium, &[] as &[usize]); 4]),
        (4, TeamSize::OneTeam)
    );
    assert_eq!(
        fits(&[(Medium, &[] as &[usize]); 5]),
        (5, TeamSize::SeveralTeams)
    );
}

#[test]
fn the_order_in_the_plan_does_not_matter() {
    use Size::Medium;
    // The last task goes first.
    let shape = plan(&[(Medium, &[1]), (Medium, &[2]), (Medium, &[])]).shape();
    assert_eq!((shape.at_once, shape.speedup_percent), (1, 100));
}

#[test]
fn a_needed_contract_does_not_make_a_task_wait() {
    // `show-tokens` starts from the signature: 3 of work in the time of 2.
    let shape = example().shape();
    assert_eq!((shape.at_once, shape.speedup_percent), (2, 150));
    assert_eq!(shape.fits, TeamSize::OneTeam);
}
