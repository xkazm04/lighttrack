//! Schema `lighttrack-case-recording/2`'s `judges[]`: who scored the same answers, under which
//! rubric, and how often each flips when re-run. A judge rubric's `context_file` is read here and
//! inlined as the rubric's `context`, so the body the demo posts is exactly what the judge read.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;

use super::aggregate::TRIAGE_DIM;
use super::pack::{mechanical_dimensions, rubric_dimension, Reader, Row};

/// The judge against itself, as the recording measured it (`lt-runner calibrate --repeat`).
pub(crate) struct Repeatability {
    pub(crate) repeats: u64,
    pub(crate) items: u64,
    pub(crate) flipped: u64,
    pub(crate) flip_rate: f64,
}

pub(crate) struct Judge {
    pub(crate) key: String,
    /// The real judge id, verbatim: what its verdicts' `scored_by` reads.
    pub(crate) judge: String,
    pub(crate) label: String,
    /// The judge rubric as it is posted: `context_file` replaced by that file's text as `context`.
    pub(crate) rubric: Value,
    pub(crate) repeatability: Option<Repeatability>,
    /// `judge_card: false`: this judge's verdicts are the run's pass rates, but it is not one of
    /// the judges being compared, so it gets no Judge Card (Lab #2: the run judged with Fable, the
    /// comparison was moved to Opus). Default true.
    pub(crate) card: bool,
}

impl Judge {
    pub(crate) fn rubric_name(&self) -> &str {
        self.rubric
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&self.key)
    }

    /// Put the benchmark rubric's mechanical checks ahead of this judge's own dimensions.
    pub(crate) fn add_checks(&mut self, bench: &Value) {
        let missing: Vec<Value> = mechanical_dimensions(bench)
            .filter(|d| rubric_dimension(&self.rubric, d["key"].as_str().unwrap_or("")).is_none())
            .cloned()
            .collect();
        if let Some(dims) = self
            .rubric
            .get_mut("dimensions")
            .and_then(Value::as_array_mut)
        {
            dims.splice(0..0, missing);
        }
    }
}

fn text(v: &Value, key: &str) -> Result<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("missing string `{key}`"))
}

/// `judges[]`, the first being the primary judge — whose verdicts are each row's `verdict`, so it
/// must be the recording's `judge`.
pub(crate) fn parse_judges(rec: &Value, primary_judge: &str, read: Reader) -> Result<Vec<Judge>> {
    let list = rec
        .get("judges")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| anyhow!("schema /2 needs a non-empty `judges` list"))?;
    let mut out: Vec<Judge> = Vec::new();
    for (i, j) in list.iter().enumerate() {
        let judge = parse_judge(j, read).with_context(|| format!("judges[{i}]"))?;
        if out.iter().any(|o| o.key == judge.key) {
            bail!("judges[{i}]: key '{}' is used twice", judge.key);
        }
        out.push(judge);
    }
    if out[0].judge != primary_judge {
        bail!(
            "judges[0] ('{}') is the primary judge, so its judge must be the recording's `judge` \
             ('{primary_judge}'), not '{}'",
            out[0].key,
            out[0].judge
        );
    }
    Ok(out)
}

fn parse_judge(j: &Value, read: Reader) -> Result<Judge> {
    let key = text(j, "key")?;
    if key.trim().is_empty() {
        bail!("`key` is blank");
    }
    let path = resolve("", &text(j, "rubric")?)?;
    let rubric = judge_rubric(&path, read).with_context(|| format!("rubric '{path}'"))?;
    Ok(Judge {
        judge: text(j, "judge")?,
        label: text(j, "label")?,
        rubric,
        repeatability: j
            .get("repeatability")
            .map(parse_repeatability)
            .transpose()
            .context("repeatability")?,
        card: j.get("judge_card").and_then(Value::as_bool).unwrap_or(true),
        key,
    })
}

