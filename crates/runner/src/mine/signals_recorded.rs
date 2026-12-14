//! The two judge-only signals: events a recorded replay lost, and events already collected in
//! the benchmark's regression dataset. Neither comes with a reference, so neither carries a proof.

use anyhow::{Context, Result};
use serde_json::Value;

use lighttrack_core::DatasetItem;

use super::signals::{Ctx, Mined, Row, REGRESSION, REPLAY_LOST};
use crate::dataset_import::enc;
use crate::http::get;

const REPLAY_PAGE: usize = 50;

/// Mine the events recorded replays listed under `lost`.
pub(crate) fn replays(cx: &Ctx, out: &mut Mined) -> Result<()> {
    let pid = enc(&cx.bench.project_id);
    let listed: Value = get(
        cx.cli,
        cx.http,
        &format!("/v1/replays?project={pid}&limit={REPLAY_PAGE}"),
    )
    .context("listing the project's replays (drop `replays` from --from to skip them)")?;
    for r in listed["replays"].as_array().into_iter().flatten() {
        let Some(id) = r["id"].as_str() else { continue };
        if r["aa"].as_bool().unwrap_or(false) {
            out.skip("replay_aa", 1);
            continue;
        }
        if r["transitions"]["lost"].as_u64().unwrap_or(0) == 0 {
            continue;
        }
        let full: Value = get(
            cx.cli,
            cx.http,
            &format!("/v1/replays/{}?project={pid}", enc(id)),
        )
        .with_context(|| format!("reading replay {id}"))?;
        if full["pending"].as_bool().unwrap_or(false) || full["replay"].is_null() {
            out.skip("replay_pending", 1);
            continue;
        }
        for flip in full["replay"]["flips"]["lost"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let also = flip["also"].as_array().into_iter().flatten();
            for ev in std::iter::once(&flip["event_id"]).chain(also) {
                if let Some(ev) = ev.as_str() {
                    out.rows.push(Row {
                        event: ev.to_string(),
                        signal: REPLAY_LOST,
                        policy: None,
                        reference: None,
                        replay: Some(id.to_string()),
                    });
                }
            }
        }
    }
    Ok(())
}

/// Mine the events already collected in the benchmark's `regression_dataset`.
pub(crate) fn regression(cx: &Ctx, out: &mut Mined) -> Result<()> {
    let Some(name) = cx.bench.regression_dataset() else {
        return Ok(());
    };
    let versions: Vec<Value> = get(
        cx.cli,
        cx.http,
        &format!(
            "/v1/projects/{}/datasets/versions?name={}",
            enc(&cx.bench.project_id),
            enc(name)
        ),
    )
    .with_context(|| format!("listing versions of regression dataset '{name}'"))?;
    let Some(id) = versions.first().and_then(|d| d["id"].as_str()) else {
        return Ok(());
    };
    let items: Vec<DatasetItem> = get(cx.cli, cx.http, &format!("/v1/datasets/{id}/items"))
        .with_context(|| format!("reading regression dataset '{name}'"))?;
    let mut unsourced = 0usize;
    for it in items {
        match it.source_event_id {
            Some(ev) => out.rows.push(Row {
                event: ev,
                signal: REGRESSION,
                policy: None,
                reference: None,
                replay: None,
            }),
            None => unsourced += 1,
        }
    }
    out.skip("regression_item_without_event", unsourced);
    Ok(())
}
