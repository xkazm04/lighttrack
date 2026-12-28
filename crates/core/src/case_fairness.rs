//! Whether a benchmark case is a fair question: can the model under test sometimes answer it, and
//! can a stronger one answer it reliably? (M34)
//!
//! A case every trial passes and a case every trial fails both cost money and separate nothing, and
//! the pass counts of one model cannot tell "too hard" from "broken". A second, stronger **reference**
//! model can, partly: if it passes where the target never does, the case is answerable and the
//! target is not there yet. If the reference fails too, the counts stop short of an answer, and
//! [`FairnessVerdict::Suspect`] says exactly that rather than picking one.
//!
//! Pure counting over trials somebody else ran. Nothing here edits a case, and the verdict is
//! deliberately not a [`crate::Difficulty`]: that grade is authored, and one derived from the pass
//! rate it is later used to explain would be circular.

mod odds;

use serde::{Deserialize, Serialize};

pub use odds::pass_rate_interval;
use odds::rerun;

/// What the two models did on one case. A trial that crashed is in **neither** number: it says
/// nothing about the case, and counted as a failure it would read as a hard one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CaseTrials {
    pub case: String,
    pub target_passes: u32,
    /// Finished trials only.
    pub target_trials: u32,
    pub reference_passes: u32,
    /// Finished trials only.
    pub reference_trials: u32,
}

/// The counts a fair case lands in, stated for a fixed number of trials per side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FairnessBand {
    /// Fewest target passes a fair case has. At least 1: a case the target never passes is out of
    /// reach whatever the band says.
    pub target_min: u32,
    /// Most target passes a fair case has. Below `trials`, or no case could ever read as too easy.
    pub target_max: u32,
    /// Fewest reference passes that show the case can be answered.
    pub reference_min: u32,
    /// Trials per side the three counts above are out of.
    pub trials: u32,
}

impl Default for FairnessBand {
    fn default() -> Self {
        FairnessBand {
            target_min: 1,
            target_max: 5,
            reference_min: 6,
            trials: 8,
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FairnessVerdict {
    /// The reference passes and the target sometimes does.
    Fair,
    /// The reference passes and the target passes more often than the band allows.
    TooEasy,
    /// The reference passes and the target passes less often than the band asks, usually never.
    OutOfReach,
    /// The reference does not pass often enough. Broken, or beyond both: the counts cannot say.
    Suspect,
    /// A side finished fewer trials than the band is stated for.
    Unmeasured,
}

impl FairnessVerdict {
    /// Every verdict, in the order a summary lists them.
    pub const ALL: [FairnessVerdict; 5] = [
        FairnessVerdict::Fair,
        FairnessVerdict::TooEasy,
        FairnessVerdict::OutOfReach,
        FairnessVerdict::Suspect,
        FairnessVerdict::Unmeasured,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            FairnessVerdict::Fair => "fair",
            FairnessVerdict::TooEasy => "too_easy",
            FairnessVerdict::OutOfReach => "out_of_reach",
            FairnessVerdict::Suspect => "suspect",
            FairnessVerdict::Unmeasured => "unmeasured",
        }
    }
}

/// The exact (Clopper-Pearson) 95% interval on a pass rate. Exact because the counts are small,
/// where the normal approximation puts the interval of 0 of 8 at zero width.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PassRateInterval {
    pub lo: f64,
    pub hi: f64,
}

/// One case's verdict and what it rests on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CaseFairness {
    #[serde(flatten)]
    pub trials: CaseTrials,
    pub verdict: FairnessVerdict,
    /// Absent when the target finished no trial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_interval: Option<PassRateInterval>,
    /// Absent when the reference finished no trial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_interval: Option<PassRateInterval>,
    /// The chance that running the same trials once more would give a different verdict, from the
    /// counts alone (each pass rate starting from a uniform prior). Absent when unmeasured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip_chance: Option<f64>,
    /// The verdict in words, with the counts.
    pub why: String,
}

impl FairnessBand {
    /// `Err(reason)` when the counts do not fit the trial count, or fit it in a way that makes one
    /// of the verdicts impossible.
    pub fn validate(&self) -> Result<(), String> {
        let FairnessBand {
            target_min,
            target_max,
            reference_min,
            trials,
        } = *self;
        let band = format!("the target band {target_min}-{target_max}");
        if trials == 0 {
            return Err("the trial count is 0: nothing would be measured".into());
        }
        if target_min == 0 {
            return Err(format!(
                "{band} starts at 0: a case the target never passes is out of reach, not fair; \
                 start it at 1 or more"
            ));
        }
        if target_min > target_max {
            return Err(format!("{band} is upside down: write it as MIN-MAX"));
        }
        if target_max >= trials {
            return Err(format!(
                "{band} does not fit {trials} trial(s): its upper end must be below the trial \
                 count, or a case the target always passes would read as fair"
            ));
        }
        if reference_min == 0 || reference_min > trials {
            return Err(format!(
                "the reference minimum {reference_min} does not fit {trials} trial(s): it must be \
                 between 1 and {trials}"
            ));
        }
        Ok(())
    }

