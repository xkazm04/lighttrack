//! The run-status vocabulary, six words: passed, regressed, no baseline, partial, running, errored.
//! A run's stored status is mapped onto them once, here. Two of them are the judge's verdicts —
//! passed and regressed — and a verdict from a judge nobody has shown agrees with people is a lead:
//! it is rendered as one, never in the success colour.

use lighttrack_core::{BenchmarkRun, JudgeTrust};
use maud::{html, Html};

use super::icons;

/// The success class. Nothing judged by an untrusted or uncalibrated judge may carry it.
pub(crate) const GOOD: &str = "rs-good";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RunStatus {
    Passed,
    Regressed,
    NoBaseline,
    Partial,
    Running,
    Errored,
}

impl RunStatus {
    pub(crate) fn of(run: &BenchmarkRun) -> Self {
        let s = run.status.as_str();
        match s {
            "error" | "errored" | "failed" => RunStatus::Errored,
            _ if run.finished_at.is_none() || s == "running" => RunStatus::Running,
            "passed" | "pass" => RunStatus::Passed,
            "regressed" => RunStatus::Regressed,
            "partial" | "cancelled" | "aborted" => RunStatus::Partial,
            // `no_baseline`, and the legacy words (`completed`, `ok`) that carry no verdict against
            // a baseline: finished, unverified.
            _ => RunStatus::NoBaseline,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            RunStatus::Passed => "passed",
            RunStatus::Regressed => "regressed",
            RunStatus::NoBaseline => "no baseline",
            RunStatus::Partial => "partial",
            RunStatus::Running => "running",
            RunStatus::Errored => "errored",
        }
    }

    /// Whether this status is the judge's claim (and so only as strong as the judge).
    pub(crate) fn judged(self) -> bool {
        matches!(self, RunStatus::Passed | RunStatus::Regressed)
    }

    fn explain(self) -> &'static str {
        match self {
            RunStatus::Passed => "The run cleared its baseline.",
            RunStatus::Regressed => "The run fell below its baseline.",
            RunStatus::NoBaseline => {
                "Finished, but there was no comparable baseline to hold it to: unverified."
            }
            RunStatus::Partial => {
                "A cost ceiling or an operator cut the run short; its mean covers only the cases reached."
            }
            RunStatus::Running => "Not finished yet.",
            RunStatus::Errored => "The run failed before it could be scored.",
        }
    }
}

/// The badge for one run. `raw` is the stored status word, shown in the tooltip when the mapping
/// changed it (a legacy `completed` reads as no baseline).
pub(crate) fn badge(st: RunStatus, trust: JudgeTrust, raw: &str) -> Html {
    let lead = st.judged() && trust != JudgeTrust::Trusted;
    let class = match st {
        _ if lead => "rs rs-lead",
        RunStatus::Passed => "rs rs-good",
        RunStatus::Regressed | RunStatus::Errored => "rs rs-bad",
        RunStatus::Partial => "rs rs-warn",
        RunStatus::Running => "rs rs-run",
        RunStatus::NoBaseline => "rs rs-neutral",
    };
    let mut title = st.explain().to_string();
    if lead {
        title.push_str(match trust {
            JudgeTrust::Untrusted => {
                " The judge failed calibration against people, so this is a lead, not a verdict."
            }
            _ => " The judge has never been calibrated against people, so this is a lead, not a verdict.",
        });
    }
    if raw != st.word().replace(' ', "_") && raw != st.word() {
        title.push_str(&format!(" (stored status: {raw})"));
    }
    html! {
        span class=(class) title=(title) {
            @match st {
                RunStatus::Running => { span .pulse aria-hidden="true" {} }
                RunStatus::Passed if !lead => { (icons::check()) }
                RunStatus::Regressed if !lead => { (icons::cross()) }
                RunStatus::Errored | RunStatus::Partial => { (icons::warn()) }
                _ => {}
            }
            span { (st.word()) }
            @if lead { span .rs-lead-tag { "lead" } }
        }
    }
}
