//! The diff page's corrected line over the recorded issue-triage run: shown only when the labels
//! support a number, and never in place of the judged rate.

use axum::http::StatusCode;

use super::tests::get;
use crate::redact::Redactor;
use crate::tests_ingest::{make_key, setup};
use crate::tests_lab::{admin, label_all, seed, PROJECT};

const KEY: Option<&str> = Some("admin-secret");

#[tokio::test]
async fn the_diff_shows_a_corrected_rate_only_once_labels_support_one() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    // The viewer lists projects before it locates a benchmark, so the project row must exist.
    make_key(&store, PROJECT);
    let api = crate::build_router(state.clone());
    let app = super::router(state);

    let uri = format!("/v1/benchmarks/{}/matrices/latest", lab.benchmark_id);
    let (st, matrix) = admin(&api, "GET", &uri, None).await;
    assert_eq!(st, StatusCode::OK, "{matrix}");
    let runs = matrix["run_ids"].as_array().expect("run_ids");
    // Target order: haiku, sonnet, opus, gpt. A = opus, B = haiku.
    let page = format!(
        "/ui/diff?benchmark={}&a={}&b={}",
        lab.benchmark_id,
        runs[2].as_str().unwrap(),
        runs[0].as_str().unwrap()
    );

    let (st, body, _) = get(&app, &page, KEY).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body.contains("Pass rate"));
    assert!(
        !body.contains("Corrected by labels"),
        "no labels, no corrected number"
    );

    label_all(&store, &lab);
    let (st, body, _) = get(&app, &page, KEY).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(
        body.matches("Corrected by labels").count(),
        2,
        "one per side"
    );
    // opus 0.889 judged, 0.806 by people; haiku 0.750 judged, 0.583 by people.
    for shown in ["89%", "81%", "75%", "58%", "36 of 36 cases labelled"] {
        assert!(body.contains(shown), "missing {shown}");
    }
}
