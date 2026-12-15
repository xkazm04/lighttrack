//! The cost basis a margin guardrail is decided and sized on.
//!
//! A limit rule enforces on **priced + imputed** cost over its own rolling window (`Usage::
//! cost_for_limits` in the store: stored cost plus, for each unpriced call, the mean cost of a priced
//! call in the same bucket). A margin row is the *floor* of that — unpriced calls contribute `$0.00`
//! — over the forecast lookback. A guardrail sized from the floor over the lookback and enforced on
//! the full figure over a longer window is born breached; this module puts both on one basis.

use std::collections::HashMap;

use crate::margin::{CostByDimension, MarginRow, UNATTRIBUTED};

/// How far above the steady burn a policy-sized threshold sits. A threshold equal to the scaled
/// burn is breached the instant the burn holds (`current >= threshold`), and a `Throttle` rule would
/// shed from the first call; this leaves room so the guardrail binds on growth, not on a steady
/// state.
pub const GUARDRAIL_HEADROOM: f64 = 1.25;

/// The margin picture re-based onto the enforcement cost basis.
#[derive(Debug, Clone, Default)]
pub struct GuardrailBasis {
    /// Rows whose `llm_cost_usd` is priced + imputed (and whose margin figures follow from it).
    pub rows: Vec<MarginRow>,
    /// Keys whose traffic is entirely unpriced: there is no priced call to impute from, so the
    /// enforcement path would call the cap unmeasurable. They are left out rather than given a
    /// threshold nobody can defend; a caller should name them.
    pub unmeasurable: Vec<String>,
}

