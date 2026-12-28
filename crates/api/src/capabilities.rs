//! What this deployment's store backend can actually do, published rather than discovered.
//!
//! Before the manifest, the only way for an operator (or an SDK) to learn that a surface was missing
//! was to call it and read a 501 — after building a feature on it. `GET /v1/capabilities` turns that
//! into something you can check up front, and the startup log names every gap once, at boot, on the
//! backend the deployment actually chose.

use axum::{extract::State, http::HeaderMap, Json};
use lighttrack_store::{Capabilities, Surface};
use serde::Serialize;

use crate::error::ApiError;
use crate::guards::authenticate;
use crate::state::AppState;

pub(crate) mod routes;

use routes::DegradedRoute;

/// The manifest as served. `surfaces` is what works; `unsupported` is what answers 501, named
/// explicitly rather than left to be inferred from the first list's absences — a client that has to
/// diff two lists to find out what is missing will not do it.
#[derive(Debug, Serialize)]
pub(crate) struct CapabilitiesBody {
    pub backend: &'static str,
    pub surfaces: Vec<&'static str>,
    pub unsupported: Vec<&'static str>,
    /// The route-level consequence of `unsupported`: every `METHOD /path` that answers HTTP 501 on
    /// this backend, derived from the endpoint table rather than left for the operator to work out
    /// from `docs/PARITY.md` and a reading of the handler.
    pub unsupported_routes: Vec<String>,
    /// Routes that still answer, with less in them. A refused surface does not always remove a
    /// route — `maintenance` and `metrics` are refused on Postgres and remove none at all,
    /// narrowing `GET /v1/storage/status` to null fields — and publishing those as 501s would send
    /// an operator hunting a status code no route returns.
    pub degraded_routes: Vec<DegradedRoute>,
    /// Whether a configured usage cap is genuinely enforced under concurrent ingest. `false` means
    /// caps here are **advisory**: a burst can exceed one before it takes effect.
    pub atomic_admission: bool,
    /// A short hash of the logical schema this deployment's binary carries (M14). Backend-agnostic
    /// on purpose: two deployments on different backends but the same build answer the same thing,
    /// so "is prod running the schema this SDK was written against" is one comparison rather than a
    /// version number somebody has to remember to bump.
    pub schema_fingerprint: String,
    /// Published surface elements on their way out, with the release that removes each.
    ///
    /// Deliberately a *separate* list from `surfaces`/`unsupported`, not a fourth state of them.
    /// Those two answer "what can this deployment do", which is a property of the backend an
    /// operator chose; this answers "what does this version still promise", which is a property of
    /// the build and is the same on every backend. Folding them together would make a field that
    /// is going away next release indistinguishable from one this backend never had.
    pub deprecations: Vec<Deprecated>,
}

/// One marked element of the published surface. Flat and stringly-typed on purpose: this is read
/// by three SDKs and by `curl`, and `"POST /v1/projects/:id/benchmarks"` is the name an operator
/// already knows the thing by.
#[derive(Debug, Serialize)]
pub(crate) struct Deprecated {
    pub surface: String,
    /// The body/query field, or `null` when the whole route is going.
    pub field: Option<&'static str>,
    pub stage: &'static str,
    pub removed_in: &'static str,
    pub replacement: &'static str,
}

/// Every marker in the contract table, route-level and field-level.
///
/// Read from `lighttrack-contract` rather than kept as a second list here — a hand-kept copy is
/// exactly the drift `crates/contract` exists to end, and a deprecation nobody re-typed into the
/// manifest is one an SDK never hears about.
fn deprecations() -> Vec<Deprecated> {
    let mut out = Vec::new();
    for e in lighttrack_contract::endpoints() {
        let surface = || format!("{} {}", e.method.as_str().to_uppercase(), e.path);
        if let Some(d) = e.deprecated {
            out.push(Deprecated {
                surface: surface(),
                field: None,
                stage: d.stage.as_str(),
                removed_in: d.removed_in,
                replacement: d.replacement,
            });
        }
        for p in e.params {
            if let Some(d) = p.deprecated {
                out.push(Deprecated {
                    surface: surface(),
                    field: Some(p.name),
                    stage: d.stage.as_str(),
                    removed_in: d.removed_in,
                    replacement: d.replacement,
                });
            }
        }
    }
    out
}

