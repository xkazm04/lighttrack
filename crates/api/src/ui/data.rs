//! The viewer's reads. Each one replays the JSON API's own handler with the browser's headers, so a
//! page can never see more than `curl` with the same key would: the same `authenticate`, the same
//! `resolve_read_project`, the same scope inside the store query. The viewer owns no query of its
//! own except the event join, which uses the scoped point read `GET /v1/events/{id}` makes.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Uri};
use serde::de::DeserializeOwned;
use serde_json::Value;

use lighttrack_core::stats::CorrectedEstimate;
use lighttrack_core::{
    Benchmark, BenchmarkMatrix, BenchmarkRun, CalibrationRecord, Label, LlmEvent, Score,
    ToolCallStats,
};

use super::fmt::enc;
use super::judge_context::JudgeSetup;
use crate::auth::{AuthMode, Principal};
use crate::baseline_view::TrustAnswer;
use crate::error::{ApiError, ErrorCode};
use crate::guards::{authenticate, bearer};
use crate::state::{spawn_db, AppState};
use crate::{
    benchmark_matrices, benchmarks, benchmarks_corrected, judges, labels, projects, rubrics,
    scores, tool_calls,
};

/// Why a page could not be rendered, in the vocabulary the page answers with.
#[derive(Debug)]
pub(crate) enum UiError {
    /// No usable key: the page asks for one. `Some` carries the server's reason (expired, invalid).
    NeedKey(Option<String>),
    /// A key that is valid but may not read this (another project, a write-only key).
    Denied(String),
    NotFound(String),
    Failed(String),
}

impl From<ApiError> for UiError {
    fn from(e: ApiError) -> Self {
        let msg = e.to_string();
        match e.code() {
            ErrorCode::Unauthorized | ErrorCode::KeyExpired => UiError::NeedKey(Some(msg)),
            ErrorCode::Forbidden | ErrorCode::ProjectDisabled => UiError::Denied(msg),
            ErrorCode::NotFound => UiError::NotFound(msg),
            _ => UiError::Failed(msg),
        }
    }
}

pub(crate) type UiResult<T> = Result<T, UiError>;

/// One authenticated reader for one page render.
pub(crate) struct Reader {
    st: AppState,
    headers: HeaderMap,
    pub(crate) principal: Principal,
}

/// A query string, parsed by the handler's own extractor so an id is decoded exactly as the API
/// decodes it.
fn query<T: DeserializeOwned>(path_and_query: &str) -> UiResult<Query<T>> {
    let uri: Uri = path_and_query
        .parse()
        .map_err(|e| UiError::Failed(format!("bad query: {e}")))?;
    Query::try_from_uri(&uri).map_err(|e| UiError::Failed(format!("bad query: {e}")))
}

impl Reader {
    /// Authenticate once per page. A keyless request to an enforced server is answered with the
    /// key prompt *without* calling `authenticate`, so opening the page is not metered as a failed
    /// credential attempt by the auth throttle.
    pub(crate) async fn open(st: &AppState, headers: &HeaderMap) -> UiResult<Self> {
        if st.auth_mode == AuthMode::Enforced && bearer(headers).is_none() {
            return Err(UiError::NeedKey(None));
        }
        let principal = authenticate(st, headers).await?;
        Ok(Self {
            st: st.clone(),
            headers: headers.clone(),
            principal,
        })
    }

    fn s(&self) -> State<AppState> {
        State(self.st.clone())
    }

    /// The projects this caller can see: every project for admin/dev, and only its own for a
    /// project key (which `GET /v1/projects` would refuse outright).
    pub(crate) async fn projects(&self) -> UiResult<Vec<String>> {
        if let Some(own) = self.principal.scope_owned() {
            return Ok(vec![own]);
        }
        let all = projects::list_projects(self.s(), self.headers.clone())
            .await?
            .0;
        Ok(all
            .into_iter()
            .filter(|p| p.enabled)
            .map(|p| p.id)
            .collect())
    }

    pub(crate) async fn benchmarks(&self, project: &str) -> UiResult<Vec<Benchmark>> {
        let path = Path(project.to_string());
        Ok(
            benchmarks::list_benchmarks(self.s(), self.headers.clone(), path)
                .await?
                .0,
        )
    }

    pub(crate) async fn runs(&self, benchmark: &str) -> UiResult<Vec<BenchmarkRun>> {
        let path = Path(benchmark.to_string());
        Ok(
            benchmarks::list_benchmark_runs(self.s(), self.headers.clone(), path)
                .await?
                .0,
        )
    }

    pub(crate) async fn benchmark(&self, id: &str) -> UiResult<Benchmark> {
        let path = Path(id.to_string());
        Ok(
            benchmarks::get_benchmark(self.s(), self.headers.clone(), path)
                .await?
                .0,
        )
    }

    /// A run's verdicts in case order (the handler already orders by `case_index`).
    pub(crate) async fn run_scores(&self, run: &str) -> UiResult<Vec<Score>> {
        let q = query(&format!("/?run={}", enc(run)))?;
        Ok(scores::get_scores(self.s(), self.headers.clone(), q)
            .await?
            .0)
    }

