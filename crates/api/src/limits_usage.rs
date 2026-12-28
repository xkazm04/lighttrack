//! `GET /v1/limits/usage` — rolling usage broken down by one scope dimension.
//!
//! The question `/v1/limits/status` cannot answer: *who* is spending. Status reports one number per
//! **rule**, so until a rule existed there was nothing to look at, and once one breached the only
//! place naming a contributor was the alert payload — which requires a configured alert channel and,
//! for keys and customers, cannot be produced from the model/use-case rollups at all.
//!
//! This surface is the pre-breach and post-breach answer in one shape: per dimension value, the
//! rolling usage over a window, plus every scoped rule that currently binds that value and where it
//! stands. Read-only, project-scoped by the same guard as every other read.
//!
//! Backends that haven't ported the grouped query answer 501 `unsupported` (never an empty list —
//! "nobody spent anything" is exactly the wrong thing to say to an operator mid-incident).

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    Json,
};
use lighttrack_core::time::Timestamp;
use serde::{Deserialize, Serialize};

use lighttrack_core::{ApiKey, LimitScope, LimitStatus, LimitWindow};
use lighttrack_store::{ScopeUsage, StoreError, Usage};

use crate::error::ApiError;
use crate::guards::{authenticate, ensure_can_admin, resolve_read_project};
use crate::state::{spawn_db, AppState};

/// Cap on returned rows, so a project with a long tail of customers can't produce an unbounded body.
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 200;

#[derive(Deserialize)]
pub(crate) struct UsageParams {
    project: Option<String>,
    /// The scope dimension to group by: `api_key` (default) | `customer` | `model` | `provider` |
    /// `name`.
    by: Option<String>,
    /// Rolling window: `hour` | `day` (default) | `month`.
    window: Option<String>,
    limit: Option<usize>,
}

#[derive(Serialize)]
pub(crate) struct UsageByScopeResp {
    project_id: String,
    by: String,
    window: LimitWindow,
    since: Timestamp,
    /// Project-wide totals over the same window, so a row's share is checkable against the whole.
    total: Usage,
    entries: Vec<ScopeEntry>,
    /// Present when the breakdown was truncated to `limit` rows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
}

#[derive(Serialize)]
pub(crate) struct ScopeEntry {
    /// The dimension value — for `api_key`, the opaque key **id**. `None` is traffic carrying no
    /// value on this dimension (unnamed calls, untagged customers, or events written by an admin/dev
    /// principal, which is not a key and is never attributed to one).
    value: Option<String>,
    /// Human-recognizable name for the value, when the server can resolve one *and* the caller is an
    /// admin. For `api_key` that is the key's name and its non-secret prefix. Project-key callers get
    /// the id only — a key should not be handed a roster of its siblings.
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(flatten)]
    usage: Usage,
    /// This value's share of the window's cost, in percent (0 when the window has no cost).
    cost_share_pct: f64,
    /// Every enabled rule scoped to *this* value, evaluated against *this* value's usage. Empty when
    /// no rule binds it — which is the normal state before an operator writes one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rules: Vec<LimitStatus>,
}

/// Parse the `window` query param, defaulting to `day`. The accepted set and the error's expected
/// list both come from the enum, so a new window cannot be silently rejected here.
fn parse_window(s: Option<&str>) -> Result<LimitWindow, ApiError> {
    let raw = s.unwrap_or(LimitWindow::default().as_str());
    LimitWindow::from_wire(raw).ok_or_else(|| {
        let expected = LimitWindow::ALL
            .iter()
            .map(|w| w.as_str())
            .collect::<Vec<_>>()
            .join("|");
        ApiError::bad_request(format!("unknown window '{raw}' (expected {expected})"))
    })
}

