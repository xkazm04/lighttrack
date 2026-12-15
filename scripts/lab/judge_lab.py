#!/usr/bin/env python3
"""Score a finished Lab run's stored answers with every other judge, and measure each judge's flips.

The benchmark run (run_lab.py) generated each target's answers and judged them with the primary
judge: the `llm` dimension of cases/issue-triage/rubric.json. This script takes the SAME answers,
as the runner stored them on their scores (`detail.candidate`), and:

1. scores them with each non-primary judge in cases/issue-triage/judges/ through
   `lt-runner calibrate --rubric-id`, which sends the benchmark's judge prompt byte for byte, so the
   only difference between two judges is what their rubrics differ in (Lab #2: the `context`);
2. re-judges a fixed slice of the answers `--repeat` times with every judge, unchanged, to measure
   how often each disagrees with itself: the floor under any kappa difference between them.

Both calibrate calls record their measurement in the Lab's API under the rubric's project, like any
user's would. Reports (per-item rows included) land in --state for export_recording.py.

    python scripts/lab/judge_lab.py --state <scratch>/lab --start-api [--case <case.json>] [--blind]

Each case carries the maintainers' `kind` as its expected value, for the benchmark's exact `kind` check,
and a judge is shown it unless its rubric says otherwise. The human label is "kind AND sig are right",
so a judge that reads it is handed half of the label it is calibrated against. `--blind` runs the
judges as their rubrics declare them (`hide_expected: true`); without it they are shown the value, the
condition Lab #2 published as inflated. Blind results live in their own files. Needs v0.0.13 or later:
Lab #2 itself ran on v0.0.11 with the value left out of the items, which builds the same prompt.
"""

import argparse
import glob
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lab_common import REPO_ROOT, api, binary_version, now, start_api, stop_api  # noqa: E402
from lab_stats import answer, norm  # noqa: E402

CASE_DIR = os.path.join(REPO_ROOT, "cases", "issue-triage")
PRIMARY = "issue-only"
DIM = "triage_correct"


def load_judges():
    """[(key, rubric body)] in key order with the primary first; `context_file` inlined as `context`.

    A judge rubric may name its own `judge` model (stripped before the rubric is posted); without
    one it is the run's judge, and the PRIMARY key with the run's judge is the benchmark's own.
    """
    out = []
    for path in sorted(glob.glob(os.path.join(CASE_DIR, "judges", "*.json"))):
        key = os.path.splitext(os.path.basename(path))[0]
        with open(path, encoding="utf-8") as f:
            body = json.load(f)
        ctx = body.pop("context_file", None)
        if ctx:
            with open(os.path.join(os.path.dirname(path), ctx), encoding="utf-8") as f:
                body["context"] = f.read()
        out.append((key, body))
    out.sort(key=lambda kb: kb[0] != PRIMARY)
    return out


def stored_answers(base, project, st, expected):
    """[{item, target, input, expected, output, human}] from the run's scores, in item x target order."""
    rows = []
    for lab_run in st["runs"]:
        bid = lab_run["benchmark_id"]
        inputs = [c["input"] for c in api(base, "GET", f"/v1/benchmarks/{bid}")["dataset"]]
        for run in api(base, "GET", f"/v1/benchmarks/{bid}/runs"):
            label = run["report"]["target"]
            for s in api(base, "GET", f"/v1/scores?run={run['id']}&project={project}"):
                cand = ((s.get("detail") or {}).get("candidate") or {}).get("text")
                if not cand:
                    continue
                item = st["items"][s["case_index"] - 1]
                exp, got = expected[item], answer(cand)
                human = norm(got.get("kind")) == exp["kind"] and norm(got.get("sig")) in exp["sigs"]
                rows.append({"item": item, "target": label, "input": inputs[s["case_index"] - 1],
                             "expected": exp["kind"], "output": cand, "human": 1.0 if human else 0.0})
    order = {t: i for i, t in enumerate(st["targets"])}
    pos = {it: i for i, it in enumerate(st["items"])}
    rows.sort(key=lambda r: (pos[r["item"]], order.get(r["target"], 99)))
    return rows


def write_items(path, rows):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        for r in rows:
            f.write(json.dumps({"input": r["input"], "expected": r["expected"], "output": r["output"],
                                "human_score": r["human"], "note": f"{r['item']}|{r['target']}"},
                               ensure_ascii=False) + "\n")


