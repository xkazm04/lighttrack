//! The futile ending of a label session: a judge that can no longer clear the bar is stopped
//! and recorded `untrusted`, whatever the partial answers happen to measure.

use super::*;

/// A labeler who fails every cell the judge passed: after a handful of answers no agreement on
/// the rest could clear the bar, and the session stops instead of asking for forty.
#[tokio::test]
async fn a_judge_that_cannot_clear_the_bar_is_stopped_early_and_recorded_untrusted() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let s = open(&app, &lab, json!({})).await;
    let sid = s["id"].as_str().unwrap();

    let mut asked = 0;
    let stop = loop {
        let (_, next) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}/next"), None).await;
        if next["item"].is_null() {
            break next;
        }
        let id = next["item"]["subject"]
            .as_str()
            .and_then(|s| s.strip_prefix("score:"))
            .expect("subject")
            .to_string();
        // Fail what the judge passed; agree with what it failed.
        let (st, v) = answer(&app, sid, &id, false).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        asked += 1;
        assert!(asked <= 40, "the queue ended without a stop");
    };
    assert_eq!(stop["stop"], "futile", "{stop}");
    assert!(asked < 40, "stopped after {asked} answers");
    assert_eq!(stop["labels_saved"], json!(40 - asked));

    let done = finish(&app, sid).await;
    assert_eq!(done["next"]["step"], "stop");
    assert_eq!(done["labels_saved"], json!(40 - asked));
    assert_eq!(done["recorded"], true, "{done}");
    assert_eq!(done["calibration"]["trusted"], false);
    assert_eq!(done["trust"]["trust"], "untrusted");
    assert!(done["calibration"]["kappa"].as_f64().unwrap() < 0.6);
    let (_, read) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}"), None).await;
    assert_eq!(read["session"]["status"], "stopped");
    assert_eq!(read["session"]["stop_reason"], "futile");
    assert_eq!(calibrations(&app).await.len(), 1);
}

/// The stop can come before any cell of one judge side is answered: the partial table then
/// measures nothing, and the record still exists, carrying the bound and no agreement rate.
#[tokio::test]
async fn a_stop_before_one_judge_side_is_answered_is_still_recorded_untrusted() {
    let (state, store) = setup(Redactor::off());
    let lab = seed(&store, "claude-fable-5-2");
    let app = crate::build_router(state);
    let s = open(&app, &lab, json!({})).await;
    let sid = s["id"].as_str().unwrap();

    // Fail the cells the judge passed, and leave every cell it failed unanswered.
    let passed: Vec<String> = queue(&s)
        .into_iter()
        .filter(|id| lab.judge_pass(id))
        .collect();
    let mut asked = 0;
    for id in &passed {
        let (st, v) = answer(&app, sid, id, false).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        asked += 1;
        let (_, next) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}/next"), None).await;
        if next["stop"] == "futile" {
            break;
        }
    }
    assert!(asked < passed.len(), "stopped after {asked} answers");

    let done = finish(&app, sid).await;
    assert_eq!(done["recorded"], true, "{done}");
    assert!(done.get("not_recorded").is_none(), "{done}");
    assert_eq!(done["calibration"]["trusted"], false);
    assert_eq!(done["calibration"]["n"], json!(asked));
    assert!(done["calibration"]["kappa"].as_f64().unwrap() < 0.6);
    assert!(
        done["calibration"]["evidence"].get("agreement").is_none(),
        "no agreement rate without both sides: {done}"
    );
    assert!(
        done["kappa"].is_null(),
        "the answers measure no kappa: {done}"
    );
    assert_eq!(done["trust"]["trust"], "untrusted");
    let (_, read) = admin(&app, "GET", &format!("/v1/label-sessions/{sid}"), None).await;
    assert_eq!(read["session"]["status"], "stopped");
    assert_eq!(calibrations(&app).await.len(), 1);
}