    /// Judge one case. `Err` names the case or the band when the counts cannot be read against it:
    /// a band that does not fit, more passes than trials, or more trials than the band is stated
    /// for (5 passes of 20 is not "5 of 8").
    pub fn assess(&self, t: &CaseTrials) -> Result<CaseFairness, String> {
        self.validate()?;
        for (side, passes, trials) in [
            ("target", t.target_passes, t.target_trials),
            ("reference", t.reference_passes, t.reference_trials),
        ] {
            if passes > trials {
                return Err(format!(
                    "case `{}`: {passes} {side} passes out of {trials} finished trial(s)",
                    t.case
                ));
            }
            if trials > self.trials {
                return Err(format!(
                    "case `{}`: {trials} {side} trials, but the band is stated for {}; state the \
                     trial count and a band that fits it",
                    t.case, self.trials
                ));
            }
        }
        let verdict = self.verdict(t);
        Ok(CaseFairness {
            verdict,
            target_interval: pass_rate_interval(t.target_passes, t.target_trials),
            reference_interval: pass_rate_interval(t.reference_passes, t.reference_trials),
            flip_chance: self.flip_chance(verdict, t),
            why: self.why(verdict, t),
            trials: t.clone(),
        })
    }

    fn verdict(&self, t: &CaseTrials) -> FairnessVerdict {
        if t.target_trials < self.trials || t.reference_trials < self.trials {
            FairnessVerdict::Unmeasured
        } else if t.reference_passes < self.reference_min {
            FairnessVerdict::Suspect
        } else if t.target_passes < self.target_min {
            FairnessVerdict::OutOfReach
        } else if t.target_passes > self.target_max {
            FairnessVerdict::TooEasy
        } else {
            FairnessVerdict::Fair
        }
    }

    fn flip_chance(&self, verdict: FairnessVerdict, t: &CaseTrials) -> Option<f64> {
        let n = self.trials;
        let reference = rerun(t.reference_passes, n);
        let target = rerun(t.target_passes, n);
        let sum = |dist: &[f64], from: u32, to: u32| -> f64 {
            dist[from as usize..=to as usize].iter().sum()
        };
        let answerable = || sum(&reference, self.reference_min, n);
        let same = match verdict {
            FairnessVerdict::Unmeasured => return None,
            FairnessVerdict::Suspect => 1.0 - answerable(),
            FairnessVerdict::OutOfReach => answerable() * sum(&target, 0, self.target_min - 1),
            FairnessVerdict::TooEasy => answerable() * sum(&target, self.target_max + 1, n),
            FairnessVerdict::Fair => answerable() * sum(&target, self.target_min, self.target_max),
        };
        Some((1.0 - same).clamp(0.0, 1.0))
    }

    fn why(&self, verdict: FairnessVerdict, t: &CaseTrials) -> String {
        let n = self.trials;
        let (tp, rp) = (t.target_passes, t.reference_passes);
        let (min, max, need) = (self.target_min, self.target_max, self.reference_min);
        match verdict {
            FairnessVerdict::Unmeasured => format!(
                "{} of {n} target and {} of {n} reference trials finished: a missing trial is not \
                 a failure, so there is no verdict",
                t.target_trials, t.reference_trials
            ),
            FairnessVerdict::Suspect if tp > rp => format!(
                "the reference passed {rp} of {n}, below {need}, and the target passed more ({tp}): \
                 a wrong expected answer, a grading fault or a reference that is not the stronger \
                 model would all look like this, and the counts cannot say which"
            ),
            FairnessVerdict::Suspect => format!(
                "the reference passed {rp} of {n}, below {need}: the case is broken or beyond both \
                 models, and the counts cannot say which"
            ),
            FairnessVerdict::OutOfReach if tp == 0 => format!(
                "the target never passed in {n} trials and the reference passed {rp}: answerable, \
                 but not by the target"
            ),
            FairnessVerdict::OutOfReach => format!(
                "the target passed {tp} of {n}, below {min}, and the reference passed {rp}"
            ),
            FairnessVerdict::TooEasy => format!(
                "the target passed {tp} of {n}, above {max}: little is left for it to improve on"
            ),
            FairnessVerdict::Fair => format!(
                "the target passed {tp} of {n} (band {min}-{max}) and the reference passed {rp}"
            ),
        }
    }
}

#[cfg(test)]
mod tests;
