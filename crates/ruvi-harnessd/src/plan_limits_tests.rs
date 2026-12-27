use super::*;

const AGENT: &str = "claude";
const NOW: u64 = 1_000_000;
const HOUR: u64 = 3_600;
/// When the plan of these tests is used again.
const RENEWED: u64 = NOW + HOUR + LATER_SECS;

fn event(secs: Option<u64>, extra_usage: bool) -> QuotaExhaustedEvent {
    QuotaExhaustedEvent {
        provider_id: AGENT.to_owned(),
        reason: "You've hit your limit".to_owned(),
        retry_after_secs: secs,
        http_status: Some(429),
        recoverable: true,
        extra_usage,
    }
}

/// Plans of which one ran out at [`NOW`], for an hour.
fn out(extra_usage: bool) -> (tempfile::TempDir, PlanLimits) {
    let dir = tempfile::tempdir().unwrap();
    let plans = PlanLimits::new(dir.path());
    hit(&plans, NOW, extra_usage, false);
    (dir, plans)
}

fn hit(plans: &PlanLimits, now: u64, extra_usage: bool, had_extra: bool) {
    let left = (NOW + HOUR).saturating_sub(now);
    let when = (now, Some("at 15:24".to_owned()));
    plans.ran_out(AGENT, &event(Some(left), extra_usage), when, had_extra);
}

fn answer(plans: &PlanLimits) -> Option<Answer> {
    plans.all()[AGENT].answer
}

#[test]
fn nothing_costs_money_without_a_yes() {
    let (_dir, plans) = out(true);
    assert!(!plans.allows_extra(AGENT, NOW));
    assert!(plans.refusal(AGENT, NOW).is_some());
    for choice in [Answer::Wait, Answer::Stop] {
        plans.answer(AGENT, choice, NOW).unwrap();
        assert!(!plans.allows_extra(AGENT, NOW), "{choice:?}");
        assert!(plans.refusal(AGENT, NOW).is_some(), "{choice:?}");
    }
    assert!(plans.answer(AGENT, Answer::Now, NOW).is_err());
    assert_eq!(plans.refusal("other", NOW), None);
}

#[test]
fn a_yes_to_pay_ends_when_the_plan_renews() {
    let (_dir, plans) = out(true);
    plans.answer(AGENT, Answer::Extra, NOW).unwrap();
    assert!(plans.allows_extra(AGENT, NOW));
    assert_eq!(plans.refusal(AGENT, NOW), None);
    plans.worked(AGENT, NOW + 5, NOW + 9);
    assert!(plans.allows_extra(AGENT, NOW + 9), "it holds after a turn");
    assert!(!plans.allows_extra(AGENT, RENEWED));

    // The next plan that runs out is a new question.
    let when = (RENEWED + 9, None);
    plans.ran_out(AGENT, &event(Some(HOUR), true), when, false);
    assert_eq!(answer(&plans), None);
    assert!(plans.refusal(AGENT, RENEWED + 9).is_some());
}

#[test]
fn extra_usage_is_only_offered_with_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let plans = PlanLimits::new(dir.path());
    plans.ran_out(AGENT, &event(None, true), (NOW, None), false);
    assert!(!plans.all()[AGENT].extra_usage);
    assert!(plans.answer(AGENT, Answer::Extra, NOW).is_err());
    assert!(plans.answer(AGENT, Answer::Wait, NOW).is_err());
    assert!(plans.answer(AGENT, Answer::Now, NOW).is_ok());
}

#[test]
fn a_plan_without_extra_usage_has_none_to_choose() {
    let (_dir, plans) = out(false);
    assert!(plans.answer(AGENT, Answer::Extra, NOW).is_err());
    assert_eq!(plans.refusal(AGENT, NOW), None, "trying costs nothing");
}

#[test]
fn turns_that_end_later_do_not_ask_again() {
    let (_dir, plans) = out(true);
    plans.answer(AGENT, Answer::Wait, NOW).unwrap();
    hit(&plans, NOW + 1, true, false);
    assert_eq!(answer(&plans), Some(Answer::Wait));
    plans.answer(AGENT, Answer::Extra, NOW + 2).unwrap();
    hit(&plans, NOW + 3, true, false);
    assert_eq!(answer(&plans), Some(Answer::Extra));
}

#[test]
fn an_answer_that_did_not_help_is_asked_again() {
    let (_dir, plans) = out(true);
    plans.answer(AGENT, Answer::Extra, NOW).unwrap();
    hit(&plans, NOW + 1, false, true);
    assert_eq!(answer(&plans), None);
    plans.answer(AGENT, Answer::Now, NOW).unwrap();
    hit(&plans, NOW + 2, false, false);
    assert_eq!(answer(&plans), None);
}

#[test]
fn a_new_message_after_stop_asks_again() {
    let (_dir, plans) = out(true);
    plans.answer(AGENT, Answer::Stop, NOW).unwrap();
    assert!(plans.refusal(AGENT, NOW).is_some());
    assert_eq!(answer(&plans), None);
}

#[test]
fn a_plan_that_works_again_is_forgotten() {
    let (_dir, plans) = out(false);
    plans.worked(AGENT, NOW - 9, NOW + 1);
    assert!(plans.all().contains_key(AGENT), "that turn began before");
    plans.worked(AGENT, NOW + 1, NOW + 2);
    assert!(plans.all().is_empty());
}

#[test]
fn goals_go_on_once_with_the_answer() {
    let (_dir, plans) = out(false);
    assert!(plans.holds(AGENT, "goal-1"));
    assert!(plans.holds(AGENT, "goal-2"));
    let none = plans.answer(AGENT, Answer::Wait, NOW).unwrap();
    assert!(none.is_empty());
    assert!(plans.start_awaiting());
    assert!(!plans.start_awaiting(), "one thread is enough");
    assert_eq!(plans.renewed(NOW + HOUR).len(), 0, "clocks differ");
    let renewed = plans.renewed(RENEWED);
    let goals = ["goal-1", "goal-2"].map(str::to_owned).into();
    assert_eq!(renewed, [(AGENT.to_owned(), goals)]);
    assert_eq!(plans.renewed(RENEWED).len(), 0);
    assert!(!plans.keep_awaiting());
}

#[test]
fn a_daemon_that_starts_again_knows_them() {
    let (dir, plans) = out(true);
    assert!(plans.holds(AGENT, "goal-1"));
    plans.answer(AGENT, Answer::Wait, NOW).unwrap();
    let again = PlanLimits::new(dir.path());
    assert_eq!(again.all(), plans.all());
    assert!(again.start_awaiting());

    fs::write(dir.path().join(PLANS_FILE), "{").unwrap();
    assert!(PlanLimits::new(dir.path()).all().is_empty());
}
