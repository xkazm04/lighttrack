#!/usr/bin/env python3
"""Export one Lab run from the local LightTrack API into cases/issue-triage/recording.json.

Verdicts, dimensions, judge cost, latency and generation cost come from the API (the per-target
runs of the benchmark, then each run's per-case scores). The candidate's text is the answer the
runner stored on its score (`detail.candidate`, v0.0.9 on); token usage, which scores do not carry,
comes from the capture shim's files, joined by (target, exact input). Absent values are omitted
keys, never 0.

When judge_lab.py has run, the recording is schema 2: `judges[]` (the primary judge first, each with
its measured flips) and each result's `verdicts` from the other judges' calibrate reports.

    python scripts/lab/export_recording.py --state <scratch>/lab --start-api [--tag full]
"""

import argparse
import glob
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lab_common import REPO_ROOT, api, head_sha, start_api, stop_api  # noqa: E402


def capture_key(rec):
    """`provider/model@effort` for a generation capture, from the argv the engine built."""
    args = rec["args"]
    model = args[args.index("--model") + 1] if "--model" in args else None
    if rec["bin"] == "claude":
        effort = args[args.index("--effort") + 1] if "--effort" in args else None
        return f"claude/{model}@{effort}"
    effort = next(
        (m.group(1) for a in args if (m := re.fullmatch(r'model_reasoning_effort="(\w+)"', a))), None
    )
    return f"codex/{model}@{effort}"


def capture_answer(rec):
    """(text, {input, output}) of a successful call, else None."""
    if rec["bin"] == "claude":
        try:
            env = json.loads(rec["stdout"])
        except ValueError:
            return None
        if env.get("is_error"):
            return None
        so = env.get("structured_output")
        text = json.dumps(so) if so is not None else env.get("result") or ""
        u = env.get("usage") or {}
        usage = {
            "input": sum(u.get(k, 0) for k in
                         ("input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens")),
            "output": u.get("output_tokens"),
        }
        return (text, usage) if text else None
    text, usage = None, None
    for line in rec["stdout"].splitlines():
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if ev.get("type") == "item.completed" and ev.get("item", {}).get("type") == "agent_message":
            text = ev["item"].get("text")
        elif ev.get("type") == "turn.completed":
            u = ev.get("usage") or {}
            usage = {"input": u.get("input_tokens"), "output": u.get("output_tokens")}
    return (text, usage) if text and usage else None


def load_captures(capture_dir, labels):
    """{(label, stdin): (text, usage)} — the last successful call wins over an earlier retry."""
    out = {}
    recs = []
    for path in glob.glob(os.path.join(capture_dir, "*.json")):
        with open(path, encoding="utf-8") as f:
            recs.append(json.load(f))
    for rec in sorted(recs, key=lambda r: r["started_ms"]):
        key = capture_key(rec)
        if key not in labels:
            continue  # a judge call, or a target outside this run
        ans = capture_answer(rec)
        if ans:
            out[(key, rec["stdin"])] = ans
    return out


def lighttrack_meta(sha):
    with open(os.path.join(REPO_ROOT, "Cargo.toml"), encoding="utf-8") as f:
        ws = f.read().split("[workspace.package]", 1)[1]
    version = re.search(r'^version\s*=\s*"([^"]+)"', ws, re.M).group(1)
    return {"version": version, "sha": sha}


def positive(v):
    return v if isinstance(v, (int, float)) and v > 0 else None


