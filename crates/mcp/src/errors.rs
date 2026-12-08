//! Status-aware error translation. The API's failures reach the client as `HTTP {code}: {body}`
//! (see [`crate::client`]); a bare code isn't actionable to an agent, so we prepend a short line that
//! says *what to do about it* while preserving the original body verbatim underneath. Non-HTTP errors
//! (transport failures, our own argument validation) pass through unchanged.

/// Translate a client error string into agent-facing guidance + the preserved original.
pub(crate) fn map_error(raw: &str) -> String {
    match parse_http(raw) {
        // The prompt-registry promotion gate returns 409 with a "promotion blocked: …" body naming
        // the actual refusal. The reason is the API's, carried verbatim; the headline asserts no
        // cause of its own (the gate has several: regression, unscored, wrong version, incomplete,
        // incomparable baseline) and only the hint beneath it is keyed on which one fired.
        Some((409, body)) if body.contains("promotion blocked") => {
            let hint = promotion_hint(body)
                .map(|h| format!("\n\nnext step: {h}"))
                .unwrap_or_default();
            format!("error: promotion refused by the registry gate (HTTP 409)\n\n{body}{hint}")
        }
        // 501 is the store saying "this surface is not implemented by my backend" — a permanent
        // capability gap, not an outage (so no "is the server healthy?") and not empty data. Name
        // the surface when the API's message does, and point at the manifest of what IS served.
        Some((501, body)) => {
            let what = unsupported_surface(body).unwrap_or_else(|| "this surface".to_string());
            format!(
                "error: this backend does not serve {what} — a permanent gap of the configured store, \
                 not an outage; retrying will not help. get_capabilities lists what it does serve.\n\n{body}"
            )
        }
        Some((code, body)) => match guidance(code) {
            // 429 and other 4xx already carry a human-facing body (the breach details / bad-request
            // message); show it without inventing guidance that might contradict it.
            None => format!("error: {body}"),
            Some(g) => format!("error: {g}\n\n{body}"),
        },
        None => format!("error: {raw}"),
    }
}

/// The surface named by the API's `unsupported` message (`"{surface} is not supported by this store
/// backend"`), read from the error body's JSON when it parses.
fn unsupported_surface(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let msg = v.pointer("/error/message")?.as_str()?;
    let surface = msg.strip_suffix(" is not supported by this store backend")?;
    (!surface.is_empty()).then(|| surface.to_string())
}

/// Guidance keyed on the refusal family the API named. `None` for an unrecognised reason: the
/// body already says it, and an invented hint could contradict a refusal added later.
fn promotion_hint(body: &str) -> Option<&'static str> {
    // Order matters: the more specific phrases first.
    if body.contains("baseline not comparable") || body.contains("not comparable") {
        Some("the stored baseline cannot be compared with this run; re-run the benchmark against a frozen dataset with the same judge and rubric, or re-baseline.")
    } else if body.contains("generated with prompt version")
        || body.contains("resolved_prompt_version")
    {
        Some("the run did not exercise the version being promoted; re-run the benchmark for that version with a worker that resolves prompt refs.")
    } else if body.contains("is incomplete") {
        Some("the run stopped early; re-run the benchmark to completion.")
    } else if body.contains("no scored run") || body.contains("no run that scored") {
        Some("run the linked benchmark for this version, then retry the promotion.")
    } else if body.contains("regressed") || body.contains("significantly below") {
        Some("improve the version and re-run the benchmark, or re-check the baseline.")
    } else {
        None
    }
}

/// The one-line remediation for a status class, or `None` when the body speaks for itself.
fn guidance(code: u16) -> Option<&'static str> {
    match code {
        401 | 403 => {
            Some("authentication failed — set LIGHTTRACK_KEY (and an admin key for write tools).")
        }
        // A 404 also covers "belongs to another project": every read carries the key's tenant
        // scope, so a foreign id is not found rather than refused (M17). The agent should not read
        // one as evidence that the id exists somewhere else.
        404 => Some(
            "not found — check the id (list it first with the matching list_* tool). An id that belongs to another project reads the same way: this key cannot see it.",
        ),
        429 => None, // the breach body names the limit that was hit
        c if c >= 500 => {
            Some("LightTrack API error — is the server healthy? (try the /health endpoint).")
        }
        _ => None, // other 4xx: the API's message is already descriptive
    }
}

/// Split `HTTP {code}: {body}` back into its parts. `None` for any other error shape.
fn parse_http(raw: &str) -> Option<(u16, &str)> {
    let rest = raw.strip_prefix("HTTP ")?;
    let (code, body) = rest.split_once(": ")?;
    Some((code.parse().ok()?, body))
}

#[cfg(test)]
mod tests {
    use super::map_error;

    #[test]
    fn auth_codes_get_credential_guidance() {
        for code in [401, 403] {
            let out = map_error(&format!("HTTP {code}: {{\"error\":\"nope\"}}"));
            assert!(out.contains("authentication failed"), "{out}");
            assert!(out.contains("LIGHTTRACK_KEY"));
            assert!(
                out.contains("{\"error\":\"nope\"}"),
                "body preserved: {out}"
            );
        }
    }

    #[test]
    fn not_found_points_at_list_tools() {
        let out = map_error("HTTP 404: {\"error\":{\"message\":\"limit rule 'x' not found\"}}");
        assert!(out.contains("not found — check the id"));
        assert!(out.contains("list_* tool"));
        assert!(out.contains("limit rule 'x' not found"));
    }