pub(crate) async fn usage_by_scope(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<UsageParams>,
) -> Result<Json<UsageByScopeResp>, ApiError> {
    let p = authenticate(&st, &headers).await?;
    let project = resolve_read_project(&p, q.project.as_deref())?
        .ok_or_else(|| ApiError::bad_request("project is required"))?;
    let by = q.by.clone().unwrap_or_else(|| "api_key".to_string());
    if !LimitScope::KINDS.contains(&by.as_str()) {
        return Err(ApiError::bad_request(format!(
            "unknown dimension '{by}' (expected one of {})",
            LimitScope::KINDS.join("|")
        )));
    }
    let window = parse_window(q.window.as_deref())?;
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let may_label = ensure_can_admin(&p).is_ok();

    let now = Timestamp::now();
    let since = window.since(now);
    let store = st.store.clone();
    let (pid, kind) = (project.clone(), by.clone());
    // One blocking hop: the grouped usage, the project total, the rules (with their revenue-share
    // thresholds resolved), and (for admins asking about keys) the key roster used purely for labels.
    let (rows, total, rules, resolved, keys) = spawn_db(move || {
        let rows = store.usage_by_scope(&pid, since, &kind)?;
        let total = store.usage_since(&pid, since)?;
        let rules = store.list_limit_rules(&pid, true)?;
        // The same resolution `/v1/limits/status` and admission run: this surface used to evaluate a
        // revenue-share rule unresolved, so a `{"pct": 80}` key cap read as inert (threshold ∞,
        // basis unknown) here while the status page showed the figure it was actually enforcing.
        let resolved = lighttrack_store::resolve_thresholds(&rules, now, |s, u| {
            match store.list_revenue_events(lighttrack_store::Scope::Project(&pid), s, u) {
                Err(StoreError::Unsupported(_)) => Ok(Vec::new()),
                other => other,
            }
        })?;
        // Labels are a nicety: an unported backend (`Unsupported`) simply yields none.
        let keys: Vec<ApiKey> = if may_label && kind == "api_key" {
            store.list_api_keys(&pid).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok::<_, StoreError>((rows, total, rules, resolved, keys))
    })
    .await?;
    let resolve = lighttrack_store::resolver(&resolved);

    Ok(Json(compose(
        project, by, window, since, now, total, rows, &rules, &resolve, &keys, limit,
    )))
}

/// Pure shaping of the response: rank by cost, truncate, attach labels, and evaluate each value's
/// scoped rules against its own usage. Split from I/O so the ranking/rule-matching is unit-tested.
#[allow(clippy::too_many_arguments)]
fn compose(
    project: String,
    by: String,
    window: LimitWindow,
    since: Timestamp,
    now: Timestamp,
    total: Usage,
    mut rows: Vec<ScopeUsage>,
    rules: &[lighttrack_core::LimitRule],
    resolve: &dyn Fn(&lighttrack_core::LimitRule) -> (f64, lighttrack_core::ThresholdBasis),
    keys: &[ApiKey],
    limit: usize,
) -> UsageByScopeResp {
    rows.sort_by(|a, b| {
        b.usage
            .cost_for_limits()
            .partial_cmp(&a.usage.cost_for_limits())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.usage.calls.cmp(&a.usage.calls))
            // Final deterministic tiebreaker on the unique scope value: without it, rows tied on
            // (cost, calls) keep the store's implementation-defined order, so which of two exactly-
            // tied scopes is dropped at the `truncate(limit)` boundary varies across identical
            // requests. `value` is the row's unique dimension key, so this makes truncation stable.
            .then_with(|| a.value.cmp(&b.value))
    });
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    let total_cost = total.cost_for_limits();

    let entries = rows
        .into_iter()
        .map(|r| {
            let label = r.value.as_deref().and_then(|v| {
                keys.iter()
                    .find(|k| k.id == v)
                    .map(|k| format!("{} ({})", k.name, k.prefix))
            });
            // A rule binds this row when it is active, scoped to this dimension AND this value.
            // Evaluated against the row's own usage with its threshold already resolved — the same
            // evaluator and the same resolution `/v1/limits/status` uses, so the two surfaces can't
            // disagree about where a per-key cap stands. An expired policy rule is inert there too.
            let rules = rules
                .iter()
                .filter(|rule| rule.is_active_at(now))
                .filter(|rule| {
                    rule.scope
                        .as_ref()
                        .is_some_and(|s| scope_binds_row(s, &by, r.value.as_deref()))
                })
                .map(|rule| {
                    let (threshold, basis) = resolve(rule);
                    lighttrack_store::evaluate_rule_resolved_at(
                        rule, &r.usage, threshold, basis, now,
                    )
                })
                .collect();
            ScopeEntry {
                cost_share_pct: if total_cost > 0.0 {
                    r.usage.cost_for_limits() / total_cost * 100.0
                } else {
                    0.0
                },
                value: r.value,
                label,
                usage: r.usage,
                rules,
            }
        })
        .collect();

    UsageByScopeResp {
        project_id: project,
        by,
        window,
        since,
        total,
        entries,
        truncated,
    }
}