/// Read a judge rubric and inline its `context_file` (relative to the rubric's own directory).
fn judge_rubric(path: &str, read: Reader) -> Result<Value> {
    let mut rubric: Value = serde_json::from_str(&read(path)?).context("not JSON")?;
    let obj = rubric
        .as_object_mut()
        .ok_or_else(|| anyhow!("not a JSON object"))?;
    // A judge rubric may name the model that judged under it; that is the recording's `judge`
    // field to read, not a rubric field to post.
    obj.remove("judge");
    if let Some(cf) = obj.remove("context_file") {
        let rel = cf
            .as_str()
            .ok_or_else(|| anyhow!("`context_file` is not a string"))?;
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        let ctx_path = resolve(dir, rel)?;
        let ctx = read(&ctx_path).with_context(|| format!("context_file '{ctx_path}'"))?;
        obj.insert("context".into(), Value::String(ctx));
    }
    // Its score is seeded on this dimension, with this rubric's weight.
    if rubric_dimension(&rubric, TRIAGE_DIM).is_none() {
        bail!("has no `{TRIAGE_DIM}` dimension, which is what its verdicts are calibrated on");
    }
    Ok(rubric)
}

fn parse_repeatability(v: &Value) -> Result<Repeatability> {
    let n = |k: &str| {
        v.get(k)
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("missing count `{k}`"))
    };
    Ok(Repeatability {
        repeats: n("repeats")?,
        items: n("items")?,
        flipped: n("flipped")?,
        flip_rate: v
            .get("flip_rate")
            .and_then(Value::as_f64)
            .ok_or_else(|| anyhow!("missing number `flip_rate`"))?,
    })
}

/// Every `verdicts` key names a judge the recording declares, and never the primary one (whose
/// verdict is the row's `verdict`).
pub(crate) fn check_verdicts(judges: &[Judge], results: &[Row]) -> Result<()> {
    for (i, r) in results.iter().enumerate() {
        for (k, _) in &r.verdicts {
            match judges.iter().position(|j| &j.key == k) {
                Some(0) => bail!(
                    "results[{i}]: `verdicts` names '{k}', the primary judge, whose verdict is \
                     the row's `verdict`"
                ),
                Some(_) => {}
                None => {
                    bail!("results[{i}]: `verdicts` names judge '{k}', which is not in `judges`")
                }
            }
        }
    }
    Ok(())
}

