//! A baseline belongs to the config that earned it (track residue): the run a paired test looks
//! up is keyed by the target's digest, so an edited config starts with none — whatever the spec
//! still calls the target.

use serde_json::{json, Value};

use super::e2e::{agent, posted, run, run_after, task};
use super::fake::Fixture;

/// What the API would hand back for a run the runner posted.
fn stored(run: &Value) -> Value {
    let mut r = run.clone();
    r["started_at"] = r["finished_at"].clone();
    r
}

#[test]
fn a_baseline_recorded_under_one_digest_is_not_inherited_by_another() {
    let fx = Fixture::new();
    let cases = [
        task("t1", "task one", "plain"),
        task("t2", "task two", "plain"),
        task("t3", "task three", "strict"),
    ];
    // The same label throughout: the label is not what a baseline is filed under.
    let target = [agent("my-config", None)];
    let paired = |report: &Value| report["significance"]["paired_cases"].clone();

    let first = run(&fx, &target, &cases, 1, 1);
    first.status.expect("first run");
    let first = stored(&posted(&first.posts, "/v1/benchmark-runs")[0]);
    assert_eq!(
        paired(&first["report"]),
        Value::Null,
        "nothing to pair with yet"
    );

    // Unchanged config: the second run finds the first and is tested against it, case by case.
    let again = run_after(&fx, &target, &cases, 1, 1, vec![first.clone()]);
    again.status.expect("second run");
    let again = stored(&posted(&again.posts, "/v1/benchmark-runs")[0]);
    assert_eq!(again["report"]["target"], first["report"]["target"]);
    assert_eq!(paired(&again["report"]), json!(3), "{}", again["report"]);

    // One edited line in CLAUDE.md: a new target. Both earlier runs are in the history, under the
    // same label, and neither is its baseline.
    fx.write("CLAUDE.md", "GOOD config\nand one more instruction\n");
    let edited = run_after(&fx, &target, &cases, 1, 1, vec![first.clone(), again]);
    edited.status.expect("third run");
    let edited = &posted(&edited.posts, "/v1/benchmark-runs")[0]["report"];
    assert_eq!(edited["agent"]["label"], "my-config");
    assert_eq!(edited["prompt_label"], first["report"]["prompt_label"]);
    assert_ne!(edited["target"], first["report"]["target"]);
    assert_ne!(
        edited["agent"]["config_digest"],
        first["report"]["agent"]["config_digest"]
    );
    assert_eq!(
        paired(edited),
        Value::Null,
        "no inherited baseline: {edited}"
    );
    assert_eq!(
        edited["significance"]["mean_delta_vs_previous"],
        Value::Null
    );
}
