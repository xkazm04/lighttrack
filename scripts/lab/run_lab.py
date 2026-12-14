#!/usr/bin/env python3
"""Run the issue-triage seat ladder against a local LightTrack API: the reproducible Lab procedure.

Prerequisites (one time per machine):
  cargo build -p lighttrack-api -p lighttrack-runner
  rustc -O --edition 2021 scripts/lab/capture_shim.rs -o <state>/bin/claude.exe
  cp <state>/bin/claude.exe <state>/bin/codex.exe
  `gh` logged in (read-only issue fetches); `claude` and `codex` logged in to their seats.
  NO ANTHROPIC_API_KEY in the environment: the Claude rows and the judge must run on the
  subscription seat (the runner logs `claude auth: seat/subscription OAuth`).

Procedure:
  python scripts/lab/run_lab.py --state <scratch>/lab --start-api --smoke   # 2 issues x 2 targets
  python scripts/lab/run_lab.py --state <scratch>/lab --start-api          # the full ladder
  python scripts/lab/judge_lab.py --state <scratch>/lab --start-api        # the other judges, same answers
  python scripts/lab/export_recording.py --state <scratch>/lab --start-api
  python scripts/lab/lab_stats.py

On a release (Lab #2 on): add --api-bin <unpacked>/lighttrack-api.exe and --runner
<unpacked>/lt-runner.exe to run_lab.py; the other scripts read both paths from the run state.

Issue text is fetched at run time and lives only in the throwaway DB and the capture files under
--state; an item whose `updated_at` moved since selection is excluded and counted. The capture shim
exists because a compare run persists every verdict but not the candidate text a recording needs.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lab_common import (  # noqa: E402
    REPO_ROOT, api, binary_version, gh_issue, head_sha, now, start_api, stop_api,
)

# The ladder Lab #2 ran. Lab #1 also listed codex/gpt-5.5 at low and medium; the ChatGPT seat refuses
# that model, so those rows never produced an answer and are not attempted again.
LADDER = [
    ("claude", "haiku", "low"),
    ("claude", "sonnet", "low"),
    ("claude", "opus", "low"),
    ("codex", "gpt-5.6-sol", "low"),
]
SMOKE_TARGETS = ["claude/haiku@low", "codex/gpt-5.6-sol@low"]
REAL_CLAUDE = os.path.expandvars(r"%USERPROFILE%\.local\bin\claude.exe")
REAL_CODEX = (
    r"C:\nvm4w\nodejs\node_modules\@openai\codex\node_modules\@openai\codex-win32-x64"
    r"\vendor\x86_64-pc-windows-msvc\bin\codex.exe"
)


# What survives the case's strip rule and still names a label: counted per item, so a residual leak
# (an inline `kind/bug`, a `/sig` mid-sentence) is a number in the run state rather than a surprise.
RESIDUAL_LABEL = re.compile(r"(?:^|\s)/(?:kind|sig)\s|\b(?:kind|sig)/[a-z]")


def label(t):
    return f"{t[0]}/{t[1]}@{t[2]}"


def parse_label(s):
    provider, rest = s.split("/", 1)
    model, effort = rest.rsplit("@", 1)
    return (provider, model, effort)


def release_sha(version):
    """The commit a release tag points at: what released binaries were built from, unlike HEAD."""
    out = subprocess.run(["git", "rev-list", "-n", "1", f"v{version}"], cwd=REPO_ROOT,
                         capture_output=True, text=True)
    return out.stdout.strip() or head_sha()


def render(case, issue):
    """The case's input for one issue: strip prow command lines, THEN truncate, then template."""
    body = issue.get("body") or ""
    pattern = case.get("strip_line_pattern")
    stripped = re.sub(pattern, "", body) if pattern else body
    text = case["input_template"].format(title=issue["title"], body=stripped[: case["max_body_chars"]])
    return text, stripped != body


def fetch_items(case, limit):
    """Fetch each item's text; keep it only if `updated_at` still matches the selection."""
    kept, excluded, stripped, residual = [], [], [], []
    for item in case["items"]:
        if limit and len(kept) >= limit:
            break
        issue = gh_issue(case["source"]["repo"], item["id"])
        if issue.get("updated_at") != item["updated_at"]:
            excluded.append({"id": item["id"], "now": issue.get("updated_at")})
            continue
        text, did_strip = render(case, issue)
        if did_strip:
            stripped.append(item["id"])
        if RESIDUAL_LABEL.search(text):
            residual.append(item["id"])
        kept.append((item, text))
    return kept, excluded, stripped, residual


def create_benchmark(base, project, case, rubric_id, judge, targets, kept, name):
    body = {
        "name": name,
        "judge_model": judge,
        "rubric_id": rubric_id,
        "targets": [
            {"provider": p, "model": m, "effort": e, "system_prompt": case["system_prompt"]}
            for (p, m, e) in targets
        ],
        "dataset": [{"input": text, "expected": item["expected"]["kind"]} for item, text in kept],
    }
    return api(base, "POST", f"/v1/projects/{project}/benchmarks", body)["id"]