impl From<Capabilities> for CapabilitiesBody {
    fn from(c: Capabilities) -> Self {
        Self {
            backend: c.backend,
            surfaces: c.surfaces.iter().map(|s| s.as_str()).collect(),
            unsupported: c.missing().iter().map(|s| s.as_str()).collect(),
            unsupported_routes: routes::unsupported(&c),
            degraded_routes: routes::degraded(&c),
            atomic_admission: c.atomic_admission,
            schema_fingerprint: c.schema_fingerprint,
            deprecations: deprecations(),
        }
    }
}

/// `GET /v1/capabilities` — any authenticated principal.
///
/// Not admin-gated: it names no data and no configuration, only which routes this deployment can
/// answer. An SDK deciding whether to offer trace views, and a project owner wondering why
/// `/v1/forecast` 501s, both need it — gating it behind the admin key would push them back to
/// probing endpoints to find out.
pub(crate) async fn get_capabilities(
    State(st): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CapabilitiesBody>, ApiError> {
    let principal = authenticate(&st, &headers).await?;
    // Declared as a read in ROUTE_SCOPES: the manifest names surfaces, never data, but a key that
    // may not read anything has no reason to enumerate what it could not reach.
    crate::auth_scopes::ensure_scope(&principal, lighttrack_core::Scope::Read)?;
    Ok(Json(st.store.capabilities().into()))
}

/// Log the backend's declaration at startup: one line for the manifest, then one `warn!` per
/// undeclared surface.
///
/// Per-surface and at `warn`, deliberately. A single line listing six missing surfaces is skimmed;
/// six lines each naming one surface and what it costs are searchable, and an operator who
/// configured a cap on Firestore should not learn that it is advisory from a support ticket.
pub(crate) fn log_posture(caps: &Capabilities) {
    tracing::info!(
        backend = caps.backend,
        surfaces = caps.surfaces.len(),
        atomic_admission = caps.atomic_admission,
        schema = %caps.schema_fingerprint,
        "store capability manifest (see docs/PARITY.md)"
    );
    if !caps.atomic_admission {
        tracing::warn!(
            backend = caps.backend,
            "usage caps are ADVISORY on this backend — admission is check-then-act, so a \
             concurrent burst can exceed a cap before it takes effect. Postgres \
             (LIGHTTRACK_DATABASE_URL=postgres://…) enforces caps atomically."
        );
    }
    for s in caps.missing() {
        tracing::warn!(
            backend = caps.backend,
            surface = s.as_str(),
            "this surface is NOT served on this backend — its routes answer HTTP 501 \
             `unsupported` rather than an empty result. {}",
            consequence(s)
        );
    }
}

/// What an operator actually loses, per surface — the sentence that makes the warning actionable.
fn consequence(s: Surface) -> &'static str {
    match s {
        Surface::EventsCore | Surface::EventFilters => {
            "This is the ingest/read floor; a backend missing it cannot serve the API at all."
        }
        Surface::Rollup => {
            "/v1/rollup is unavailable, and with it the forecast and margin surfaces that read \
             through the same primitive."
        }
        Surface::RedactionPosture => {
            "GET /v1/projects/{id}/redaction is unavailable — this deployment cannot say whether \
             its stored rows were scrubbed, or by which rule set."
        }
        Surface::RevenueReprice => {
            "POST /v1/revenue/reprice is unavailable — revenue stored at the 1:1 FX fallback cannot \
             be restated here, only re-ingested from the provider."
        }
        Surface::ScoreFilters => {
            "GET /v1/scores?rubric_id=&kind= is unavailable — verdicts here can only be listed \
             newest-first, not narrowed to one rubric or one kind of verdict."
        }
        Surface::UseCases => {
            "The /v1/projects/{id}/use-cases registry is unavailable — this deployment can group              calls by `events.name` but cannot say which call sites are SUPPOSED to exist, so              shadow usage (traffic nobody declared) and model drift are not reportable here."
        }
        Surface::Labels => {
            "POST/GET /v1/labels and GET /v1/scores?needs_review=1 are unavailable — human \
             verdicts cannot be stored here, so a calibration can only be run from a file on the \
             worker's disk and nothing can be re-used or audited."
        }
        Surface::Calibrations => {
            "GET /v1/judges/trust is unavailable and no gate can report `judge_trust` — this \
             deployment cannot say whether the judge behind a green badge has ever been checked \
             against a human."
        }
        Surface::JudgeForge => {
            "The /v1/label-splits and /v1/judge-trials routes are unavailable — `lt judges forge` \
             cannot run here. A judge that failed its labels can still be re-measured with \
             `lt judges calibrate --from-labels`, but nothing holds a sealed half to test a \
             changed judge against."
        }
        Surface::LabelSessions => {
            "The /v1/label-sessions routes are unavailable — `lt labels sprint` cannot run here. \
             Labels can still be written one at a time and calibrated with `lt judges calibrate \
             --from-labels`, but nothing owns the queue or the stopping rule."
        }
        Surface::Outcomes => {
            "POST/GET /v1/outcomes are unavailable — this deployment cannot record what happened \
             to a served answer, so a judge here can only be checked against labels somebody \
             entered by hand."
        }
        Surface::FailureModes => {
            "The /v1/failure-taxonomies, /v1/trace-screens, /v1/trace-annotations and \
             /v1/failure-modes routes are unavailable — traces can still be judged here, but \
             nothing records which kinds of failure they show or how often."
        }
        Surface::DatasetLineage => {
            "POST /v1/datasets/{id}/fork, POST /v1/datasets/{id}/items/import and the version walk \
             are unavailable — a frozen dataset is terminal here, `version` stays 1 forever, and \
             failing verdicts cannot be mined into a regression set."
        }
        Surface::Pricing => {
            "GET /v1/costs/unpriced, PUT /v1/prices/…?fill_unpriced=1 and the price history are \
             unavailable — this deployment cannot say WHICH models it failed to price, and a rate \
             added later cannot close the historical gap."
        }
        Surface::ScoreSummaries => {
            "GET /v1/quality/prompts and the prompt canary are unavailable — this deployment can              group a served prompt version'''s COST but not its quality, so a version that              regressed after promotion is visible only by reading /v1/scores by hand."
        }
        Surface::ToolCalls => {
            "GET /v1/tool-calls[/stats] answer 501 and OTLP tool spans are answered `unsupported` \
             per span — connected MCP servers' calls are not recorded here, and a trace shows no \
             tool_calls. Use SQLite or Postgres to record them."
        }
        Surface::Traces => "/v1/traces, /v1/traces/{id} and whole-trace scoring are unavailable.",
        Surface::Forecast => "/v1/forecast and the pre-emptive breach alerts are unavailable.",
        Surface::MarginBreakdowns => {
            "The per-customer margin drill-down and pricing what-if are unavailable."
        }
        Surface::MarginPolicies => {
            "Margin guardrails (/v1/projects/{id}/margin-policies) are unavailable — the forecast              sweep cannot turn a losing customer into a cap here."
        }
        Surface::Prompts => "The prompt registry (/v1/projects/{id}/prompts) is unavailable.",
        Surface::Relay => "The device relay queue (/v1/relay/*) is unavailable.",
        Surface::Devices => {
            "Device enrolment (/v1/relay/devices) is unavailable — relay work here can only be              driven by the deprecated shared LIGHTTRACK_RELAY_DEVICE_KEY, which cannot be revoked              per machine, and leases are NOT filtered by what a device can actually run."
        }
        Surface::Collective => "The collective leaderboard hub cannot store contributions here.",
        Surface::Contributions => {
            "GET /v1/collective/contributions is unavailable and POST /v1/collective/contribute \
             records nothing — so a push is never hash-gated (every scheduled one goes out, which \
             a hub's min_interval will answer 429 to) and `withdraw --all` has no list of hubs to \
             cover."
        }
        Surface::ProjectAdmin => {
            "PUT /v1/projects/{id} is unavailable — a project's redaction policy cannot be changed."
        }
        Surface::KeyAdmin => "Listing and revoking a project's API keys is unavailable.",
        Surface::LimitLifecycle => {
            "A limit rule cannot be read, updated or deleted after it is created."
        }
        Surface::Schedules => {
            "Stored recurrence (/v1/schedules) is unavailable: recurring work must be driven from              outside, by an external scheduler posting to /v1/jobs."
        }
        Surface::JobLeases => "Jobs cannot be cancelled and leases cannot be renewed.",
        Surface::Alerts => {
            "GET /v1/alerts is unavailable: alerts are still delivered, but nothing records what \
             fired, whether it landed, or who acknowledged it — and deduplication falls back to \
             each replica's own memory, so a multi-instance deployment alerts once per instance."
        }
        Surface::AlertRouting => {
            "Per-project alert channels (/v1/projects/{id}/alert-channels) are unavailable — every \
             alert goes to the env-configured destinations only."
        }
        Surface::Maintenance => {
            "Disk accounting and the maintenance sweep are the managed service's job here."
        }
        Surface::Metrics => "The store reports no latency profile of its own.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_names_both_halves() {
        let caps = Capabilities::new("test", &[Surface::EventsCore, Surface::Traces], true);
        let body = CapabilitiesBody::from(caps);
        assert_eq!(body.backend, "test");
        assert!(body.surfaces.contains(&"traces"));
        assert!(
            body.unsupported.contains(&"relay"),
            "the gaps are named, not left to be inferred: {:?}",
            body.unsupported
        );
        assert_eq!(
            body.surfaces.len() + body.unsupported.len(),
            Surface::ALL.len(),
            "every surface appears in exactly one of the two lists"
        );
    }

    /// The schema fingerprint is published, not merely computed — the whole point is that a client
    /// can compare two deployments without reading either one's database.
    #[test]
    fn the_body_publishes_the_schema_fingerprint() {
        let body = CapabilitiesBody::from(Capabilities::new("test", &[Surface::EventsCore], true));
        assert_eq!(
            body.schema_fingerprint,
            lighttrack_store::schema_fingerprint(),
            "the served fingerprint must be the model's own"
        );
        assert!(body.schema_fingerprint.starts_with("sha256-"));
    }

    /// The removal half of the manifest: a marker in the contract table must reach the served
    /// body, and it must stay OUT of the two capability lists, which answer a different question.
    #[test]
    fn the_body_publishes_the_removal_markers() {
        let body = CapabilitiesBody::from(Capabilities::new("test", &[Surface::EventsCore], true));
        let d = body
            .deprecations
            .iter()
            .find(|d| d.field == Some("target"))
            .expect("the marked `target` body field must be advertised on the manifest");
        assert_eq!(d.surface, "POST /v1/projects/{id}/benchmarks");
        assert_eq!(d.removed_in, "0.2.0");
        assert!(
            !d.replacement.is_empty(),
            "a marker must name a way forward"
        );
        for name in body.surfaces.iter().chain(body.unsupported.iter()) {
            assert_ne!(*name, "target", "removal is not a backend capability state");
        }
    }

    /// Every surface has a sentence saying what its absence costs; a fallback would let a new
    /// surface ship with a warning that tells the operator nothing.
    #[test]
    fn every_surface_has_a_consequence() {
        for &s in Surface::ALL {
            assert!(!consequence(s).is_empty(), "{s:?}");
        }
    }
}
