//! The proof on a mined case: the answer that was served **fails** it, and the reference passes.
//!
//! A case the broken answer already passes proves nothing — it would have been green the day the
//! failure shipped. So a mined case is only proposed with a proof when the policy's own comparator
//! ([`lighttrack_core::score_against_reference`], the function a derived label and a replay arm are
//! scored with) says the served answer does not match the reference, and a minimal answer built
//! from the reference does.
//!
//! A proof holds a policy name and two words. It never holds the answer.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use lighttrack_core::{compare, score_against_reference, CompareOp, OutcomePolicy, PolicyRule};

pub(crate) const FAIL: &str = "fail";
pub(crate) const PASS: &str = "pass";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Proof {
    /// `<policy>@v<n>`: the rule whose comparator both sides were scored with.
    pub(crate) policy: String,
    /// Always `fail`: an entry whose served answer passes is not proposed.
    pub(crate) served: String,
    /// Always `pass`: a reference that cannot satisfy its own comparators makes no case.
    pub(crate) reference: String,
    /// How many served answers to this input were checked and failed.
    pub(crate) served_answers: u32,
}

pub(crate) fn policy_name(p: &OutcomePolicy) -> String {
    format!("{}@v{}", p.name, p.version)
}

/// Does the served `output` fail against `reference` under the rule? `None` when the rule cannot
/// decide (no comparators, or the reference lacks a compared field).
pub(crate) fn served_fails(rule: &PolicyRule, output: &Value, reference: &Value) -> Option<bool> {
    score_against_reference(rule, output, reference)
        .ok()
        .map(|pass| !pass)
}

/// Does an answer built from the reference pass the rule's comparators against it?
pub(crate) fn reference_passes(rule: &PolicyRule, reference: &Value) -> bool {
    witness(rule, reference)
        .is_some_and(|w| compare(&rule.reference, &w, reference).unwrap_or(false))
}

/// The smallest answer the reference describes: each compared field set to the value the
/// reference names for it (the first member, for a membership test).
fn witness(rule: &PolicyRule, reference: &Value) -> Option<Value> {
    let mut answer = Value::Null;
    for c in &rule.reference {
        let want = reference.pointer(&c.ref_ptr)?;
        let value = match (c.op, want) {
            (CompareOp::MemberOf, Value::Array(items)) => items.first()?.clone(),
            (_, v) => v.clone(),
        };
        set(&mut answer, &c.answer_ptr, value)?;
    }
    Some(answer)
}

/// Write `value` at JSON pointer `ptr`, creating objects on the way. `None` when the path runs
/// through something that is already not an object.
fn set(doc: &mut Value, ptr: &str, value: Value) -> Option<()> {
    if ptr.is_empty() {
        *doc = value;
        return Some(());
    }
    let mut here = doc;
    let tokens: Vec<String> = ptr
        .strip_prefix('/')?
        .split('/')
        .map(|t| t.replace("~1", "/").replace("~0", "~"))
        .collect();
    let (last, path) = tokens.split_last()?;
    for t in path {
        if here.is_null() {
            *here = Value::Object(Map::new());
        }
        here = here
            .as_object_mut()?
            .entry(t.clone())
            .or_insert(Value::Null);
    }
    if here.is_null() {
        *here = Value::Object(Map::new());
    }
    here.as_object_mut()?.insert(last.clone(), value);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lab_rule() -> PolicyRule {
        serde_json::from_value(json!({
            "schema": "lighttrack-outcome-policy/1",
            "signals": { "labels_applied": "reference" },
            "reference": [
                { "answer_ptr": "/kind", "ref_ptr": "/kind", "op": "normalized_equal" },
                { "answer_ptr": "/sig", "ref_ptr": "/sigs", "op": "member_of" },
            ],
        }))
        .expect("rule")
    }

    #[test]
    fn a_wrong_served_answer_fails_and_the_reference_passes_its_own_case() {
        let rule = lab_rule();
        let reference = json!({ "kind": "bug", "sigs": ["node", "storage"] });
        let wrong = json!("{\"kind\": \"bug\", \"sig\": \"network\", \"reason\": \"x\"}");
        let right = json!("{\"kind\": \"Bug\", \"sig\": \"storage\"}");
        assert_eq!(served_fails(&rule, &wrong, &reference), Some(true));
        assert_eq!(served_fails(&rule, &right, &reference), Some(false));
        assert!(reference_passes(&rule, &reference));
    }

    #[test]
    fn a_reference_that_cannot_satisfy_its_comparators_proves_nothing() {
        let rule = lab_rule();
        // No member to be: nothing an answer could say would pass.
        assert!(!reference_passes(
            &rule,
            &json!({ "kind": "bug", "sigs": [] })
        ));
        // The compared field is missing from the reference: the rule cannot decide either side.
        let partial = json!({ "kind": "bug" });
        assert!(!reference_passes(&rule, &partial));
        assert_eq!(served_fails(&rule, &json!("{}"), &partial), None);
    }

    #[test]
    fn a_whole_answer_comparator_and_a_nested_pointer_both_build_a_witness() {
        let whole: PolicyRule = serde_json::from_value(json!({
            "schema": "lighttrack-outcome-policy/1",
            "signals": { "final_text": "reference" },
            "reference": [{ "answer_ptr": "", "ref_ptr": "/text", "op": "normalized_equal" }],
        }))
        .expect("rule");
        assert!(reference_passes(
            &whole,
            &json!({ "text": "Refund issued" })
        ));
        let nested: PolicyRule = serde_json::from_value(json!({
            "schema": "lighttrack-outcome-policy/1",
            "signals": { "routed": "reference" },
            "reference": [
                { "answer_ptr": "/route/queue", "ref_ptr": "/queue", "op": "normalized_equal" },
                { "answer_ptr": "/route/tier", "ref_ptr": "/tier", "op": "normalized_equal" },
            ],
        }))
        .expect("rule");
        assert!(reference_passes(
            &nested,
            &json!({ "queue": "billing", "tier": 2 })
        ));
    }
}