def run_runner(a, bench_id, capture_dir, log_path):
    bin_dir = os.path.join(a.state, "bin")
    env = {k: v for k, v in os.environ.items() if k not in ("ANTHROPIC_API_KEY", "OPENAI_API_KEY")}
    env.update(
        LIGHTTRACK_URL=a.base,
        LIGHTTRACK_CLAUDE_BIN=os.path.join(bin_dir, "claude.exe"),
        LIGHTTRACK_CODEX_BIN=os.path.join(bin_dir, "codex.exe"),
        LT_CAPTURE_REAL_CLAUDE=a.real_claude,
        LT_CAPTURE_REAL_CODEX=a.real_codex,
        LT_CAPTURE_DIR=capture_dir,
    )
    cmd = [a.runner, "--jobs", str(a.jobs), "bench", "--benchmark", bench_id]
    # cwd is the state dir, never the repo: the runner loads `.env` from its cwd, and a stray key
    # there would move the Claude rows off the seat and onto metered API billing.
    with open(log_path, "w", encoding="utf-8", newline="\n") as log:
        log.write("$ " + " ".join(cmd) + "\n")
        log.flush()
        proc = subprocess.Popen(
            cmd, cwd=a.state, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, encoding="utf-8", errors="replace",
        )
        for line in proc.stdout:
            sys.stdout.write(line)
            log.write(line)
            log.flush()
        return proc.wait()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--state", required=True, help="scratch dir: DB, captures, logs, run state")
    ap.add_argument("--base", default="http://127.0.0.1:8791")
    ap.add_argument("--project", default="lab")
    ap.add_argument("--case", default=os.path.join(REPO_ROOT, "cases/issue-triage/case.json"))
    ap.add_argument("--rubric", default=os.path.join(REPO_ROOT, "cases/issue-triage/rubric.json"))
    ap.add_argument("--judge", default="anthropic/claude-fable-5-2")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--smoke", action="store_true", help="2 issues x 2 targets")
    ap.add_argument("--targets", help="comma-separated provider/model@effort, overriding the ladder")
    ap.add_argument("--split", action="store_true",
                    help="one benchmark run per target, each under the runner's own --max-cost default")
    ap.add_argument("--runner", default=os.path.join(REPO_ROOT, "target/debug/lt-runner.exe"))
    ap.add_argument("--real-claude", default=REAL_CLAUDE)
    ap.add_argument("--real-codex", default=REAL_CODEX)
    ap.add_argument("--api-bin", help="lighttrack-api to start (a released binary); default: the dev build")
    ap.add_argument("--start-api", action="store_true", help="start lighttrack-api on --base")
    a = ap.parse_args()
    a.state = os.path.abspath(a.state)
    # The runner prints non-ASCII (arrows, ×); a cp1250 console must not kill the relay mid-run.
    sys.stdout.reconfigure(errors="replace")

    with open(a.case, encoding="utf-8") as f:
        case = json.load(f)
    with open(a.rubric, encoding="utf-8") as f:
        rubric = json.load(f)
    if a.targets:
        targets = [parse_label(x.strip()) for x in a.targets.split(",") if x.strip()]
    else:
        targets = [t for t in LADDER if not a.smoke or label(t) in SMOKE_TARGETS]
    tag = "smoke" if a.smoke else "full"
    capture_dir = os.path.join(a.state, f"captures-{tag}")
    os.makedirs(capture_dir, exist_ok=True)

    api_proc = start_api(a.base, a.state, a.api_bin) if a.start_api else None
    try:
        kept, excluded, stripped, residual = fetch_items(case, 2 if a.smoke else 0)
        print(f"items kept {len(kept)}, excluded (edited since selection) {len(excluded)}, "
              f"prow lines stripped from {len(stripped)}, residual label mentions in {len(residual)}")
        rubric_id = api(a.base, "POST", f"/v1/projects/{a.project}/rubrics", rubric)["id"]
        state = {
            "tag": tag, "base": a.base, "project": a.project, "rubric_id": rubric_id,
            "judge": a.judge, "targets": [label(t) for t in targets],
            "items": [item["id"] for item, _ in kept], "excluded": excluded,
            "stripped_items": stripped, "residual_label_items": residual,
            "capture_dir": capture_dir, "started_at": now(), "runs": [],
            # The checkout the binaries were built from, taken now: HEAD can move before export.
            "lighttrack_sha": release_sha(binary_version(a.runner)) if a.api_bin else head_sha(),
            # What the binaries say they are: the released version when the Lab runs on a release.
            "lighttrack_version": binary_version(a.runner),
            "runner": a.runner, "api_bin": a.api_bin,
        }
        # --split was Lab #1's workaround for a cost ceiling that charged seat list price as spend
        # (fixed in v0.0.10); it remains for running one target at a time.
        groups = [[t] for t in targets] if a.split else [targets]
        t0 = time.monotonic()
        state_path = os.path.join(a.state, f"lab_run-{tag}.json")
        for n, group in enumerate(groups, start=1):
            name = f"issue-triage-lab-{tag}-{int(time.time())}-{n}"
            bench_id = create_benchmark(
                a.base, a.project, case, rubric_id, a.judge, group, kept, name
            )
            log = os.path.join(a.state, f"runner-{tag}-{n}.log")
            g0 = time.monotonic()
            code = run_runner(a, bench_id, capture_dir, log)
            state["runs"].append({
                "benchmark_id": bench_id, "targets": [label(t) for t in group], "log": log,
                "runner_exit": code, "wall_clock_s": round(time.monotonic() - g0, 1),
            })
            state.update(finished_at=now(), wall_clock_s=round(time.monotonic() - t0, 1))
            # Written after every run, so a seat that gives out mid-ladder leaves what already ran.
            with open(state_path, "w", encoding="utf-8", newline="\n") as f:
                json.dump(state, f, indent=2)
            print(f"run {n}/{len(groups)}: runner exit {code}; state in {state_path}")
    finally:
        stop_api(api_proc)


if __name__ == "__main__":
    main()
