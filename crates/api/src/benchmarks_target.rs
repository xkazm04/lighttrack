//! Validating a benchmark's target matrix at the door: the comparison rows, the registry prompts
//! they name, and — for an `Http` target — where it is allowed to point.
//!
//! Split out of [`crate::benchmarks`] because a target stopped being inert data. It now describes
//! **outbound work the server will later cause**: a URL a worker POSTs each case to, and a registry
//! name a worker fetches content from. Both are refusable facts, and both are better refused when
//! the benchmark is written than discovered by the run that was supposed to gate a deploy.

use lighttrack_core::{url_host, BenchTarget, TargetKind};

use crate::credential_boundary::Boot;
use crate::error::ApiError;
use crate::state::{spawn_db, AppState};

/// Vet an `Http` target's URL before it is stored.
///
/// A benchmark target is operator-supplied and a worker will POST to it unattended, from inside the
/// deployment's network, once per case — which is a server-side request forgery primitive if it may
/// name anything. So: **https only** (a benchmark case carries the operator's prompts and reference
/// answers; plaintext is not a trade we make for them) and **no private, loopback, link-local or
/// otherwise internal address**, whether written as a literal or as a name we can recognise.
///
/// A name that resolves to a private address at *call* time still gets through — DNS is not ours to
/// pin here, and a check that pretended otherwise would be security theatre. This refuses the
/// straightforward mistakes and the straightforward abuses; the endpoint's own signature check
/// ([`lighttrack_engine::http_target`]) is what makes the traffic attributable.
///
/// [`Boot::LoopbackOnly`] — unauthenticated, bound to loopback, serving loopback `Host` names only
/// — additionally accepts an `http://` or `https://` endpoint **on this machine** (`127.0.0.0/8`,
/// `::1`, `localhost`). The SSRF argument above is about a remote caller aiming the worker at
/// something inside the deployment; in this posture no remote caller can reach the API at all, and
/// the endpoint on loopback is the operator's own process — the service a CI gate just started.
/// Every other host is vetted exactly as before, so a private or metadata address stays refused.
pub(crate) fn vet_target_url(url: &str, boot: &Boot) -> Result<(), String> {
    if *boot == Boot::LoopbackOnly {
        let scheme = url.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
        // `url_host` has already stripped port and brackets, so this is a bare name or address.
        let local = url_host(url).is_some_and(|h| {
            h == "localhost"
                || h.parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if local && matches!(scheme.as_deref(), Some("http" | "https")) {
            return Ok(());
        }
    }
    let scheme = url.split_once("://").map(|(s, _)| s.to_ascii_lowercase());
    match scheme.as_deref() {
        Some("https") => {}
        Some(other) => {
            return Err(format!(
                "http target url must use https (got '{other}'): a benchmark case carries your \
                 prompts and reference answers"
            ))
        }
        None => return Err(format!("http target url '{url}' is not an absolute url")),
    }
    let host = url_host(url).ok_or_else(|| format!("http target url '{url}' has no host"))?;
    if let Some(reason) = private_host_reason(&host) {
        return Err(format!(
            "http target url host '{host}' is refused ({reason}); a benchmark target must be an \
             endpoint reachable as a public service, not an address inside the deployment"
        ));
    }
    Ok(())
}

/// Why `host` is not an acceptable benchmark target, or `None` when it is fine.
fn private_host_reason(host: &str) -> Option<&'static str> {
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return ipv4_reason(ip);
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        if let Some(v4) = ip.to_ipv4_mapped() {
            return ipv4_reason(v4).or(Some("ipv4-mapped private address"));
        }
        if ip.is_loopback() {
            return Some("loopback");
        }
        if ip.is_unspecified() {
            return Some("unspecified address");
        }
        if ip.is_multicast() {
            return Some("multicast");
        }
        let seg = ip.segments()[0];
        if seg & 0xfe00 == 0xfc00 {
            return Some("unique-local address");
        }
        if seg & 0xffc0 == 0xfe80 {
            return Some("link-local address");
        }
        return None;
    }
    // A name. Refuse the ones that mean "inside", including a bare single-label host — which on a
    // container network is exactly how a neighbouring service is addressed.
    if host == "localhost" {
        return Some("loopback name");
    }
    for suffix in [".localhost", ".local", ".internal", ".localdomain"] {
        if host.ends_with(suffix) {
            return Some("internal-only name suffix");
        }
    }
    if !host.contains('.') {
        return Some("single-label host name resolves only inside the local network");
    }
    None
}