/// Re-base `rows` onto priced + imputed cost using the unpriced-call counts in `costs`.
pub fn guardrail_basis(rows: &[MarginRow], costs: &[CostByDimension]) -> GuardrailBasis {
    // key -> (calls, unpriced calls, stored cost)
    let mut by_key: HashMap<String, (i64, i64, f64)> = HashMap::new();
    for c in costs {
        let key = c.key.clone().unwrap_or_else(|| UNATTRIBUTED.to_string());
        let e = by_key.entry(key).or_default();
        e.0 += c.calls;
        e.1 += c.unpriced_calls;
        e.2 += c.cost_usd;
    }
    let mut out = GuardrailBasis::default();
    for row in rows {
        let mut row = row.clone();
        if let Some(&(calls, unpriced, stored)) = by_key.get(&row.key) {
            let priced = calls - unpriced;
            if unpriced > 0 && priced <= 0 {
                out.unmeasurable.push(row.key);
                continue;
            }
            if unpriced > 0 {
                row.llm_cost_usd += (stored / priced as f64) * unpriced as f64;
                row.gross_margin_usd = row.revenue_usd - row.llm_cost_usd;
                row.margin_pct =
                    (row.revenue_usd > 0.0).then(|| row.gross_margin_usd / row.revenue_usd);
            }
        }
        out.rows.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, revenue: f64, cost: f64, calls: i64) -> MarginRow {
        MarginRow {
            key: key.into(),
            revenue_usd: revenue,
            llm_cost_usd: cost,
            gross_margin_usd: revenue - cost,
            margin_pct: (revenue > 0.0).then(|| (revenue - cost) / revenue),
            calls,
        }
    }

    fn cost(key: &str, calls: i64, unpriced: i64, usd: f64) -> CostByDimension {
        CostByDimension {
            key: Some(key.into()),
            calls,
            cost_usd: usd,
            unpriced_calls: unpriced,
        }
    }

    #[test]
    fn unpriced_calls_are_charged_at_the_mean_priced_call() {
        // 4 priced calls cost $8 (mean $2); 6 unpriced calls add $12 on the enforcement basis.
        let b = guardrail_basis(&[row("cus-a", 10.0, 8.0, 10)], &[cost("cus-a", 10, 6, 8.0)]);
        assert!((b.rows[0].llm_cost_usd - 20.0).abs() < 1e-9);
        assert!((b.rows[0].gross_margin_usd - -10.0).abs() < 1e-9);
        assert!((b.rows[0].margin_pct.unwrap() - -1.0).abs() < 1e-9);
    }

    #[test]
    fn a_fully_priced_row_is_untouched_and_an_all_unpriced_one_is_unmeasurable() {
        let b = guardrail_basis(
            &[row("ok", 5.0, 3.0, 3), row("blind", 0.0, 0.0, 4)],
            &[cost("ok", 3, 0, 3.0), cost("blind", 4, 4, 0.0)],
        );
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0].llm_cost_usd, 3.0);
        assert_eq!(b.unmeasurable, vec!["blind".to_string()]);
    }

    mod policy {
        use super::*;
        use crate::limits::{LimitAction, LimitRule};
        use crate::margin_policy::{
            evaluate_policies_over, MarginPolicy, PolicyAction, PolicyTrigger, RuleChange,
        };
        use crate::time::Timestamp;

        fn pol(min_cost_usd: f64) -> MarginPolicy {
            MarginPolicy {
                id: "pol".into(),
                project_id: "p".into(),
                trigger: PolicyTrigger::NegativeMargin,
                min_cost_usd,
                action: PolicyAction::Block,
                cooldown_secs: 0,
                expiry_secs: 86_400,
                enabled: true,
            }
        }

        fn created(changes: &[RuleChange]) -> LimitRule {
            match changes {
                [RuleChange::Create(r)] => (**r).clone(),
                other => panic!("expected one create, got {other:?}"),
            }
        }

        /// A steady burn over the 14-day lookback must not breach the 30-day rule at birth.
        #[test]
        fn a_guardrail_sized_from_the_lookback_is_not_breached_at_creation_for_a_steady_burn() {
            let now = Timestamp::now();
            // $2/day for 14 days.
            let rows = [row("cus-a", 0.0, 28.0, 140)];
            let rule = created(&evaluate_policies_over(
                &[pol(1.0)],
                &rows,
                &[],
                &[],
                now,
                14.0,
            ));
            let thr = rule.threshold.fixed().unwrap();
            assert!(
                (thr - 2.0 * 30.0 * GUARDRAIL_HEADROOM).abs() < 1e-9,
                "{thr}"
            );
            let steady_30d = 2.0 * 30.0;
            let st = rule.evaluate(steady_30d);
            assert!(!st.breached, "born breached: {st:?}");
            assert_eq!(rule.action, LimitAction::Block);
            assert!(!rule.evaluate(steady_30d * 1.2).breached, "inside headroom");
            assert!(
                rule.evaluate(steady_30d * 1.3).breached,
                "growth still binds"
            );
        }

        #[test]
        fn the_unattributed_bucket_never_becomes_a_customer_rule_and_a_stale_one_is_reaped() {
            let now = Timestamp::now();
            let rows = [
                row("unattributed", 0.0, 50.0, 10),
                row("cus-a", 0.0, 50.0, 10),
            ];
            let changes = evaluate_policies_over(&[pol(1.0)], &rows, &[], &[], now, 30.0);
            let rule = created(&changes);
            assert_eq!(rule.origin.as_deref(), Some("margin_policy:pol:cus-a"));

            let mut stale = rule.clone();
            stale.id = "old".into();
            stale.origin = Some("margin_policy:pol:unattributed".into());
            let changes = evaluate_policies_over(&[pol(1.0)], &rows, &[], &[stale], now, 30.0);
            assert!(
                changes.contains(&RuleChange::Delete("old".into())),
                "a pre-existing inert guardrail is withdrawn: {changes:?}"
            );
        }

        /// 1 priced call ($0.50) + 9 unpriced: the floor is under the $1 minimum, the enforcement
        /// basis ($5.00) is over it, so the policy fires only on the shared basis.
        #[test]
        fn a_customer_with_unpriced_traffic_is_covered_on_the_enforcement_basis() {
            let now = Timestamp::now();
            let floor = [row("cus-a", 0.0, 0.5, 10)];
            assert!(evaluate_policies_over(&[pol(1.0)], &floor, &[], &[], now, 30.0).is_empty());
            let basis = guardrail_basis(&floor, &[cost("cus-a", 10, 9, 0.5)]);
            assert!((basis.rows[0].llm_cost_usd - 5.0).abs() < 1e-9);
            let rule = created(&evaluate_policies_over(
                &[pol(1.0)],
                &basis.rows,
                &[],
                &[],
                now,
                30.0,
            ));
            assert!((rule.threshold.fixed().unwrap() - 5.0 * GUARDRAIL_HEADROOM).abs() < 1e-9);
        }
    }
}