    #[test]
    fn rate_limit_surfaces_the_breach_body_without_generic_guidance() {
        let body = "{\"error\":{\"message\":\"ingest blocked: over daily cost limit\"}}";
        let out = map_error(&format!("HTTP 429: {body}"));
        assert!(out.contains("ingest blocked: over daily cost limit"));
        assert!(!out.contains("authentication failed"));
        assert!(!out.contains("server healthy"));
    }

    #[test]
    fn server_errors_ask_about_health() {
        for code in [500, 502, 503] {
            let out = map_error(&format!("HTTP {code}: upstream boom"));
            assert!(out.contains("is the server healthy"), "{out}");
            assert!(out.contains("upstream boom"));
        }
    }

    #[test]
    fn promotion_409_leads_with_a_gate_verdict() {
        let body = "{\"error\":{\"message\":\"promotion blocked: benchmark mean 0.720 regressed below baseline 0.800 (pass force=true to override)\"}}";
        let out = map_error(&format!("HTTP 409: {body}"));
        assert!(
            out.contains("promotion refused by the registry gate"),
            "{out}"
        );
        assert!(out.contains("force=true"));
        assert!(
            out.contains("regressed below baseline 0.800"),
            "original body preserved: {out}"
        );
    }

    /// One case per refusal family in `crates/api/src/prompts_gate.rs`: the API's reason survives
    /// verbatim and no hand-written cause (the old "latest mean is below its baseline") is added.
    #[test]
    fn every_refusal_family_carries_its_own_reason() {
        let cases = [
            ("promotion blocked: the linked benchmark has no run that scored version 3 yet (run it before promoting, or pass force=true)", "run the linked benchmark"),
            ("promotion blocked: the benchmark run backing this promotion generated with prompt version 2, not the version 3 being promoted", "did not exercise the version"),
            ("promotion blocked: the benchmark run backing this promotion reports no `resolved_prompt_version`, so it never fetched", "did not exercise the version"),
            ("promotion blocked: linked benchmark has no scored run yet (run it before promoting, or pass force=true)", "run the linked benchmark"),
            ("promotion blocked: the benchmark run that scored this version reported status 'regressed' (mean 0.700 vs baseline 0.800)", "improve the version"),
            ("promotion blocked: the benchmark run that scored this version is incomplete (cancelled) — its mean 0.900 covers only", "run stopped early"),
            ("promotion blocked: benchmark mean 0.700 (95% CI upper 0.750) is significantly below baseline 0.800", "improve the version"),
            ("promotion blocked: baseline not comparable: dataset is not frozen (pass force=true to override)", "frozen dataset"),
        ];
        for (reason, hint) in cases {
            let body = format!("{{\"error\":{{\"message\":\"{reason}\"}}}}");
            let out = map_error(&format!("HTTP 409: {body}"));
            assert!(out.contains(reason), "reason verbatim: {out}");
            assert!(out.contains(hint), "hint {hint:?} for {reason}: {out}");
            assert!(
                !out.contains("latest mean is below its baseline"),
                "no invented cause: {out}"
            );
        }
    }

    #[test]
    fn not_implemented_is_a_capability_gap_not_an_outage() {
        let body = "{\"error\":{\"code\":\"unsupported\",\"message\":\"traces is not supported by this store backend\"}}";
        let out = map_error(&format!("HTTP 501: {body}"));
        assert!(out.contains("does not serve traces"), "{out}");
        assert!(out.contains("get_capabilities"), "{out}");
        assert!(!out.contains("server healthy"), "{out}");
        assert!(
            out.contains("not supported by this store backend"),
            "body kept"
        );
        // Unparseable body: still a gap, surface unnamed.
        let out = map_error("HTTP 501: nope");
        assert!(out.contains("does not serve this surface"), "{out}");
        // Other 5xx keep the outage guidance.
        assert!(map_error("HTTP 503: x").contains("server healthy"));
    }

    #[test]
    fn unrecognised_promotion_reason_gets_no_invented_hint() {
        let out =
            map_error("HTTP 409: {\"error\":{\"message\":\"promotion blocked: something new\"}}");
        assert!(out.contains("something new"));
        assert!(!out.contains("next step"), "{out}");
    }

    #[test]
    fn other_409s_are_not_mistaken_for_the_gate() {
        // e.g. duplicate prompt name — no gate wording, so no gate verdict.
        let out = map_error("HTTP 409: {\"error\":{\"message\":\"prompt 'x' already exists\"}}");
        assert!(out.contains("already exists"));
        assert!(!out.contains("regression gate"), "{out}");
    }

    #[test]
    fn plain_4xx_shows_the_api_message_only() {
        let out = map_error("HTTP 400: {\"error\":{\"message\":\"threshold must be > 0\"}}");
        assert!(out.contains("threshold must be > 0"));
        assert!(!out.contains("authentication failed"));
        assert!(!out.contains("not found"));
    }

    #[test]
    fn non_http_errors_pass_through() {
        assert_eq!(
            map_error("missing required argument: id"),
            "error: missing required argument: id"
        );
        assert_eq!(
            map_error("error sending request for url"),
            "error: error sending request for url"
        );
    }
}
