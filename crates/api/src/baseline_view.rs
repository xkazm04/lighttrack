//! The no-model baseline as a reader sees it: the stored figures, where the judge stands against
//! them, and the one sentence every surface prints.
//!
//! It sits beside a trust answer and not inside [`JudgeTrustVerdict`], because the gates embed that
//! type in their own responses and this is no part of what they decide or report.

use serde::Serialize;

use lighttrack_core::{
    BaselineStanding, CalibrationRecord, JudgeTrustVerdict, RuleBaseline, MIN_TRUST_N,
};

use crate::state::{spawn_db, AppState};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BaselineView {
    #[serde(flatten)]
    pub(crate) measured: RuleBaseline,
    pub(crate) standing: BaselineStanding,
    /// Absent when the judge has beaten the rule: there is nothing to warn about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

/// `GET /v1/judges/trust`: the verdict, and the deciding record's baseline beside it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct TrustAnswer {
    #[serde(flatten)]
    pub(crate) verdict: JudgeTrustVerdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) baseline: Option<BaselineView>,
}

impl TrustAnswer {
    pub(crate) async fn of(st: &AppState, verdict: JudgeTrustVerdict) -> Self {
        let baseline = match &verdict.calibration {
            Some(rec) => view(st, rec).await,
            None => None,
        };
        Self { verdict, baseline }
    }
}

/// The baseline a record carries, with its sentence. A rubric this server does not hold (or cannot
/// read now) only costs the sentence its `hide_expected` advice.
pub(crate) async fn view(st: &AppState, rec: &CalibrationRecord) -> Option<BaselineView> {
    // Nothing measured here is below this; a client's claim can be, and says as little.
    let measured = rec
        .evidence
        .as_ref()?
        .baseline
        .clone()
        .filter(|b| b.n >= MIN_TRUST_N)?;
    let hidden = match rec.rubric_id.clone() {
        Some(rid) => {
            let (store, pid) = (st.store.clone(), rec.project_id.clone());
            spawn_db(move || store.get_rubric(Some(pid.as_str()).into(), &rid))
                .await
                .ok()
                .flatten()
                .map(|r| r.hide_expected)
        }
        None => None,
    };
    Some(BaselineView {
        standing: measured.standing(),
        message: measured.message(hidden),
        measured,
    })
}
