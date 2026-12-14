//! The outcome ledger (track residue, M32): what somebody did with a served answer.

use super::super::model::{Column as C, Index as I, Kind::*, Table};

pub static OUTCOMES: Table = Table::new(
    "outcomes",
    &[
        C::new("id", Text).pk(),
        C::new("project_id", Text).nn(),
        C::new("subject_kind", Text).nn().doc("event | trace"),
        C::new("subject_id", Text).nn(),
        C::new("signal", Text).nn().doc(
            "free vocabulary: labels_applied, sent_edited, merged, reverted, thumb, ...; an \
             outcome policy names the signals it reads",
        ),
        C::new("value", Json).doc("the reference when there is one; read whole, never filtered"),
        C::new("actor", Text),
        C::new("source", Text)
            .nn()
            .doc("sdk | cli | connector:<name>"),
        C::new("observed_at", Ts)
            .nn()
            .doc("when it happened, as the application saw it; a policy settles on this"),
        C::new("created_at", Ts).nn(),
    ],
)
.doc(
    "One observation about what happened to a served answer (M32). An observation, not a verdict: \
     nothing here is a pass or a fail until an outcome policy says which signals mean which. The \
     subject is two columns for the reason `labels` splits its own, and may be a trace id because \
     that is the only id a gateway caller is handed.",
)
.indexes(&[
    I::new("idx_outcomes_subject", "subject_kind, subject_id")
        .doc("Deriving labels reads every outcome on one event or trace."),
    I::new("idx_outcomes_project", "project_id, observed_at")
        .doc("The ledger listing and the coverage counts: one project, newest first."),
]);
