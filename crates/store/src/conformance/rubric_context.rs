//! What a rubric tells the judge survives the round trip on every backend. A rubric without a
//! context reads back as `None` (never `Some("")`): the prompt renders a context block only for
//! `Some`. `hide_expected` reads back as it was written: a backend that lost it would show the judge
//! the answer under a rubric that says not to.

use lighttrack_core::time::Timestamp;

use lighttrack_core::{new_id, DimensionCheck, DimensionKind, Rubric, RubricDimension};

use crate::Scope;
use crate::{Result, Store};

pub(super) fn rubric_context(store: &dyn Store, pid: &str) -> Result<()> {
    // Multi-line, indented and non-ASCII: an ownership map is all three.
    let map = "sig-node:\n  - kubelet\n  - cri (contáiner runtime)\nsig-network:\n  - kube-proxy";
    let with = rubric(pid, Some(map), true);
    let without = rubric(pid, None, false);
    store.create_rubric(&with)?;
    store.create_rubric(&without)?;

    let got = store
        .get_rubric(Scope::Operator, &with.id)?
        .expect("rubric with context");
    assert_eq!(got.context.as_deref(), Some(map), "context round-trips");
    assert!(got.hide_expected, "hide_expected round-trips");
    let bare = store
        .get_rubric(Scope::Operator, &without.id)?
        .expect("rubric without context");
    assert_eq!(bare.context, None, "absent context reads back as None");
    assert!(!bare.hide_expected, "unset stays unset");

    let listed = store.list_rubrics(pid)?;
    let row = listed.iter().find(|r| r.id == with.id).expect("listed");
    assert_eq!(row.context.as_deref(), Some(map), "list carries it too");
    assert!(row.hide_expected, "list carries hide_expected too");
    let row = listed.iter().find(|r| r.id == without.id).expect("listed");
    assert!(!row.hide_expected);
    Ok(())
}

fn rubric(pid: &str, context: Option<&str>, hide_expected: bool) -> Rubric {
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
        created_at: Timestamp::now(),
        hide_expected,
    }
}
