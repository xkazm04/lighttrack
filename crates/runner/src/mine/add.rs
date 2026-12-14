//! The `add` list of a proposal: mined rows folded into one entry per distinct input.
//!
//! **Ids and hashes only.** An entry names the event its input is (`source.event`), the sha256
//! that input must hash to, and — when the world supplied one and it is label-shaped — the
//! reference as `expected`. It never holds the input or the answer: a proposal is written into a
//! repository, and the traffic it was mined from is not the repository's to publish.
//!
//! Four answers to one input are one case, so rows are folded by input fingerprint (the function
//! a dataset item's `input_hash` is) and the file counts both: rows, and distinct inputs.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use lighttrack_core::{canonical_json, CaseClass};

use super::proof::{self, Proof};
use super::signals::{Mined, Row, JUDGE_VS_OUTCOME, ORDER};

/// A reference is copied into the file only when every string in it is this short and it is this
/// small overall: a label or a route, not a paragraph somebody wrote.
const MAX_EXPECTED_LEAF: usize = 64;
const MAX_EXPECTED_BYTES: usize = 512;
pub(crate) const WITHHELD_SERVED_PASSES: &str = "served_answer_passes_reference";
/// Reading a `tier` means reading every outcome-labelled event's input once. Past this many the
/// proposal says so and leaves `tier` out, rather than calling an input `hard` on a sample.
const TIER_SCAN_MAX: usize = 2000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AddEntry {
    pub(crate) id: String,
    pub(crate) source: SourceRef,
    /// Other recorded events with the same input that the same signals named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) also: Vec<String>,
    /// Mined rows folded into this entry (one per event per signal).
    pub(crate) rows: u32,
    /// The reference the outcome supplied; `null` when there is none or it was withheld.
    pub(crate) expected: Option<Value>,
    /// Set instead of `expected` when the reference was too text-like to copy into a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_sha256: Option<String>,
    /// What the input measured across the served answers that have an outcome label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tier: Option<CaseClass>,
    pub(crate) mined: MinedBy,
    /// `null` on a judge-only signal: nothing but a judge says the answer was wrong.
    pub(crate) proof: Option<Proof>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SourceRef {
    pub(crate) event: String,
    pub(crate) sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct MinedBy {
    pub(crate) signal: String,
    pub(crate) at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) policy: Option<String>,
    /// The rubric dimension the outcome contradicted the judge on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) dimension: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) replay: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Count {
    pub(crate) rows: u32,
    pub(crate) inputs: u32,
}

/// An input that was mined and deliberately not proposed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Withheld {
    pub(crate) event: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) also: Vec<String>,
    pub(crate) reason: String,
}

/// What the `add` list was mined from, and what was left out of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Evidence {
    pub(crate) sources: Vec<String>,
    /// Rows and distinct inputs behind `add`, in total and per signal.
    pub(crate) add: Count,
    pub(crate) signals: BTreeMap<String, Count>,
    /// The judge failed an answer the outcome accepted: evidence about the judge, not a case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) withheld: Vec<Withheld>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) skipped: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notes: Vec<String>,
}

/// What one recorded event contributes. `output` stays in memory: it is compared, never written.
#[derive(Debug, Clone)]
pub(crate) struct EventFacts {
    pub(crate) sha256: String,
    pub(crate) fingerprint: String,
    pub(crate) output: Value,
}

/// Looks an event up once. `None` is an event this server cannot supply, or one with no input.
pub(crate) type Fetch<'a> = dyn FnMut(&str) -> Option<EventFacts> + 'a;

fn label_shaped(v: &Value) -> bool {
    fn short(s: &str) -> bool {
        s.chars().count() <= MAX_EXPECTED_LEAF && !s.contains(['\n', '\r'])
    }
    fn walk(v: &Value) -> bool {
        match v {
            Value::String(s) => short(s),
            Value::Array(a) => a.iter().all(walk),
            Value::Object(m) => m.iter().all(|(k, v)| short(k) && walk(v)),
            _ => true,
        }
    }
    canonical_json(v).len() <= MAX_EXPECTED_BYTES && walk(v)
}

struct Group<'a> {
    rows: Vec<(&'a Row, EventFacts)>,
}

fn tier_of(passes: &[bool]) -> Option<CaseClass> {
    match (passes.iter().any(|p| *p), passes.iter().all(|p| *p)) {
        _ if passes.is_empty() => None,
        (false, _) => Some(CaseClass::Hard),
        (true, true) => Some(CaseClass::Saturated),
        (true, false) => Some(CaseClass::Separating),
    }
}

