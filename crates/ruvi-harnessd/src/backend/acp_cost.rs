//! The cost an ACP agent reports in `usage_update`, which is the session's
//! running total, turned into `usage` events of what was spent since the last
//! one (harness ADR `0008`). ACP gives no token counts.

use agent_client_protocol_schema::v1::Cost;

use super::AgentEvent;

/// The only currency the caps are written in.
const CURRENCY: &str = "USD";
/// Microdollars per US dollar.
const MICROS_PER_DOLLAR: f64 = 1_000_000.0;

/// The last total one session reported.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RunningCost {
    total_micros: u64,
}

impl RunningCost {
    /// The event for a reported `cost`; `None` when it is not a dollar amount.
    pub(super) fn usage_event(&mut self, cost: &Cost) -> Option<AgentEvent> {
        let total = micros(cost)?;
        // A total below the last one means the agent started over. A zero
        // keeps the total, so the next figure is not counted twice.
        let spent = total.checked_sub(self.total_micros).unwrap_or(total);
        let spent = if total == 0 {
            0
        } else {
            self.total_micros = total;
            spent
        };
        Some(AgentEvent::Usage {
            input_tokens: None,
            cached_input_tokens: None,
            output_tokens: None,
            cost_micros: Some(spent),
        })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is finite, non-negative and rounded; a larger one saturates"
)]
fn micros(cost: &Cost) -> Option<u64> {
    let usable = cost.currency == CURRENCY && cost.amount.is_finite() && cost.amount >= 0.0;
    usable.then(|| (cost.amount * MICROS_PER_DOLLAR).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spent(running: &mut RunningCost, amount: f64, currency: &str) -> Option<u64> {
        match running.usage_event(&Cost::new(amount, currency))? {
            AgentEvent::Usage { cost_micros, .. } => cost_micros,
            _ => None,
        }
    }

    /// ACP reports totals; only the growth is new spend, and a figure that
    /// cannot be compared with a dollar cap is not a report.
    #[test]
    fn totals_become_the_spend_since_the_last_report() {
        let mut running = RunningCost::default();
        assert_eq!(spent(&mut running, 0.25, "USD"), Some(250_000));
        assert_eq!(spent(&mut running, 1.0, "USD"), Some(750_000));
        assert_eq!(spent(&mut running, 0.0, "USD"), Some(0));
        assert_eq!(spent(&mut running, 1.5, "USD"), Some(500_000));
        assert_eq!(spent(&mut running, 0.5, "USD"), Some(500_000), "restart");
        assert_eq!(spent(&mut running, 9.0, "EUR"), None);
        assert_eq!(spent(&mut running, f64::NAN, "USD"), None);
        assert_eq!(spent(&mut running, -1.0, "USD"), None);
    }
}
