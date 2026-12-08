//! `calibrate`: measure judge↔human agreement on a labeled set so a rubric can be *trusted* before
//! it's used for gating. Judge-only — the outputs are given and the judge re-scores them, then we
//! compare to the human labels (Cohen's κ + correlation). See docs/BENCHMARK_FRAMEWORK.md §3.
//!
//! The judging core (`judge_set`) is shared with the watch-mode drift sentinel (`calibrate_watch`),
//! so a one-shot run and a scheduled cycle compute κ identically.

use std::fs;

use anyhow::{bail, Context, Result};

use lighttrack_core::{agreement, Agreement, CalibrationItem, ModelPriceRow, Rubric};
use lighttrack_engine::{
    build_freeform_prompt, parse_judge_spec, run_freeform_judge, run_rubric_judge, EngineConfig,
    FreeformContract,
};

use crate::cli::Cli;
use crate::http::get;
use crate::util::{parallel_map, price_gen_cost, short};

/// Outcome of judging a calibration set: the agreement metrics plus judge cost and skip count.
pub(crate) struct Calibrated {
    pub(crate) agreement: Agreement,
    pub(crate) cost: f64,
    pub(crate) skipped: u32,
}

/// Where a calibration set came from — and, when it came from a stored dataset, which one, so the
/// recorded [`CalibrationRecord`](lighttrack_core::CalibrationRecord) can say what it measured.
pub(crate) struct CalibrationSet {
    pub(crate) items: Vec<CalibrationItem>,
    pub(crate) dataset_id: Option<String>,
    /// A human-readable name for the source, for messages.
    pub(crate) source: String,
}