def row(item_id, label, score, cap):
    detail = score.get("detail") or {}
    gen = detail.get("generation") or {}
    stored = (detail.get("candidate") or {}).get("text")
    r = {"item": item_id, "target": label, "output": stored or cap[0]}
    if gen.get("latency_ms") is not None:
        r["latency_ms"] = int(round(gen["latency_ms"]))
    usage = {k: v for k, v in ((cap or (None, None))[1] or {}).items() if v is not None}
    if usage:
        r["usage"] = usage
    if positive(gen.get("cost_usd")):
        r["cost_usd"] = round(gen["cost_usd"], 6)
    verdict = {
        "overall": score["value"],
        "pass": score["pass"],
        "dimensions": {d["key"]: d["value"] for d in detail.get("dimensions", [])},
    }
    if positive(score.get("cost_usd")):
        verdict["judge_cost_usd"] = round(score["cost_usd"], 6)
    r["verdict"] = verdict
    return r


LABELS = {"issue-only": "reads the issue only", "sig-map": "also reads the SIG ownership map"}


def flips(repeat_report):
    """The repeatability block of a `calibrate --repeat --report`, on the judged dimension."""
    with open(repeat_report, encoding="utf-8") as f:
        rep = json.load(f).get("repeatability") or {}
    r = (rep.get("dimensions") or {}).get("triage_correct") or rep.get("overall")
    if not r:
        return None
    return {k: r[k] for k in ("repeats", "items", "flipped", "flip_rate")}


def add_judges(recording, judges_path, judge_id):
    """Upgrade the recording to schema 2: every judge, its flips, and the others' per-row verdicts.

    When every judge in judges/ was scored apart from the benchmark (Lab #2 moved both to another
    model), the benchmark's own judge is listed first as `run`: its verdicts are the matrix's pass
    rates, and `judge_card: false` says it is not one of the judges being compared.
    """
    with open(judges_path, encoding="utf-8") as f:
        judges = json.load(f)["judges"]
    order = sorted(judges, key=lambda k: k != "issue-only")
    recording["schema"] = "lighttrack-case-recording/2"
    recording["judges"] = []
    if all(judges[k].get("report") for k in judges):
        recording["judges"].append({"key": "run", "judge": judge_id, "rubric": "rubric.json",
                                    "label": "the run's judge (pass rates only)",
                                    "judge_card": False})
    by_row = {(r["item"], r["target"]): r for r in recording["results"]}
    for key in order:
        j = judges[key]
        entry = {"key": key, "judge": j.get("judge", judge_id), "rubric": f"judges/{key}.json",
                 "label": LABELS.get(key, key)}
        if j.get("repeat_report") and (fl := flips(j["repeat_report"])):
            entry["repeatability"] = fl
        recording["judges"].append(entry)
        if not j.get("report"):
            continue  # the benchmark's own judge: its verdicts are each row's `verdict`
        with open(j["report"], encoding="utf-8") as f:
            items = json.load(f)["items"]
        scored = 0
        for it in items:
            item, target = it["note"].split("|", 1)
            row_ = by_row.get((item, target))
            if row_ is None or "judge" not in it:
                continue  # an answer the export dropped, or a judge call that failed: key omitted
            v = {"overall": it["judge"], "pass": it["pass"], "dimensions": it.get("dimensions", {})}
            row_.setdefault("verdicts", {})[key] = v
            scored += 1
        print(f"judge {key}: {scored} verdicts")