fn ipv4_reason(ip: std::net::Ipv4Addr) -> Option<&'static str> {
    let [a, b, ..] = ip.octets();
    if ip.is_loopback() {
        return Some("loopback");
    }
    if ip.is_private() {
        return Some("private range");
    }
    if ip.is_link_local() {
        return Some("link-local (cloud metadata lives here)");
    }
    if ip.is_unspecified() {
        return Some("unspecified address");
    }
    if ip.is_multicast() || ip.is_broadcast() {
        return Some("multicast/broadcast");
    }
    if a == 100 && (64..128).contains(&b) {
        return Some("carrier-grade NAT range");
    }
    None
}

/// Validate the stored `target` field before it reaches the store.
///
/// An **array** is unambiguously a comparison matrix and must deserialize as `Vec<BenchTarget>`; a
/// malformed one is rejected here (400) rather than silently degrading to a different benchmark
/// mode at run time. Non-array targets (null / object / string) are legacy free-form and pass
/// through untouched. Returns the parsed matrix so the caller can check what it *names*.
pub(crate) fn validate_target_matrix(
    target: &serde_json::Value,
) -> Result<Vec<BenchTarget>, String> {
    validate_target_matrix_for(target, &Boot::Open)
}

/// [`validate_target_matrix`] with an `Http` target's URL vetted under the API's boot posture.
pub(crate) fn validate_target_matrix_for(
    target: &serde_json::Value,
    boot: &Boot,
) -> Result<Vec<BenchTarget>, String> {
    if !target.is_array() {
        return Ok(Vec::new());
    }
    let targets: Vec<BenchTarget> = serde_json::from_value(target.clone()).map_err(|e| {
        format!(
            "`target` is an array but not a valid comparison matrix (expected [{{provider, model, \
             system_prompt?, label?, prompt_ref?, kind?}}, ...]): {e}"
        )
    })?;
    for t in &targets {
        if let Some(r) = &t.prompt_ref {
            r.validate()?;
        }
        if let TargetKind::Http { url } = &t.kind {
            vet_target_url(url, boot)?;
        }
        // Track residue (M32): a `served` target generates nothing — it is the served arm of a
        // traffic replay, read back from events. In a stored matrix it would be a row no run
        // could fill, discovered by the run.
        if t.kind == TargetKind::Served {
            return Err(
                "a `served` target cannot be part of a benchmark matrix: it is the served arm of \
                 a traffic replay (`lt-runner replay`, POST /v1/replays), which generates nothing"
                    .to_string(),
            );
        }
        // Track residue (M32): an `agent` target is storable — a spec lands as a benchmark — but
        // only one a runner could run: a harness this build drives, config paths that stay inside
        // the checkout, and none of the fields that state a model target's instructions.
        t.validate_agent()
            .map_err(|e| format!("target '{}': {e}", t.display_label()))?;
        // A ceiling no run could pass is a typo, and this benchmark may be what gates a deploy.
        if let Some(l) = &t.limits {
            l.validate()?;
        }
    }
    Ok(targets)
}