def calibrate(a, st, judge, rubric_id, items_path, report_path, repeat=None):
    env = {k: v for k, v in os.environ.items() if k not in ("ANTHROPIC_API_KEY", "OPENAI_API_KEY")}
    env.update(LIGHTTRACK_URL=st["base"], LIGHTTRACK_JUDGE_MODEL=judge)
    cmd = [st["runner"], "--jobs", str(a.jobs), "calibrate", "--file", items_path,
           "--rubric-id", rubric_id, "--threshold", "0.5", "--report", report_path]
    if repeat:
        cmd += ["--repeat", str(repeat)]
    print("$ " + " ".join(cmd), flush=True)
    # cwd is the state dir: the runner loads `.env` from its cwd, and a key there would move the
    # judge off the seat. Exit 4 is "unverified" (kappa undefined), not a crash.
    code = subprocess.run(cmd, cwd=a.state, env=env).returncode
    if code not in (0, 4) or not os.path.exists(report_path):
        raise SystemExit(f"calibrate exited {code}; no report at {report_path}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--state", required=True)
    ap.add_argument("--tag", default="full")
    ap.add_argument("--case", default=os.path.join(CASE_DIR, "case.json"))
    ap.add_argument("--start-api", action="store_true")
    ap.add_argument("--blind", action="store_true", help="run the judges as their rubrics say: without the expected `kind`")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--repeat", type=int, default=3)
    ap.add_argument("--slice", type=int, default=36, help="answers re-judged for the flip floor")
    ap.add_argument("--only", help="comma-separated phases to run: score,repeat (default both)")
    ap.add_argument("--runner", help="lt-runner for the judge calls (default: the run's); a later "
                    "release may judge what an earlier one generated, and the state says which")
    ap.add_argument("--api-bin", help="lighttrack-api to start (default: the run's)")
    a = ap.parse_args()
    a.state = os.path.abspath(a.state)
    sys.stdout.reconfigure(errors="replace")
    phases = set((a.only or "score,repeat").split(","))
    with open(os.path.join(a.state, f"lab_run-{a.tag}.json"), encoding="utf-8") as f:
        st = json.load(f)
    with open(a.case, encoding="utf-8") as f:
        expected = {i["id"]: i["expected"] for i in json.load(f)["items"]}
    sfx = f"{a.tag}-blind" if a.blind else a.tag
    out_path = os.path.join(a.state, f"lab_judges-{sfx}.json")
    out = {"blind": a.blind}
    if os.path.exists(out_path):
        with open(out_path, encoding="utf-8") as f:
            out = json.load(f)

    if a.runner:
        st["runner"] = a.runner
    if a.api_bin:
        st["api_bin"] = a.api_bin
    out["runner"] = st["runner"]
    out["runner_version"] = binary_version(st["runner"])
    proc = start_api(st["base"], a.state, st.get("api_bin")) if a.start_api else None
    try:
        rows = stored_answers(st["base"], st["project"], st, expected)
        print(f"{len(rows)} stored answers over {len(st['items'])} items x {len(st['targets'])} targets")
        all_items = os.path.join(a.state, f"judge-items-{sfx}.jsonl")
        write_items(all_items, rows)
        # A fixed, spread slice: every k-th answer in item x target order, so it covers every target
        # and the whole item range, and a rerun picks the same answers.
        step = max(1, len(rows) // a.slice)
        slice_items = os.path.join(a.state, f"judge-slice-{sfx}.jsonl")
        write_items(slice_items, rows[::step][: a.slice])

        judges = out.setdefault("judges", {})

        def save():
            # After every phase, not every judge: a seat that gives out during the repeats must not
            # cost the scoring calls that already finished.
            out["updated_at"] = now()
            with open(out_path, "w", encoding="utf-8", newline="\n") as f:
                json.dump(out, f, indent=2)

        for key, body in load_judges():
            judge = body.pop("judge", None) or st["judge"]
            j = judges.setdefault(key, {})
            j["judge"] = judge
            # The benchmark already judged every answer with the run's judge under this prompt.
            from_bench = key == PRIMARY and judge == st["judge"] and not a.blind
            if not a.blind:
                # Another judge, so another rubric: trust in one must not read as trust in the other.
                body.pop("hide_expected", None)
                body["name"] += "-sees-expected"
            if "rubric_id" not in j:
                j["rubric_id"] = api(st["base"], "POST", f"/v1/projects/{st['project']}/rubrics",
                                     body)["id"]
                j["context_chars"] = len(body.get("context") or "")
                save()
            if "score" in phases and not from_bench and "report" not in j:
                rep = os.path.join(a.state, f"judge-{key}-{sfx}.json")
                calibrate(a, st, judge, j["rubric_id"], all_items, rep)
                j["report"] = rep
                save()
            if "repeat" in phases and "repeat_report" not in j:
                rep = os.path.join(a.state, f"judge-{key}-repeat-{sfx}.json")
                calibrate(a, st, judge, j["rubric_id"], slice_items, rep, repeat=a.repeat)
                j["repeat_report"] = rep
                save()
    finally:
        stop_api(proc)
    print(f"judges state in {out_path}")


if __name__ == "__main__":
    main()