def with_reference(judges_path, run_judge, recorded_at):
    """The same judges' scores when their prompt DID show the reference `kind`: the evidence for how
    much a visible answer inflates kappa. Kept out of the recording, whose judges judged blind."""
    with open(judges_path, encoding="utf-8") as f:
        st = json.load(f)
    out = {"schema": "lighttrack-case-judges/1", "recorded_at": recorded_at,
           "condition": "the judge prompt showed the maintainers' kind as REFERENCE / EXPECTED",
           "run_judge": run_judge, "lt_runner": st.get("runner_version"), "judges": {}}
    for key, j in sorted(st["judges"].items()):
        with open(j["report"], encoding="utf-8") as f:
            items = json.load(f)["items"]
        entry = {"judge": j["judge"], "scores": {i["note"]: i["judge"] for i in items if "judge" in i}}
        if j.get("repeat_report") and (fl := flips(j["repeat_report"])):
            entry["repeatability"] = fl
        out["judges"][key] = entry
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--state", required=True)
    ap.add_argument("--tag", default="full")
    ap.add_argument("--blind", action="store_true",
                    help="take the judges from judge_lab.py --blind, and write the with-reference "
                         "judges beside the recording as with-reference.json")
    ap.add_argument("--start-api", action="store_true")
    ap.add_argument("--out", default=os.path.join(REPO_ROOT, "cases/issue-triage/recording.json"))
    a = ap.parse_args()
    with open(os.path.join(a.state, f"lab_run-{a.tag}.json"), encoding="utf-8") as f:
        st = json.load(f)
    base, project = st["base"], st["project"]

    proc = start_api(base, os.path.abspath(a.state), st.get("api_bin")) if a.start_api else None
    try:
        by_label, inputs = {}, None
        for lab_run in st["runs"]:
            bid = lab_run["benchmark_id"]
            # Every benchmark of one Lab run carries the same dataset in the same order.
            inputs = inputs or [c["input"] for c in api(base, "GET", f"/v1/benchmarks/{bid}")["dataset"]]
            runs = api(base, "GET", f"/v1/benchmarks/{bid}/runs")
            for run in sorted(runs, key=lambda r: r["started_at"]):
                by_label[run["report"]["target"]] = run
        scores = {
            lbl: api(base, "GET", f"/v1/scores?run={run['id']}&project={project}")
            for lbl, run in by_label.items()
        }
    finally:
        stop_api(proc)

    caps = load_captures(st["capture_dir"], set(st["targets"]))
    targets, results = [], []
    for lbl in st["targets"]:
        provider, rest = lbl.split("/", 1)
        model, effort = rest.rsplit("@", 1)
        targets.append({"id": lbl, "provider": provider, "model": model, "effort": effort})
        got = {s["case_index"]: s for s in scores.get(lbl, [])}
        missing_score, missing_capture = [], []
        for i, item_id in enumerate(st["items"], start=1):
            s = got.get(i)
            if s is None:
                missing_score.append(item_id)
                continue
            cap = caps.get((lbl, inputs[i - 1]))
            has_text = ((s.get("detail") or {}).get("candidate") or {}).get("text")
            if cap is None and not has_text:
                missing_capture.append(item_id)
                continue
            results.append(row(item_id, lbl, s, cap))
        print(f"{lbl}: {len(st['items']) - len(missing_score) - len(missing_capture)} rows; "
              f"no verdict {missing_score or '-'}; no capture {missing_capture or '-'}")

    meta = lighttrack_meta(st.get("lighttrack_sha") or head_sha())
    if st.get("lighttrack_version"):
        meta["version"] = st["lighttrack_version"]
    recording = {
        "schema": "lighttrack-case-recording/1",
        "case": "issue-triage",
        "recorded_at": st["finished_at"],
        "lighttrack": meta,
        "judge": st["judge"],
        "provenance": "recorded",
        "targets": targets,
        "results": results,
    }
    judges_path = os.path.join(a.state, f"lab_judges-{a.tag}.json")
    if a.blind:
        ref = with_reference(judges_path, st["judge"], st["finished_at"])
        ref_out = os.path.join(os.path.dirname(os.path.abspath(a.out)), "with-reference.json")
        with open(ref_out, "w", encoding="utf-8", newline="\n") as f:
            json.dump(ref, f, indent=1, ensure_ascii=False)
            f.write("\n")
        judges_path = os.path.join(a.state, f"lab_judges-{a.tag}-blind.json")
    if os.path.exists(judges_path):
        add_judges(recording, judges_path, st["judge"])
    with open(a.out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(recording, f, indent=2, ensure_ascii=False)
        f.write("\n")
    print(f"wrote {a.out}: {len(results)} results; excluded items {len(st['excluded'])}")


if __name__ == "__main__":
    main()