/// Every registry prompt this matrix names must exist in the benchmark's project.
///
/// A typo'd `prompt_ref` is otherwise found by the run that was supposed to gate a promotion — the
/// worst possible moment and the least legible error. Refused as a 400 at write time instead.
///
/// A backend without the prompt registry (`Unsupported` → 501) cannot answer, and refusing every
/// resolvable benchmark there would be worse than not checking: the run still resolves through the
/// API, which will 501 legibly. So an unsupported registry means "cannot verify", not "invalid".
pub(crate) async fn ensure_prompt_refs_exist(
    st: &AppState,
    project_id: &str,
    targets: &[BenchTarget],
) -> Result<(), ApiError> {
    let mut names: Vec<String> = targets
        .iter()
        .filter_map(|t| t.prompt_ref.as_ref().map(|r| r.name.clone()))
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        let store = st.store.clone();
        let (pid, n) = (project_id.to_string(), name.clone());
        match spawn_db(move || store.get_prompt(&pid, &n)).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Err(ApiError::bad_request(format!(
                    "target prompt_ref names '{name}', which is not a prompt in this project"
                )))
            }
            Err(e) if e.is_unsupported() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn non_array_targets_pass_through() {
        assert!(validate_target_matrix(&json!(null)).unwrap().is_empty());
        assert!(validate_target_matrix(&json!({ "endpoint": "https://x" }))
            .unwrap()
            .is_empty());
        assert!(validate_target_matrix(&json!("legacy")).unwrap().is_empty());
    }

    #[test]
    fn valid_matrix_ok_malformed_rejected() {
        assert_eq!(
            validate_target_matrix(&json!([{ "provider": "openai", "model": "gpt-4o" }]))
                .unwrap()
                .len(),
            1
        );
        // Missing required `provider` → rejected (would otherwise silently degrade to simple mode).
        assert!(validate_target_matrix(&json!([{ "model": "x" }])).is_err());
        assert!(validate_target_matrix(&json!(["nope"])).is_err());
    }

    /// A per-case ceiling that no run could ever pass is a typo, and this benchmark may be what
    /// gates a deploy — so it is a 400 at write time rather than a target that goes red forever.
    #[test]
    fn an_impossible_case_limit_is_refused_at_the_door() {
        let with = |limits: serde_json::Value| {
            validate_target_matrix(&json!([{
                "provider": "openai", "model": "gpt-4o", "limits": limits
            }]))
        };
        assert!(with(json!({ "max_cost_usd": 0.01, "max_latency_ms": 2000 })).is_ok());
        assert!(with(json!({ "max_cost_usd": 0 })).is_err());
        assert!(with(json!({ "max_latency_ms": 0 })).is_err());
        // …and a matrix that sets none keeps working exactly as it did.
        assert!(
            validate_target_matrix(&json!([{ "provider": "openai", "model": "gpt-4o" }])).is_ok()
        );
    }

    #[test]
    fn a_contradictory_prompt_ref_is_refused_at_the_door() {
        let e = validate_target_matrix(&json!([{
            "provider": "openai", "model": "gpt-4o",
            "prompt_ref": { "name": "p", "version": 3, "label": "production" }
        }]))
        .expect_err("both version and label is ambiguous");
        assert!(e.contains("at most one"), "{e}");
        // One or the other is fine.
        assert!(validate_target_matrix(&json!([{
            "provider": "openai", "model": "gpt-4o",
            "prompt_ref": { "name": "support-reply", "label": "production" }
        }]))
        .is_ok());
    }

    /// Track residue (M32): a spec with an `agent` target lands as a stored matrix, so the door
    /// accepts one a runner could run and refuses, by name, one it could not.
    #[test]
    fn an_agent_target_is_storable_only_when_a_runner_could_run_it() {
        let agent = |kind: serde_json::Value| {
            validate_target_matrix(&json!([{
                "provider": "claude", "model": "sonnet", "label": "with-skills", "kind": kind
            }]))
        };
        let ok = agent(json!({
            "type": "agent", "harness": "claude-code",
            "config": ["CLAUDE.md", ".claude/skills"], "config_ref": "main"
        }))
        .expect("a runnable agent target");
        assert!(ok[0].kind.is_agent());
        let e = agent(json!({ "type": "agent", "harness": "aider", "config": [] }))
            .expect_err("a harness this build does not drive");
        assert!(e.contains("`aider`") && e.contains("with-skills"), "{e}");
        let e = agent(json!({ "type": "agent", "harness": "claude-code", "config": ["../x"] }))
            .expect_err("a path that leaves the checkout");
        assert!(e.contains("../x"), "{e}");
        let e = agent(json!({
            "type": "agent", "harness": "claude-code", "config": [], "config_ref": "--exec=x"
        }))
        .expect_err("a ref git would read as an option");
        assert!(e.contains("config_ref"), "{e}");
    }

    #[test]
    fn an_http_target_must_be_https_and_public() {
        let http = |url: &str| {
            validate_target_matrix(&json!([{
                "provider": "acme", "model": "rag",
                "kind": { "type": "http", "url": url }
            }]))
        };
        assert!(http("https://rag.acme.com/answer").is_ok());
        assert!(http("http://rag.acme.com/answer").is_err(), "plaintext");
        assert!(http("/answer").is_err(), "relative");
    }

    #[test]
    fn the_addresses_that_make_this_an_ssrf_primitive_are_all_refused() {
        // A worker POSTs to this URL unattended from inside the deployment. Each of these is a way
        // to aim that at something that is not a benchmark target.
        for url in [
            "https://127.0.0.1/x",             // loopback
            "https://localhost/x",             // …by name
            "https://api.localhost/x",         // …by suffix
            "https://10.1.2.3/x",              // RFC1918
            "https://192.168.0.9/x",           //
            "https://172.16.4.4/x",            //
            "https://169.254.169.254/latest/", // cloud metadata — the classic
            "https://100.64.0.1/x",            // CGNAT
            "https://[::1]/x",                 // v6 loopback
            "https://[fd00::1]/x",             // v6 unique-local
            "https://[fe80::1]/x",             // v6 link-local
            "https://[::ffff:10.0.0.1]/x",     // v4-mapped private
            "https://db/x",                    // single-label container host
            "https://payments.internal/x",     // internal suffix
            "https://printer.local/x",         //
        ] {
            let e = vet_target_url(url, &Boot::Open).expect_err(url);
            assert!(
                e.contains("refused") || e.contains("https") || e.contains("absolute"),
                "{url}: {e}"
            );
        }
        // …while ordinary public endpoints are untouched.
        for url in [
            "https://rag.acme.com/answer",
            "https://8.8.8.8/answer",
            "https://eval.example.co.uk:8443/v1/answer",
        ] {
            assert!(vet_target_url(url, &Boot::Open).is_ok(), "must allow {url}");
        }
    }

    /// The unauthenticated loopback first run (and the ephemeral API a CI gate starts) is the one
    /// posture where "a service on this machine" is the operator's own process, not an SSRF aim:
    /// nothing off the machine can reach the API to plant such a target. It — and only it — may
    /// name a loopback endpoint, over plain http.
    #[test]
    fn a_loopback_first_run_may_target_a_service_on_this_machine() {
        let lo = Boot::LoopbackOnly;
        for url in [
            "http://127.0.0.1:3000/x",
            "https://127.0.0.1/x",
            "http://127.9.9.9:8080/answer",
            "http://localhost:3000/x",
            "http://[::1]:3000/x",
        ] {
            assert!(
                vet_target_url(url, &lo).is_ok(),
                "loopback-only must allow {url}"
            );
        }
        // Every other posture keeps today's refusal.
        for url in [
            "http://127.0.0.1:3000/x",
            "https://127.0.0.1/x",
            "http://localhost/x",
        ] {
            assert!(
                vet_target_url(url, &Boot::Open).is_err(),
                "open must refuse {url}"
            );
        }
        // Loopback-only widens exactly one thing: this machine. Private networks, metadata and
        // plaintext to a public host stay refused.
        for url in [
            "http://10.1.2.3/x",
            "https://10.1.2.3/x",
            "https://169.254.169.254/latest/",
            "http://rag.acme.com/answer",
            "http://localhost.evil.example/x",
            "https://db/x",
        ] {
            assert!(
                vet_target_url(url, &lo).is_err(),
                "loopback-only must refuse {url}"
            );
        }
        assert!(vet_target_url("https://rag.acme.com/answer", &lo).is_ok());
    }

    #[test]
    fn the_matrix_validator_threads_the_posture_to_the_url_check() {
        let target = json!([{
            "provider": "http", "model": "svc",
            "kind": { "type": "http", "url": "http://127.0.0.1:3000/answer" }
        }]);
        assert!(validate_target_matrix_for(&target, &Boot::LoopbackOnly).is_ok());
        assert!(validate_target_matrix_for(&target, &Boot::Open).is_err());
        assert!(validate_target_matrix(&target).is_err());
    }
}
