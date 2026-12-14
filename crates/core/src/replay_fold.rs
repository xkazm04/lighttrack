//! The pure half of a traffic replay (track residue, M32): pinning the cohort and folding two
//! arms' verdicts into transitions, flips and a pairing.
//!
//! Everything here is a function of the *set* of sampled events, never of the order they were
//! fetched or scored in — the fold sorts by event id first, so case `k` is the `k`-th id of the
//! manifest on every machine. That is what lets two replays of one manifest be compared, and what
//! the three invariants below rest on: shuffling changes nothing, swapping the arms negates the
//! delta, and dropping an event changes the manifest hash.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::replay::{Transition, Transitions};
use crate::stats::cases::{paired_deltas_by_case, CaseScore, PairedByCase, Unpairable};

/// One arm's verdict on one recorded request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmVerdict {
    pub score: f64,
    pub pass: bool,
}

/// One sampled event with whatever verdict each arm got. `None` = no verdict for that arm.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayCase {
    pub event_id: String,
    /// sha256 of what the candidate was asked (system prompt and user turn), so a request
    /// production served twice is recognisable as one input.
    pub input_sha256: String,
    pub served: Option<ArmVerdict>,
    pub candidate: Option<ArmVerdict>,
}

impl ReplayCase {
    pub fn transition(&self) -> Transition {
        Transition::of(self.served.map(|v| v.pass), self.candidate.map(|v| v.pass))
    }