/// Does a rule's scope bind one row of the `by=<dimension>` breakdown?
///
/// The dimension has to match, and then the row's value has to be *inside* the scope — which is
/// not the same question as string equality for a `Model` scope, whose membership is the canonical
/// family (`LimitScope::matches`). Deciding it with `==` here is how the one surface built to
/// answer "which caps bind this spend" came to say "none" for a `gpt-4o-2024-08-06` row under a
/// `gpt-4o` cap, while the gate was rejecting exactly that traffic.
///
/// The breakdown row carries only its own dimension value, so the family fold is asked with no
/// provider. `ModelId::family` does not depend on the provider (only `ModelId::provider` does), so
/// both sides of the comparison are canonicalized identically and the answer is the gate's.
fn scope_binds_row(scope: &LimitScope, by: &str, value: Option<&str>) -> bool {
    if scope.kind_str() != by {
        return false;
    }
    match (scope, value) {
        (LimitScope::Model(_), Some(model)) => scope.matches_model_row("", model),
        _ => Some(scope.value()) == value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lighttrack_core::{LimitAction, LimitMetric, LimitRule};

    fn usage(cost: f64, calls: i64) -> Usage {
        Usage {
            cost_usd: cost,
            calls,
            tokens: calls * 10,
            ..Default::default()
        }
    }

    fn row(value: Option<&str>, cost: f64, calls: i64) -> ScopeUsage {
        ScopeUsage {
            value: value.map(str::to_string),
            usage: usage(cost, calls),
        }
    }

    fn key_rule(id: &str, key: &str, threshold: f64) -> LimitRule {
        use lighttrack_core::Threshold;
        LimitRule {
            id: id.into(),
            project_id: "p".into(),
            metric: LimitMetric::CostUsd,
            window: LimitWindow::Day,
            threshold: Threshold::Fixed(threshold),
            action: LimitAction::Block,
            enabled: true,
            warn_at: None,
            scope: Some(LimitScope::ApiKey(key.into())),
            escalation: None,
            escalated_until: None,
            origin: None,
            expires_at: None,
        }
    }

    fn resp(
        rows: Vec<ScopeUsage>,
        rules: &[LimitRule],
        keys: &[ApiKey],
        limit: usize,
    ) -> UsageByScopeResp {
        let total = usage(
            rows.iter().map(|r| r.usage.cost_usd).sum(),
            rows.iter().map(|r| r.usage.calls).sum(),
        );
        compose(
            "p".into(),
            "api_key".into(),
            LimitWindow::Day,
            Timestamp::now(),
            Timestamp::now(),
            total,
            rows,
            rules,
            &|r: &LimitRule| r.threshold.resolve(None),
            keys,
            limit,
        )
    }

    /// The status page skips an expired policy rule; this surface must too, or a key page shows a
    /// cap that no longer enforces anything.
    #[test]
    fn an_expired_policy_rule_does_not_bind_a_row() {
        let live = key_rule("r-live", "k", 5.0);
        let expired = LimitRule {
            expires_at: Some(Timestamp::now() - lighttrack_core::time::Duration::hours(1)),
            ..key_rule("r-expired", "k", 1.0)
        };
        let r = resp(vec![row(Some("k"), 6.0, 2)], &[live, expired], &[], 10);
        let ids: Vec<&str> = r.entries[0]
            .rules
            .iter()
            .map(|s| s.rule_id.as_str())
            .collect();
        assert_eq!(ids, vec!["r-live"]);
    }

    #[test]
    fn ranks_by_cost_and_computes_shares() {
        let r = resp(
            vec![
                row(Some("k-small"), 1.0, 1),
                row(Some("k-big"), 9.0, 3),
                row(None, 0.0, 0),
            ],
            &[],
            &[],
            10,
        );
        assert_eq!(r.entries[0].value.as_deref(), Some("k-big"));
        assert!((r.entries[0].cost_share_pct - 90.0).abs() < 1e-9);
        assert!((r.entries[1].cost_share_pct - 10.0).abs() < 1e-9);
        // Unattributed traffic is a row, not a silent omission.
        assert_eq!(r.entries[2].value, None);
        assert!(!r.truncated);
    }

    #[test]
    fn attaches_only_the_rules_scoped_to_that_very_value() {
        let rules = vec![
            key_rule("r-staging", "k-staging", 5.0),
            key_rule("r-prod", "k-prod", 500.0),
            // A model-scoped rule shares no dimension with an api_key breakdown.
            LimitRule {
                scope: Some(LimitScope::Model("gpt-4o".into())),
                ..key_rule("r-model", "x", 1.0)
            },
            // An unscoped project rule binds no single key.
            LimitRule {
                scope: None,
                ..key_rule("r-all", "x", 1.0)
            },
        ];
        let r = resp(
            vec![row(Some("k-staging"), 6.0, 2), row(Some("k-prod"), 3.0, 1)],
            &rules,
            &[],
            10,
        );
        let staging = &r.entries[0];
        assert_eq!(staging.value.as_deref(), Some("k-staging"));
        assert_eq!(staging.rules.len(), 1);
        assert_eq!(staging.rules[0].rule_id, "r-staging");
        assert!(
            staging.rules[0].breached,
            "$6 of a $5 key budget is a breach, named per key"
        );
        let prod = &r.entries[1];
        assert_eq!(prod.rules.len(), 1);
        assert!(
            !prod.rules[0].breached,
            "the prod key is nowhere near its own, larger budget"
        );
    }

    #[test]
    fn labels_are_resolved_only_from_the_supplied_roster() {
        let keys = vec![ApiKey {
            id: "k-staging".into(),
            project_id: "p".into(),
            name: "staging".into(),
            prefix: "ab12cd".into(),
            key_hash: "salt:deadbeef".into(),
            created_at: Timestamp::now(),
            last_used_at: None,
            revoked: false,
            scopes: lighttrack_core::default_scopes(),
            expires_at: None,
        }];
        let r = resp(
            vec![row(Some("k-staging"), 1.0, 1), row(Some("k-gone"), 1.0, 1)],
            &[],
            &keys,
            10,
        );
        // Rows are tied on (cost, calls); the deterministic value tiebreaker orders them by scope
        // value, so resolve by value rather than by a now-fixed index.
        let staging = r
            .entries
            .iter()
            .find(|e| e.value.as_deref() == Some("k-staging"))
            .expect("staging row present");
        assert_eq!(staging.label.as_deref(), Some("staging (ab12cd)"));
        let gone = r
            .entries
            .iter()
            .find(|e| e.value.as_deref() == Some("k-gone"))
            .expect("unknown-id row present");
        assert_eq!(gone.label, None, "an unknown id gets no invented label");
        // The stored hash is never anywhere in the payload — the label is name + non-secret prefix.
        let body = serde_json::to_string(&r).unwrap();
        assert!(
            !body.contains("deadbeef"),
            "key material must never reach this surface"
        );
        assert!(!body.contains("key_hash"));
    }

    #[test]
    fn truncation_is_reported_rather_than_silent() {
        let rows = (0..5)
            .map(|i| row(Some(&format!("k{i}")), i as f64, 1))
            .collect();
        let r = resp(rows, &[], &[], 2);
        assert_eq!(r.entries.len(), 2);
        assert!(r.truncated);
    }

    #[test]
    fn truncation_boundary_is_deterministic_under_ties() {
        // Two scopes tied on (cost, calls); only one survives limit=1. Which one must NOT depend on
        // the order the store handed them to us — otherwise identical requests drop different rows.
        let forward = resp(
            vec![row(Some("k-b"), 5.0, 2), row(Some("k-a"), 5.0, 2)],
            &[],
            &[],
            1,
        );
        let reversed = resp(
            vec![row(Some("k-a"), 5.0, 2), row(Some("k-b"), 5.0, 2)],
            &[],
            &[],
            1,
        );
        assert!(forward.truncated && reversed.truncated);
        assert_eq!(forward.entries.len(), 1);
        assert_eq!(reversed.entries.len(), 1);
        // Order-independent survivor, and it is the value-sorted one ("k-a" < "k-b").
        assert_eq!(forward.entries[0].value.as_deref(), Some("k-a"));
        assert_eq!(
            forward.entries[0].value, reversed.entries[0].value,
            "the surviving scope at the truncation boundary must not depend on store row order"
        );
    }
}
