use super::*;
use crate::score_traces::rules::Facts;
use lighttrack_core::TraceEvidence;

fn params() -> Params<'static> {
    Params {
        project: "p",
        rubric_text: None,
        rubric_id: None,
        sample_every: 1,
        errors_always: false,
        settle_secs: 0,
        limit: 10,
        interval: 0,
        once: true,
        jobs: 1,
        evidence: TraceEvidence::Trace,
        screen: Some(Screener { model: "m".into() }),
        budget: None,
        random_share: 0.2,
        plan: false,
    }
}

fn read(id: &str, judged: bool) -> Read {
    Read {
        trace_id: id.into(),
        is_error: false,
        in_sample: true,
        judged,
        digest: format!("digest-{id}"),
        facts: Facts::default(),
        input: String::new(),
        output: String::new(),
        shortened: false,
        screen_text: String::new(),
    }
}

/// A screen by the model at 0.9, stored earlier with `admitted_by`, or made now.
fn known(t: &Read, admitted_by: Option<AdmittedBy>, fresh: bool) -> Look {
    let mut s = record(&params(), t, "model:m/1".into(), 0.9, Vec::new());
    s.admitted_by = admitted_by;
    s.cost_usd = Some(0.01);
    Look {
        screen: Some(s),
        fresh,
        rules: (0.6, vec!["error_span"]),
    }
}

fn unknown() -> Look {
    Look {
        screen: None,
        fresh: false,
        rules: (0.6, vec!["error_span"]),
    }
}

fn labels(out: &[TraceScreen]) -> Vec<(&str, Option<AdmittedBy>)> {
    out.iter()
        .map(|s| (s.trace_id.as_str(), s.admitted_by))
        .collect()
}

#[test]
fn a_new_screen_is_stored_and_an_unchanged_one_is_not_sent_again() {
    let t = [
        read("new", false),
        read("old", false),
        read("picked", false),
    ];
    let looks = [
        known(&t[0], None, true),
        known(&t[1], None, false),
        known(&t[2], None, false),
    ];
    let out = to_store(&params(), &t, &looks, &[], &[(2, AdmittedBy::Suspicion)]);
    assert_eq!(
        labels(&out),
        [("new", None), ("picked", Some(AdmittedBy::Suspicion))]
    );
    // Storing replaces the row, so what the look cost has to travel with it.
    assert_eq!(out[1].cost_usd, Some(0.01));
}

/// A rate is estimated from the random slice alone. A member an earlier cycle judged on
/// suspicion still belongs to it, or the sample would lose exactly its suspicious traces.
#[test]
fn a_judged_member_of_the_slice_is_recorded_as_random_and_stays_so() {
    let t = [read("a", true), read("b", true), read("c", false)];
    let looks = [
        known(&t[0], Some(AdmittedBy::Suspicion), false),
        known(&t[1], Some(AdmittedBy::Random), false),
        known(&t[2], Some(AdmittedBy::Random), false),
    ];
    // `c` was random, its judge call failed, and this cycle picks it on suspicion.
    let out = to_store(
        &params(),
        &t,
        &looks,
        &[0, 1],
        &[(2, AdmittedBy::Suspicion)],
    );
    assert_eq!(labels(&out), [("a", Some(AdmittedBy::Random))]);
}

#[test]
fn a_trace_the_model_could_not_screen_is_recorded_under_the_rules_if_judged() {
    let t = [read("drawn", false), read("left", false)];
    let out = to_store(
        &params(),
        &t,
        &[unknown(), unknown()],
        &[0],
        &[(0, AdmittedBy::Random)],
    );
    assert_eq!(labels(&out), [("drawn", Some(AdmittedBy::Random))]);
    assert_eq!(
        (out[0].screener.as_str(), out[0].suspicion),
        ("rules/1", 0.6)
    );
}

#[test]
fn a_long_reason_is_cut_to_what_the_api_accepts() {
    let mut o = ScreenOutcome {
        suspicion: 0.5,
        reason: "é".repeat(500),
        spend: Default::default(),
        injection_suspected: true,
    };
    let out = model_signals(&["retry"], &o);
    assert_eq!(&out[..2], ["retry", "imitates_prompt_boundary"]);
    assert_eq!(out[2], "é".repeat(100));
    // The API refuses a blank signal as well.
    o.reason = "  ".into();
    assert_eq!(model_signals(&[], &o).len(), 1);
}