    /// The same request with the two arms exchanged.
    pub fn swapped(&self) -> ReplayCase {
        ReplayCase {
            served: self.candidate,
            candidate: self.served,
            ..self.clone()
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The cohort: the sampled event ids, sorted and de-duplicated. Case `k` (1-based) is `ids[k-1]`.
pub fn manifest<S: AsRef<str>>(ids: &[S]) -> Vec<String> {
    let mut out: Vec<String> = ids.iter().map(|s| s.as_ref().to_string()).collect();
    out.sort();
    out.dedup();
    out
}

/// The cohort's identity: sha256 over the sorted ids, one per line. Order-independent by
/// construction; any added, dropped or replaced event changes it.
pub fn manifest_sha256<S: AsRef<str>>(ids: &[S]) -> String {
    let mut h = Sha256::new();
    for id in manifest(ids) {
        h.update(id.as_bytes());
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A group of flipped events that share one input: the first id (in manifest order) stands for the
/// group, the rest are listed beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct FlipGroup {
    pub event_id: String,
    pub also: Vec<String>,
    pub input_sha256: String,
    pub served: ArmVerdict,
    pub candidate: ArmVerdict,
}

/// What two arms' verdicts over one cohort add up to.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayFold {
    pub manifest: Vec<String>,
    pub manifest_sha256: String,
    pub transitions: Transitions,
    pub lost: Vec<FlipGroup>,
    pub gained: Vec<FlipGroup>,
    /// Per-case scores by 1-based manifest position; a case with no verdict on an arm is absent
    /// from that arm's vector, so the pairing is the intersection.
    pub served: Vec<CaseScore>,
    pub candidate: Vec<CaseScore>,
}

impl ReplayFold {
    /// Candidate − served over the cases both arms have a verdict for.
    pub fn pairing(&self) -> Result<PairedByCase, Unpairable> {
        paired_deltas_by_case(&self.candidate, &self.served)
    }

    /// 1-based case index of an event in this cohort.
    pub fn case_of(&self, event_id: &str) -> Option<u32> {
        self.manifest
            .binary_search_by(|id| id.as_str().cmp(event_id))
            .ok()
            .map(|i| i as u32 + 1)
    }
}

/// Fold the cohort. An event listed twice keeps its first entry — the manifest is a set.
pub fn fold(cases: &[ReplayCase]) -> ReplayFold {
    let mut by_id: BTreeMap<&str, &ReplayCase> = BTreeMap::new();
    for c in cases {
        by_id.entry(c.event_id.as_str()).or_insert(c);
    }
    let mut out = ReplayFold {
        manifest: by_id.keys().map(|k| k.to_string()).collect(),
        manifest_sha256: String::new(),
        transitions: Transitions::default(),
        lost: Vec::new(),
        gained: Vec::new(),
        served: Vec::new(),
        candidate: Vec::new(),
    };
    out.manifest_sha256 = manifest_sha256(&out.manifest);
    for (i, c) in by_id.values().enumerate() {
        let case = i as u32 + 1;
        if let Some(v) = c.served {
            out.served.push(CaseScore::new(case, v.score));
        }
        if let Some(v) = c.candidate {
            out.candidate.push(CaseScore::new(case, v.score));
        }
        let t = c.transition();
        out.transitions.count(t);
        let (Some(served), Some(candidate)) = (c.served, c.candidate) else {
            continue;
        };
        let groups = match t {
            Transition::Lost => &mut out.lost,
            Transition::Gained => &mut out.gained,
            _ => continue,
        };
        match groups.iter_mut().find(|g| g.input_sha256 == c.input_sha256) {
            Some(g) => g.also.push(c.event_id.clone()),
            None => groups.push(FlipGroup {
                event_id: c.event_id.clone(),
                also: Vec::new(),
                input_sha256: c.input_sha256.clone(),
                served,
                candidate,
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::paired::paired_z;

    fn v(score: f64) -> Option<ArmVerdict> {
        Some(ArmVerdict {
            score,
            pass: score >= 0.5,
        })
    }

    fn case(id: &str, served: Option<ArmVerdict>, candidate: Option<ArmVerdict>) -> ReplayCase {
        ReplayCase {
            event_id: id.into(),
            input_sha256: format!("in-{id}"),
            served,
            candidate,
        }
    }

    fn cohort() -> Vec<ReplayCase> {
        vec![
            case("e3", v(1.0), v(0.0)),
            case("e1", v(1.0), v(1.0)),
            case("e5", v(0.0), v(1.0)),
            case("e2", v(0.0), v(0.0)),
            case("e4", v(1.0), None),
            case("e6", v(1.0), v(0.25)),
        ]
    }

    #[test]
    fn transitions_are_gross_counts_that_sum_to_the_cohort() {
        let f = fold(&cohort());
        let t = f.transitions;
        assert_eq!(
            (t.stable_pass, t.stable_fail, t.lost, t.gained, t.void),
            (1, 1, 2, 1, 1)
        );
        assert_eq!(t.total() as usize, f.manifest.len());
        let ids = |g: &[FlipGroup]| g.iter().map(|x| x.event_id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&f.lost), ["e3", "e6"]);
        assert_eq!(ids(&f.gained), ["e5"]);
        // The void case has no candidate score, so the pairing is over the other five.
        let p = f.pairing().expect("five shared cases");
        assert_eq!((p.retained, p.dropped), (5, 1));
        assert_eq!(f.case_of("e1"), Some(1));
        assert_eq!(f.case_of("e6"), Some(6));
        assert_eq!(f.case_of("nope"), None);
    }

    #[test]
    fn shuffling_the_event_order_changes_nothing() {
        let a = fold(&cohort());
        let mut shuffled = cohort();
        shuffled.reverse();
        shuffled.swap(0, 3);
        assert_eq!(fold(&shuffled), a);
    }

    #[test]
    fn swapping_the_arms_negates_the_delta_and_exchanges_lost_with_gained() {
        let a = fold(&cohort());
        let swapped: Vec<ReplayCase> = cohort().iter().map(ReplayCase::swapped).collect();
        let b = fold(&swapped);
        let (da, za, pa) = paired_z(&a.pairing().unwrap().deltas).unwrap();
        let (db, zb, pb) = paired_z(&b.pairing().unwrap().deltas).unwrap();
        assert!((da + db).abs() < 1e-12 && (za + zb).abs() < 1e-9 && (pa - pb).abs() < 1e-12);
        assert_eq!(a.transitions.lost, b.transitions.gained);
        assert_eq!(a.transitions.gained, b.transitions.lost);
        assert_eq!(a.transitions.void, b.transitions.void);
        assert_eq!(a.manifest_sha256, b.manifest_sha256);
    }

    #[test]
    fn dropping_one_event_changes_the_manifest_hash() {
        let all = cohort();
        let full = fold(&all).manifest_sha256;
        assert_eq!(full.len(), 64);
        for skip in 0..all.len() {
            let fewer: Vec<ReplayCase> = all
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != skip)
                .map(|(_, c)| c.clone())
                .collect();
            assert_ne!(fold(&fewer).manifest_sha256, full, "dropped #{skip}");
        }
        // And the hash is over the set: order and duplicates do not move it.
        assert_eq!(
            manifest_sha256(&["b", "a", "b"]),
            manifest_sha256(&["a", "b"])
        );
        assert_ne!(manifest_sha256(&["ab"]), manifest_sha256(&["a", "b"]));
    }

    /// One input production served three times, each copy lost: one flip row naming all three,
    /// while the transition count stays gross.
    #[test]
    fn flips_are_listed_once_per_distinct_input() {
        let mut cases = vec![
            case("e1", v(1.0), v(0.0)),
            case("e2", v(1.0), v(0.0)),
            case("e3", v(1.0), v(0.0)),
            case("e4", v(1.0), v(0.0)),
        ];
        for c in cases.iter_mut().take(3) {
            c.input_sha256 = "same".into();
        }
        let f = fold(&cases);
        assert_eq!(f.transitions.lost, 4);
        assert_eq!(f.lost.len(), 2);
        assert_eq!(f.lost[0].event_id, "e1");
        assert_eq!(f.lost[0].also, ["e2", "e3"]);
        assert!(f.lost[1].also.is_empty());
    }
}