/// Load the set from exactly one source. Refusing "both" and "neither" here rather than picking a
/// winner: two sources are two different answers to *what was measured*, on a record that claims to
/// describe one set.
pub(crate) fn load_set(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    file: Option<&str>,
    dataset: Option<&str>,
) -> Result<CalibrationSet> {
    match (file, dataset) {
        (Some(f), None) => Ok(CalibrationSet {
            items: load_items(f)?,
            dataset_id: None,
            source: f.to_string(),
        }),
        (None, Some(d)) => {
            let (items, unlabelled) = crate::labels::from_dataset(cli, http, d)?;
            if unlabelled > 0 {
                // Said out loud, never folded in: an ungraded case scored 0.0 would manufacture a
                // judge regression out of an incomplete labelling pass.
                eprintln!(
                    "dataset {d}: {unlabelled} item(s) have no human label (or no stored output) \
                     and were skipped — κ is measured over the {} that do",
                    items.len()
                );
            }
            Ok(CalibrationSet {
                items,
                dataset_id: Some(d.to_string()),
                source: format!("dataset {d}"),
            })
        }
        (Some(_), Some(_)) => bail!("give either --file or --dataset, not both"),
        (None, None) => bail!(
            "one of --file or --dataset is required (prefer --dataset: a set on one machine's \
             disk cannot be listed, re-used or attributed)"
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    engine: &EngineConfig,
    set: &CalibrationSet,
    rubric_text: Option<&str>,
    rubric_id: Option<&str>,
    threshold: f64,
    kappa_bar: f64,
    samples: u32,
    report_path: Option<&str>,
    jobs: usize,
) -> Result<()> {
    let (items, file) = (&set.items, set.source.as_str());
    if items.is_empty() {
        bail!("no calibration items in {file}");
    }
    let rubric = resolve_rubric(cli, http, rubric_id)?;
    if rubric.is_none() && rubric_text.is_none() {
        bail!("provide --rubric \"<criteria>\" or --rubric-id <id>");
    }

    let (jp, jm) = parse_judge_spec(&engine.model);
    let prices: Vec<ModelPriceRow> = crate::bench::fetch_prices(cli, http);

    let c = judge_set(
        engine,
        &jp,
        &jm,
        &rubric,
        rubric_text,
        items,
        threshold,
        kappa_bar,
        samples,
        jobs,
        &prices,
        true,
    );

    // Record the measurement, so `GET /v1/judges/trust` and both promotion gates can read it. This
    // is what turns a one-shot calibration from a number on somebody's terminal into the fact a
    // gate consults. Best-effort and *loud*: the measurement is already printed and correct, so an
    // unreachable API must not throw it away — but it must not be silent either, because a gate
    // that then reports `unknown` would otherwise be inexplicable.
    let judge = format!("{jp}/{jm}");
    let measured = crate::calibration_post::Measured {
        project: None,
        rubric_id: rubric_id.or(rubric.as_ref().map(|r| r.id.as_str())),
        judge: &judge,
        dataset_id: set.dataset_id.as_deref(),
        cost: c.cost,
    };
    let reserved = crate::calibrate_watch::reserved_rubric(&jp, &jm);
    // An undefined κ (no pairs, or one class on a side) is "measured nothing": nothing is posted
    // and the process ends in the unverified lane, never as a certified or failed judge.
    let unverified = c.agreement.cohen_kappa.is_none();
    if let Some(kappa) = c.agreement.cohen_kappa {
        if let Err(e) =
            crate::calibration_post::persist(cli, http, &measured, &c.agreement, &reserved)
        {
            eprintln!(
                "warning: measured \u{3ba}={kappa:.3} but could not record it ({e}) - \
                 `GET /v1/judges/trust` will still answer `unknown` for {judge}",
            );
        }
    }

    if let Some(p) = report_path {
        let report = serde_json::json!({
            "file": file,
            "judge": format!("{jp}/{jm}"),
            "rubric": rubric.as_ref().map(|r| r.name.clone()),
            "samples": samples,
            "agreement": c.agreement,
            "judge_cost_usd": c.cost,
        });
        fs::write(p, serde_json::to_string_pretty(&report)?)
            .with_context(|| format!("writing {p}"))?;
        println!("wrote report to {p}");
    }
    if unverified {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        std::process::exit(crate::calibrate_watch::UNVERIFIED_EXIT);
    }
    Ok(())
}

/// Fetch the structured rubric (if an id was given). A structured rubric takes precedence over
/// freeform criteria text; `None` means "use the freeform `--rubric` text".
pub(crate) fn resolve_rubric(
    cli: &Cli,
    http: &reqwest::blocking::Client,
    rubric_id: Option<&str>,
) -> Result<Option<Rubric>> {
    match rubric_id {
        Some(id) => Ok(Some(get(cli, http, &format!("/v1/rubrics/{id}"))?)),
        None => Ok(None),
    }
}

/// Judge every item (up to `jobs` concurrency) and fold the per-item results — in file order, so κ is
/// identical at any `jobs` — into an [`Agreement`]. When `verbose`, prints the one-shot CLI view (the
/// header, the per-item table, and the summary block); the watch sentinel passes `false` and prints
/// its own compact per-cycle line instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn judge_set(
    engine: &EngineConfig,
    jp: &str,
    jm: &str,
    rubric: &Option<Rubric>,
    rubric_text: Option<&str>,
    items: &[CalibrationItem],
    threshold: f64,
    kappa_bar: f64,
    samples: u32,
    jobs: usize,
    prices: &[ModelPriceRow],
    verbose: bool,
) -> Calibrated {
    if verbose {
        println!(
            "calibrating {} item(s) — judge={jp}/{jm}, threshold={threshold:.2}, \u{3ba}-bar={kappa_bar:.2}{}",
            items.len(),
            rubric.as_ref().map(|r| format!(", rubric={}", r.name)).unwrap_or_default(),
        );
        println!(
            "  {:<10}  {:>6}  {:>6}  {:>7}  {:<5}",
            "item", "human", "judge", "delta", "agree"
        );
    }

    let scored: Vec<Result<(f64, f64)>> = parallel_map(items.len(), jobs, |i| {
        judge_item(
            engine,
            jp,
            jm,
            rubric,
            rubric_text,
            &items[i],
            samples,
            prices,
        )
    });

    let mut pairs: Vec<(f64, f64)> = Vec::new();
    let mut cost = 0.0_f64;
    let mut skipped = 0u32;
    for (i, (it, result)) in items.iter().zip(scored).enumerate() {
        let (judge_score, jc) = match result {
            Ok(pair) => pair,
            // A phantom 0.0 here would poison kappa/MAE; drop the item from the calibration set.
            Err(e) => {
                eprintln!("  item #{} skipped — judge output unparseable: {e}", i + 1);
                skipped += 1;
                continue;
            }
        };
        cost += jc;
        pairs.push((it.human_score, judge_score));
        if verbose {
            let agree = (it.human_score >= threshold) == (judge_score >= threshold);
            let label = it
                .note
                .as_deref()
                .map(|s| short(s).to_string())
                .unwrap_or_else(|| format!("#{}", i + 1));
            println!(
                "  {:<10}  {:>6.2}  {:>6.2}  {:>+7.2}  {:<5}",
                label,
                it.human_score,
                judge_score,
                judge_score - it.human_score,
                if agree { "ok" } else { "MISS" },
            );
        }
    }

    let a = agreement(&pairs, threshold, kappa_bar);
    if verbose {
        print_summary(&a, cost, skipped, kappa_bar);
    }
    Calibrated {
        agreement: a,
        cost,
        skipped,
    }
}

/// Print the one-shot summary block (agreement line, rates, verdict, bias note).
fn print_summary(a: &Agreement, cost: f64, skipped: u32, kappa_bar: f64) {
    if skipped > 0 {
        println!("  note: {skipped} item(s) skipped — judge output was unparseable.");
    }
    let kappa = a
        .cohen_kappa
        .map_or_else(|| "undefined".to_string(), |k| format!("{k:.3}"));
    println!(
        "\nagreement (n={}):  \u{3ba}={kappa}  pearson={:.3}  MAE={:.3}  RMSE={:.3}  bias={:+.3}",
        a.n, a.pearson, a.mae, a.rmse, a.bias,
    );
    println!(
        "  agreement_rate={:.0}%  human_pass={:.0}%  judge_pass={:.0}%  judge_cost=${cost:.5}",
        a.agreement_rate * 100.0,
        a.human_pass_rate * 100.0,
        a.judge_pass_rate * 100.0,
    );
    match (a.cohen_kappa, &a.degenerate) {
        (Some(k), _) => println!(
            "  verdict: {} (\u{3ba} {k:.3} {} bar {:.2})",
            if a.trusted { "TRUSTED" } else { "NOT TRUSTED" },
            if a.trusted { ">=" } else { "<" },
            a.kappa_bar,
        ),
        (None, reason) => println!(
            "  verdict: UNVERIFIED - {} (nothing recorded)",
            reason.as_deref().unwrap_or("kappa is undefined")
        ),
    }
    if kappa_bar < a.kappa_bar {
        println!(
            "  note: --kappa-bar {kappa_bar:.2} is below the {:.2} floor; the floor was applied.",
            a.kappa_bar
        );
    }
    if a.bias.abs() > 0.1 {
        println!(
            "  note: judge is {} than humans by {:.2} on average \u{2014} consider tightening the rubric.",
            if a.bias > 0.0 { "more generous" } else { "harsher" },
            a.bias.abs(),
        );
    }
}

/// Judge one item via the structured rubric (if any) or freeform criteria text; returns
/// (normalized 0..1 score, judge cost). Cost is priced from the book when the provider gives no $.
#[allow(clippy::too_many_arguments)]
fn judge_item(
    engine: &EngineConfig,
    jp: &str,
    jm: &str,
    rubric: &Option<Rubric>,
    rubric_text: Option<&str>,
    it: &CalibrationItem,
    samples: u32,
    prices: &[ModelPriceRow],
) -> Result<(f64, f64)> {
    if let Some(r) = rubric {
        // jobs=1: the item loop is already parallelized, so keep per-item sample judging sequential to
        // bound total concurrency at --jobs.
        let o = run_rubric_judge(
            engine,
            jp,
            jm,
            r,
            &it.input,
            it.expected.as_deref(),
            &it.output,
            samples,
            1,
        )
        .context("rubric judge failed")?;
        let jc = o
            .cost_usd
            .unwrap_or_else(|| price_gen_cost(prices, jp, jm, o.input_tokens, o.output_tokens));
        Ok((o.overall, jc))
    } else {
        // **One instrument.** This arm used to judge through `build_judge_prompt`, whose signature
        // had no `expected` parameter at all — while the benchmark judged the same criteria text
        // through `build_eval_prompt` *with* a fenced reference block. So the kappa that mints the
        // trust verdict (and that `judges::policy_block` lets gate a deploy) was measured on a
        // prompt production never sends. The item's reference answer goes in, exactly as the
        // benchmark sends it.
        let contract = FreeformContract::new(rubric_text.unwrap_or(""));
        let prompt = item_prompt(&contract, it);
        let v = run_freeform_judge(engine, jp, jm, &contract, &prompt, samples, 1)
            .context("judge failed")?;
        let norm = v.overall;
        let jc = v
            .cost_usd
            .unwrap_or_else(|| price_gen_cost(prices, jp, jm, v.input_tokens, v.output_tokens));
        Ok((norm, jc))
    }
}

/// The judging prompt for one calibration item: the **benchmark's** builder, with the item's
/// reference answer when it carries one. Extracted so the prompt calibration measures κ on is
/// assertable without a provider call — the whole point being that it is the same prompt production
/// sends, which it was not before.
fn item_prompt(contract: &FreeformContract, it: &CalibrationItem) -> lighttrack_engine::Prompt {
    build_freeform_prompt(contract, &it.input, it.expected.as_deref(), &it.output)
}

/// Load calibration items from a JSONL file (one object per line) or a JSON array file.
pub(crate) fn load_items(file: &str) -> Result<Vec<CalibrationItem>> {
    let text = fs::read_to_string(file).with_context(|| format!("reading {file}"))?;
    parse_items(&text, file)
}

/// Parse calibration items from file contents: a JSON array (when the text starts with `[`) or JSONL
/// (one object per line; blank lines and `//`-comment lines are skipped). `file` is used only for
/// error context. I/O-free so it can be unit-tested without a temp file or a live provider.
fn parse_items(text: &str, file: &str) -> Result<Vec<CalibrationItem>> {
    let items: Vec<CalibrationItem> = if text.trim_start().starts_with('[') {
        serde_json::from_str(text)
            .with_context(|| format!("{file}: invalid JSON array of items"))?
    } else {
        let mut items = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.is_empty() || l.starts_with("//") {
                continue;
            }
            items.push(
                serde_json::from_str(l)
                    .with_context(|| format!("{file}:{} \u{2014} invalid item", n + 1))?,
            );
        }
        items
    };
    // `human_score` is the ground truth κ is measured against, on the 0..1 scale the judge's
    // normalized score is on. A value outside it (`85`, a percentage typo; `-1`) is not a harsh
    // grader - it makes every pass/fail comparison and every MAE term nonsense, and the verdict
    // that came out of it read as a real measurement.
    if let Some((i, it)) = items
        .iter()
        .enumerate()
        .find(|(_, it)| !(0.0..=1.0).contains(&it.human_score) || it.human_score.is_nan())
    {
        bail!(
            "{file}: item #{} has human_score {} - scores are 0..1 (a fraction, not a percentage)",
            i + 1,
            it.human_score
        );
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::{item_prompt, parse_items};
    use lighttrack_core::CalibrationItem;
    use lighttrack_engine::FreeformContract;

    #[test]
    fn parses_jsonl_skipping_blanks_and_comments() {
        let text = "\
// a leading comment
{\"input\":\"a\",\"output\":\"x\",\"human_score\":0.9}

{\"input\":\"b\",\"output\":\"y\",\"human_score\":0.2,\"note\":\"case b\"}
";
        let items = parse_items(text, "f.jsonl").unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].input, "a");
        assert!((items[0].human_score - 0.9).abs() < 1e-9);
        assert_eq!(items[1].note.as_deref(), Some("case b"));
    }

    #[test]
    fn parses_json_array_form() {
        let text = r#"[
            {"input":"a","output":"x","human_score":0.5},
            {"input":"b","output":"y","human_score":0.8}
        ]"#;
        let items = parse_items(text, "f.json").unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].output, "y");
    }

    #[test]
    fn array_detection_ignores_leading_whitespace() {
        let items = parse_items(
            "   \n  [{\"input\":\"a\",\"output\":\"x\",\"human_score\":1.0}]",
            "f",
        )
        .unwrap();
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn empty_input_yields_no_items() {
        assert!(parse_items("", "f").unwrap().is_empty());
        assert!(parse_items("// only a comment\n\n", "f")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn malformed_line_errors_with_line_number() {
        let text = "{\"input\":\"a\",\"output\":\"x\",\"human_score\":0.9}\nnot json";
        let err = parse_items(text, "bad.jsonl").unwrap_err();
        assert!(err.to_string().contains("bad.jsonl:2"), "got: {err}");
    }

    /// A percentage where a fraction belongs is the one typo that turns κ into fiction.
    #[test]
    fn a_human_score_outside_0_to_1_is_refused_naming_the_item() {
        let text = "{\"input\":\"a\",\"output\":\"x\",\"human_score\":0.9}\n\
                    {\"input\":\"b\",\"output\":\"y\",\"human_score\":85}";
        let err = parse_items(text, "g.jsonl").unwrap_err().to_string();
        assert!(err.contains("item #2") && err.contains("85"), "{err}");
        assert!(parse_items(
            "[{\"input\":\"a\",\"output\":\"x\",\"human_score\":-0.1}]",
            "g"
        )
        .is_err());
        // The boundaries themselves are legal grades.
        assert!(parse_items(
            "{\"input\":\"a\",\"output\":\"x\",\"human_score\":1.0}",
            "g"
        )
        .is_ok());
        assert!(parse_items("{\"input\":\"a\",\"output\":\"x\",\"human_score\":0}", "g").is_ok());
    }

    #[test]
    fn missing_required_field_errors() {
        // `human_score` is required by CalibrationItem.
        assert!(parse_items("{\"input\":\"a\",\"output\":\"x\"}", "f").is_err());
    }

    /// **The paraphrased rubric, measured by a fourth paraphrase.** Calibration used to judge
    /// through `build_judge_prompt`, whose signature had no `expected` at all, while the benchmark
    /// judged the same criteria with a fenced reference block — so the κ that mints the trust
    /// verdict described a prompt production never sent. One builder now, reference and all.
    #[test]
    fn calibration_judges_the_prompt_the_benchmark_sends() {
        let c = FreeformContract::new("be factually accurate");
        let with_ref = CalibrationItem {
            input: "what is the capital of France?".into(),
            output: "Paris".into(),
            context: None,
            expected: Some("Paris".into()),
            human_score: 1.0,
            note: None,
        };
        let p = item_prompt(&c, &with_ref);
        assert!(
            p.text.contains("REFERENCE / EXPECTED ANSWER"),
            "the item's reference answer never reached the judge"
        );
        assert!(p.text.contains("and the reference answer"));
        // Byte-identical to what the benchmark arm builds for the same case.
        let bench_shaped = lighttrack_engine::build_freeform_prompt(
            &c,
            &with_ref.input,
            with_ref.expected.as_deref(),
            &with_ref.output,
        );
        assert_eq!(
            strip_fence(&p.text),
            strip_fence(&bench_shaped.text),
            "calibration and the benchmark must judge through one prompt"
        );

        // An item with no reference gets no reference block — the honest shape, not an empty fence.
        let no_ref = CalibrationItem {
            expected: None,
            ..with_ref
        };
        assert!(!item_prompt(&c, &no_ref)
            .text
            .contains("REFERENCE / EXPECTED ANSWER"));
    }

    /// The fence mints a per-call nonce, so two builds of the same prompt differ only in their
    /// delimiter lines.
    fn strip_fence(text: &str) -> String {
        text.lines()
            .filter(|l| !l.contains("<<<LT:"))
            .collect::<Vec<_>>()
            .join(
                "
",
            )
    }
}
