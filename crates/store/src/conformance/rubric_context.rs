//! A rubric's judge context survives the round trip on every backend, and a rubric without one
//! reads back as `None` (never `Some("")`): the prompt renders a context block only for `Some`.

use chrono::Utc;

use lighttrack_core::{new_id, DimensionCheck, DimensionKind, Rubric, RubricDimension};

use crate::Scope;
use crate::{Result, Store};

pub(super) fn rubric_context(store: &dyn Store, pid: &str) -> Result<()> {
    // Multi-line, indented and non-ASCII: an ownership map is all three.
    let map = "sig-node:\n  - kubelet\n  - cri (contáiner runtime)\nsig-network:\n  - kube-proxy";
    let with = rubric(pid, Some(map));
    let without = rubric(pid, None);
    store.create_rubric(&with)?;
    store.create_rubric(&without)?;

    let got = store
        .get_rubric(Scope::Operator, &with.id)?
        .expect("rubric with context");
    assert_eq!(got.context.as_deref(), Some(map), "context round-trips");
    let bare = store
        .get_rubric(Scope::Operator, &without.id)?
        .expect("rubric without context");
    assert_eq!(bare.context, None, "absent context reads back as None");

    let listed = store.list_rubrics(pid)?;
    let row = listed.iter().find(|r| r.id == with.id).expect("listed");
    assert_eq!(row.context.as_deref(), Some(map), "list carries it too");
    Ok(())
}

fn rubric(pid: &str, context: Option<&str>) -> Rubric {
    Rubric {
        id: new_id(),
        project_id: pid.into(),
        name: format!("ctx-{}", new_id()),
        dimensions: vec![RubricDimension {
            key: "owner".into(),
            description: "routed to the right SIG".into(),
            weight: 1.0,
            anchors: vec![],
            floor: None,
            kind: DimensionKind::Llm,
            check: DimensionCheck::default(),
            allow_na: false,
            worst_case: false,
        }],
        threshold: 0.7,
        version: 1,
        supersedes: None,
        context: context.map(str::to_string),
        created_at: Utc::now(),
        hide_expected: false,
    }
}