/// `rel` joined onto the pack-relative directory `base`, normalized to a `/`-separated path inside
/// the pack. A path that is absolute or climbs out of the pack is refused: the pack is one
/// directory, embedded or on disk, and nothing outside it is part of the replay.
pub(crate) fn resolve(base: &str, rel: &str) -> Result<String> {
    let outside = || anyhow!("'{rel}' points outside the pack");
    if rel.starts_with(['/', '\\']) || rel.contains(':') {
        return Err(outside());
    }
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for p in rel.split(['/', '\\']) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or_else(outside)?;
            }
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        bail!("'{rel}' names no file");
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::fixture_v2::{self, RECORDING, SIG_MAP};
    use crate::demo::pack::Loaded;
    use crate::demo::pack_files::load_dir;
    use crate::demo::{fixture, pack};

    fn load_with(tag: &str, recording: &str) -> Result<Loaded> {
        let dir = fixture_v2::write_dir(tag, recording);
        let out = load_dir(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn a_v2_pack_reads_its_judges_and_inlines_the_context_file() {
        let p = fixture_v2::pack("judges");
        assert_eq!(p.case.items.len(), 2);
        assert_eq!(p.recording.results.len(), 4);
        let keys: Vec<&str> = p.judges.iter().map(|j| j.key.as_str()).collect();
        assert_eq!(keys, ["issue-only", "sig-map"]);
        assert!(p.multi_judge());
        let (primary, second) = (&p.judges[0], &p.judges[1]);
        assert!(primary.rubric.get("context").is_none());
        assert_eq!(primary.repeatability.as_ref().map(|r| r.flipped), Some(1));
        assert!(second.repeatability.is_none(), "unmeasured stays absent");
        assert_eq!(second.rubric["context"], SIG_MAP);
        assert!(second.rubric.get("context_file").is_none(), "stripped");
        assert_eq!(second.rubric_name(), "fixture-judge-sig-map");
        let row = &p.recording.results[3];
        assert!(
            row.verdict_of("sig-map").is_none(),
            "a failed row has no verdict"
        );
        assert_eq!(
            p.recording.results[1]
                .verdict_of("sig-map")
                .and_then(|v| v.dimension(TRIAGE_DIM)),
            Some(0.0)
        );
    }

    #[test]
    fn the_v1_pack_has_no_judges_and_reads_as_before() {
        let p = fixture::pack();
        assert!(p.judges.is_empty() && !p.multi_judge());
        assert!(p.recording.results.iter().all(|r| r.verdicts.is_empty()));
        // A /1 row's stray `verdicts` is not read: /1 behaviour is exactly what it was.
        let rec = fixture::RECORDING.replacen(
            "\"verdict\":",
            "\"verdicts\": { \"nobody\": { \"overall\": 1.0 } }, \"verdict\":",
            1,
        );
        assert!(pack::parse(fixture::CASE, fixture::RUBRIC, &rec).is_ok());
    }

    #[test]
    fn a_verdict_by_an_undeclared_judge_is_refused_by_name() {
        let rec = RECORDING.replacen(
            "\"verdicts\": { \"sig-map\"",
            "\"verdicts\": { \"sig-mapp\"",
            1,
        );
        let err = load_with("unknown", &rec).err().expect("refused");
        assert!(format!("{err:#}").contains("judge 'sig-mapp'"), "{err:#}");
        let rec = RECORDING.replacen(
            "\"verdicts\": { \"sig-map\"",
            "\"verdicts\": { \"issue-only\"",
            1,
        );
        let err = load_with("primary", &rec).err().expect("refused");
        assert!(format!("{err:#}").contains("the primary judge"), "{err:#}");
    }

    #[test]
    fn a_judge_rubric_missing_from_the_pack_is_refused() {
        let rec = RECORDING.replace("judges/sig-map.json", "judges/absent.json");
        let err = load_with("absent", &rec).err().expect("refused");
        assert!(format!("{err:#}").contains("judges/absent.json"), "{err:#}");
        let rec = RECORDING.replacen(
            "\"anthropic/claude-fable-5-2\", \"rubric\"",
            "\"openai/gpt-5\", \"rubric\"",
            1,
        );
        let err = load_with("primary-judge", &rec).err().expect("refused");
        assert!(format!("{err:#}").contains("primary judge"), "{err:#}");
    }

    #[test]
    fn a_judge_may_opt_out_of_a_card_and_its_rubric_model_is_not_posted() {
        let rec = RECORDING.replacen(
            "\"key\": \"issue-only\",",
            "\"key\": \"issue-only\", \"judge_card\": false,",
            1,
        );
        let Loaded::Ready(p) = load_with("no-card", &rec).expect("loads") else {
            panic!("a complete recording is ready");
        };
        assert!(!p.judges[0].card && p.judges[1].card);
        for j in &p.judges {
            assert!(j.rubric.get("judge").is_none(), "{}", j.key);
        }
    }

    #[test]
    fn paths_resolve_inside_the_pack_and_nowhere_else() {
        assert_eq!(resolve("", "judges/a.json").unwrap(), "judges/a.json");
        assert_eq!(resolve("judges", "../sig-map.md").unwrap(), "sig-map.md");
        assert_eq!(resolve("judges", "./ctx/x.md").unwrap(), "judges/ctx/x.md");
        for bad in ["../x", "/etc/passwd", "C:/x", "judges/../../x"] {
            assert!(resolve("", bad).is_err(), "{bad}");
        }
        assert!(resolve("judges", "../../x").is_err());
    }
}