/// Fold the mined rows into entries. `sources` is what `--from` asked for, recorded as given;
/// `known` is the case ids and source events the benchmark already has, which are not proposed
/// again.
pub(crate) fn assemble(
    mined: Mined,
    at: &str,
    sources: &[&str],
    known: &BTreeSet<String>,
    fetch: &mut Fetch<'_>,
) -> (Vec<AddEntry>, Evidence) {
    let mut ev = Evidence {
        sources: sources.iter().map(|s| s.to_string()).collect(),
        skipped: mined.skipped.clone(),
        notes: mined.notes.clone(),
        ..Evidence::default()
    };
    let skip = |ev: &mut Evidence, why: &str, n: usize| {
        if n > 0 {
            *ev.skipped.entry(why.to_string()).or_insert(0) += n as u32;
        }
    };
    let mut cache: BTreeMap<String, Option<EventFacts>> = BTreeMap::new();
    let mut facts = |id: &str| -> Option<EventFacts> {
        cache
            .entry(id.to_string())
            .or_insert_with(|| fetch(id))
            .clone()
    };

    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for row in &mined.rows {
        if !seen.insert((row.event.as_str(), row.signal)) {
            continue;
        }
        match facts(&row.event) {
            Some(f) => groups
                .entry(f.fingerprint.clone())
                .or_insert_with(|| Group { rows: Vec::new() })
                .rows
                .push((row, f)),
            None => skip(&mut ev, "event_unreadable", 1),
        }
    }
    // What each input measured: the outcome label of every served answer to it.
    let mut passes: BTreeMap<String, Vec<bool>> = BTreeMap::new();
    if mined.outcome_pass.len() > TIER_SCAN_MAX {
        ev.notes.push(format!(
            "{} answers carry an outcome label, more than the {TIER_SCAN_MAX} read to class an \
             input, so no entry has a tier",
            mined.outcome_pass.len()
        ));
    } else {
        for (event, pass) in &mined.outcome_pass {
            if let Some(f) = facts(event) {
                passes.entry(f.fingerprint).or_default().push(*pass);
            }
        }
    }

    let mut entries: Vec<(usize, AddEntry)> = Vec::new();
    for (fingerprint, mut g) in groups {
        g.rows.sort_by(|a, b| a.0.event.cmp(&b.0.event));
        let rank = |s: &str| ORDER.iter().position(|o| *o == s).unwrap_or(ORDER.len());
        let signal = g.rows.iter().map(|(r, _)| r.signal).min_by_key(|s| rank(s));
        let Some(signal) = signal else { continue };
        let id = format!("mined-{}", &fingerprint[..12]);
        if known.contains(&id) || g.rows.iter().any(|(r, _)| known.contains(&r.event)) {
            skip(&mut ev, "already_in_benchmark", 1);
            continue;
        }
        let of_signal: Vec<&(&Row, EventFacts)> =
            g.rows.iter().filter(|(r, _)| r.signal == signal).collect();
        let policy = of_signal.iter().find_map(|(r, _)| r.policy.as_ref());
        let reference = of_signal.iter().find_map(|(r, _)| r.reference.as_ref());
        let mut representative = of_signal[0];
        let mut proof: Option<Proof> = None;
        if let (JUDGE_VS_OUTCOME, Some(p), Some(reference)) = (signal, policy, reference) {
            if p.rule.has_reference() {
                if !proof::reference_passes(&p.rule, reference) {
                    skip(&mut ev, "reference_unsatisfiable", of_signal.len());
                    continue;
                }
                let failing: Vec<&(&Row, EventFacts)> = of_signal
                    .iter()
                    .copied()
                    .filter(|(r, f)| {
                        let against = r.reference.as_ref().unwrap_or(reference);
                        proof::served_fails(&p.rule, &f.output, against) == Some(true)
                    })
                    .collect();
                let Some(first) = failing.first() else {
                    skip(&mut ev, WITHHELD_SERVED_PASSES, of_signal.len());
                    continue;
                };
                representative = first;
                proof = Some(Proof {
                    policy: proof::policy_name(p),
                    served: proof::FAIL.into(),
                    reference: proof::PASS.into(),
                    served_answers: failing.len() as u32,
                });
            }
        }
        let (expected, expected_sha256) = match reference {
            Some(r) if label_shaped(r) => (Some(r.clone()), None),
            Some(r) => {
                skip(&mut ev, "expected_withheld", 1);
                let hash = crate::spec::sha256_text(&canonical_json(r));
                (None, Some(hash))
            }
            None => (None, None),
        };
        let mut also: BTreeSet<&str> = g.rows.iter().map(|(r, _)| r.event.as_str()).collect();
        also.remove(representative.0.event.as_str());
        for s in ORDER {
            let n = g.rows.iter().filter(|(r, _)| r.signal == s).count() as u32;
            if n > 0 {
                let c = ev.signals.entry(s.to_string()).or_default();
                c.rows += n;
                c.inputs += 1;
            }
        }
        ev.add.rows += g.rows.len() as u32;
        ev.add.inputs += 1;
        let entry = AddEntry {
            id,
            source: SourceRef {
                event: representative.0.event.clone(),
                sha256: representative.1.sha256.clone(),
            },
            also: also.into_iter().map(str::to_string).collect(),
            rows: g.rows.len() as u32,
            expected,
            expected_sha256,
            tier: tier_of(passes.get(&fingerprint).map(Vec::as_slice).unwrap_or(&[])),
            mined: MinedBy {
                signal: signal.to_string(),
                at: at.to_string(),
                policy: policy.map(proof::policy_name),
                dimension: policy.and_then(|p| p.rule.dimension.clone()),
                replay: g.rows.iter().find_map(|(r, _)| r.replay.clone()),
            },
            proof,
        };
        entries.push((rank(signal), entry));
    }
    // By signal, then by the dimension the outcome contradicted, then by id: no clustering yet.
    entries.sort_by(|a, b| {
        (a.0, &a.1.mined.dimension, &a.1.id).cmp(&(b.0, &b.1.mined.dimension, &b.1.id))
    });

    let mut reversed: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for row in &mined.reversed {
        let key = facts(&row.event)
            .map(|f| f.fingerprint)
            .unwrap_or_else(|| row.event.clone());
        reversed.entry(key).or_default().push(row.event.as_str());
    }
    for (_, mut events) in reversed {
        events.sort_unstable();
        events.dedup();
        ev.withheld.push(Withheld {
            event: events[0].to_string(),
            also: events[1..].iter().map(|e| e.to_string()).collect(),
            reason: WITHHELD_SERVED_PASSES.into(),
        });
    }
    ev.withheld.sort_by(|a, b| a.event.cmp(&b.event));
    (entries.into_iter().map(|(_, e)| e).collect(), ev)
}