    /// The newest stored comparison matrix; `None` is the ordinary answer for a benchmark whose runs
    /// were single-target, not an error.
    pub(crate) async fn matrix(&self, benchmark: &str) -> UiResult<Option<BenchmarkMatrix>> {
        let path = Path((benchmark.to_string(), "latest".to_string()));
        match benchmark_matrices::get_benchmark_matrix(self.s(), self.headers.clone(), path).await {
            Ok(m) => Ok(Some(m.0)),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The project's per-tool production numbers since `since` (`GET /v1/tool-calls/stats`). `None`
    /// when the backend records no tool calls (501), which the Tools page says in words.
    pub(crate) async fn tool_stats(
        &self,
        project: &str,
        since: Option<&str>,
    ) -> UiResult<Option<Vec<ToolCallStats>>> {
        let mut q = format!("/?project={}", enc(project));
        if let Some(s) = since {
            q.push_str(&format!("&since={}", enc(s)));
        }
        match tool_calls::tool_call_stats(self.s(), self.headers.clone(), query(&q)?).await {
            Ok(rows) => Ok(Some(rows.0)),
            Err(e) if e.code() == ErrorCode::Unsupported => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The newest comparison's pass rates restated from human labels, one row per target run.
    /// Empty when the benchmark has no stored comparison, or the backend cannot serve one.
    pub(crate) async fn corrected(&self, benchmark: &str) -> UiResult<Vec<CorrectedEstimate>> {
        let (path, q) = (Path(benchmark.to_string()), query("/")?);
        match benchmarks_corrected::benchmark_corrected(self.s(), self.headers.clone(), path, q)
            .await
        {
            Ok(r) => Ok(r.0.targets),
            Err(e) if matches!(e.code(), ErrorCode::NotFound | ErrorCode::Unsupported) => {
                Ok(Vec::new())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The project's calibration ledger, newest first. One page of 1000 is the history a card can
    /// draw; older rows are the API's to page.
    pub(crate) async fn calibrations(&self, project: &str) -> UiResult<Vec<CalibrationRecord>> {
        let q = query(&format!("/?project={}&limit=1000", enc(project)))?;
        let v = labels::list_calibrations(self.s(), self.headers.clone(), q)
            .await?
            .0;
        let mut rows: Vec<CalibrationRecord> = field(&v, "calibrations")?;
        rows.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        Ok(rows)
    }

    pub(crate) async fn trust(
        &self,
        project: &str,
        judge: &str,
        rubric_id: Option<&str>,
        dimension: Option<&str>,
    ) -> UiResult<TrustAnswer> {
        let mut qs = format!("/?project={}&judge={}", enc(project), enc(judge));
        if let Some(r) = rubric_id {
            qs.push_str(&format!("&rubric_id={}", enc(r)));
        }
        if let Some(d) = dimension {
            qs.push_str(&format!("&dimension={}", enc(d)));
        }
        let q = query(&qs)?;
        Ok(judges::judge_trust(self.s(), self.headers.clone(), q)
            .await?
            .0)
    }

    /// The rubric's display name, read through its JSON view. `None` when the rubric is gone: the
    /// card then shows the id it was judged against rather than failing the page.
    pub(crate) async fn rubric_name(&self, id: &str) -> UiResult<Option<String>> {
        let v = self.rubric(id).await?;
        Ok(v.get("name").and_then(Value::as_str).map(str::to_string))
    }

    /// What the rubric tells the judge, the same way: nothing said when the rubric is gone.
    pub(crate) async fn judge_setup(&self, id: &str) -> UiResult<JudgeSetup> {
        Ok(JudgeSetup::of(&self.rubric(id).await?))
    }

    /// The rubric's JSON view, `Null` when it is gone.
    async fn rubric(&self, id: &str) -> UiResult<Value> {
        let path = Path(id.to_string());
        match rubrics::get_rubric(self.s(), self.headers.clone(), path).await {
            Ok(view) => Ok(serde_json::to_value(&view.0).unwrap_or(Value::Null)),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(Value::Null),
            Err(e) => Err(e.into()),
        }
    }

    /// Every human label on this rubric in the project, paged to the end (bounded): the drill-in
    /// joins them to its cases in memory instead of asking once per case.
    pub(crate) async fn labels(&self, project: &str, rubric_id: &str) -> UiResult<Vec<Label>> {
        let mut out: Vec<Label> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut qs = format!(
                "/?project={}&rubric_id={}&limit=1000",
                enc(project),
                enc(rubric_id)
            );
            if let Some(c) = &cursor {
                qs.push_str(&format!("&cursor={}", enc(c)));
            }
            let v = labels::list_labels(self.s(), self.headers.clone(), query(&qs)?)
                .await?
                .0;
            out.extend(field::<Vec<Label>>(&v, "labels")?);
            cursor = v
                .get("next_cursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// The events a run's verdicts judged, read in ONE blocking task with the caller's scope in
    /// every query — the scoped point read `GET /v1/events/{id}` makes, without a round trip per
    /// case. Another project's event is simply absent, exactly as the endpoint answers 404.
    pub(crate) async fn events(&self, ids: Vec<String>) -> UiResult<HashMap<String, LlmEvent>> {
        let store = self.st.store.clone();
        let scope = self.principal.scope_owned();
        let found = spawn_db(move || {
            let mut m = HashMap::new();
            for id in ids {
                if let Some(ev) = store.get_event(scope.as_deref().into(), &id)? {
                    m.insert(id, ev);
                }
            }
            Ok(m)
        })
        .await?;
        Ok(found)
    }
}

fn field<T: DeserializeOwned>(v: &Value, key: &str) -> UiResult<T> {
    serde_json::from_value(v.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|e| UiError::Failed(format!("unexpected '{key}' shape: {e}")))
}
