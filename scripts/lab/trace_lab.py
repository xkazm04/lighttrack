"""Labs #3 and #4: load recorded agent runs into LightTrack, and export what was said about them.

    python scripts/lab/trace_lab.py load <tau2 results.json> <project name> <truth.json> [--one-per-task]
    python scripts/lab/trace_lab.py export <truth.json> <recording.json> [--rules-api URL]
    python scripts/lab/trace_lab.py verdicts <truth.json> <recording.json> --judged-api URL

The runs are tau2-bench's published trajectories (MIT). The API never receives whether a run failed:
that stays in `truth.json`, and trace ids are hashes that say nothing of the task or the trial. Also
left out: the run's cost, seed and reason for ending. The exported recording holds no transcript text.

Needs LIGHTTRACK_URL, LIGHTTRACK_KEY, and an API started with LIGHTTRACK_MAX_TS_SKEW_PAST_SECS large
enough for runs recorded in 2025. The commands between the two steps are in docs/LAB.md.
"""

import argparse
import hashlib
import json
import os
import sys
import urllib.request

# Every event repeats the conversation so far, so a hundred long ones time the server out.
BATCH = 20


def request(method, path, body=None, base=None):
    base = base or os.environ.get("LIGHTTRACK_URL", "http://127.0.0.1:8787")
    headers = {"Content-Type": "application/json"}
    if os.environ.get("LIGHTTRACK_KEY"):
        headers["Authorization"] = "Bearer " + os.environ["LIGHTTRACK_KEY"]
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, method=method, data=data, headers=headers)
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read() or b"null")


def openai_message(m):
    if m["role"] == "tool":
        return {"role": "tool", "tool_call_id": m["id"], "content": m["content"]}
    out = {"role": m["role"], "content": m.get("content")}
    if m.get("tool_calls"):
        out["tool_calls"] = [
            {"id": c["id"], "type": "function",
             "function": {"name": c["name"], "arguments": json.dumps(c["arguments"])}}
            for c in m["tool_calls"]
        ]
    return out


def events(run, trace_id, project, policy, model):
    """One event per model call: everything said so far in, that one message out."""
    said = [{"role": "system", "content": policy}]
    n = 0
    for m in run["messages"]:
        # Telecom customers act on their own phone. The application never sees that, only what they say.
        if m["role"] == "tool" and m.get("requestor") == "user":
            continue
        if m["role"] == "user":
            if not m.get("content"):
                continue
            m = {"role": "user", "content": m["content"]}
        msg = openai_message(m)
        # The opening greeting is a fixed string and has no usage: no model wrote it.
        if m["role"] == "assistant" and m.get("usage"):
            yield {
                "id": f"{trace_id}-{n}", "span_id": f"{trace_id}-s{n}", "trace_id": trace_id,
                "project_id": project, "provider": "openai", "model": model,
                "ts": m["timestamp"] + "Z", "input": list(said), "output": msg,
                "usage": {"input": m["usage"]["prompt_tokens"], "output": m["usage"]["completion_tokens"]},
            }
            n += 1
        said.append(msg)


def send(batch):
    # The batch door answers 200 with a verdict per item, so a refusal is easy to miss.
    results = request("POST", "/v1/events/batch", batch)["results"]
    refused = [r for r in results if r.get("status") != "accepted"]
    if refused:
        sys.exit(f"{len(refused)} events refused, first: {json.dumps(refused[0])}")


def one_per_task(runs):
    """One trial of each task, picked by a hash: independent runs, and nobody's choice."""
    pick = {}
    for r in sorted(runs, key=lambda r: hashlib.sha256(("lab4" + r["id"]).encode()).hexdigest()):
        pick.setdefault(r["task_id"], r)
    return list(pick.values())


def load(args):
    with open(args.source, encoding="utf-8") as f:
        data = json.load(f)
    project = request("POST", "/v1/projects", {"name": args.name})["id"]
    policy = data["info"]["environment_info"]["policy"]
    model = data["info"]["agent_info"]["llm"]
    truth, batch, sent = {}, [], 0
    runs = one_per_task(data["simulations"]) if args.one_per_task else data["simulations"]
    for run in runs:
        trace_id = "run-" + hashlib.sha256(("lab3" + run["id"]).encode()).hexdigest()[:16]
        truth[trace_id] = {"task": run["task_id"], "reward": run["reward_info"]["reward"],
                           "start": run["start_time"]}
        for e in events(run, trace_id, project, policy, model):
            batch.append(e)
            if len(batch) == BATCH:
                send(batch)
                sent, batch = sent + len(batch), []
    if batch:
        send(batch)
        sent += len(batch)
    with open(args.truth, "w", encoding="utf-8") as f:
        json.dump({"project": project, "runs": truth}, f)
    print(f"{args.name}: project {project}, {len(truth)} runs, {sent} events")


def screens(project, kind, base=None):
    """The newest screen of each trace by `kind` ("rules" or "model")."""
    out, cursor = {}, ""
    while True:
        page = request("GET", f"/v1/trace-screens?project={project}&limit=200{cursor}", base=base)
        for s in page["screens"]:
            if s["screener"].startswith(kind) and s["trace_id"] not in out:
                out[s["trace_id"]] = s
        if not page.get("next_cursor"):
            return out
        cursor = "&cursor=" + page["next_cursor"]


def export(args):
    with open(args.truth, encoding="utf-8") as f:
        d = json.load(f)
    runs, project = d["runs"], d["project"]
    by_rules, by_model = screens(project, "rules", args.rules_api), screens(project, "model")
    missing = [t for t in runs if t not in by_rules or t not in by_model]
    if missing:
        sys.exit(f"{len(missing)} runs lack a screen, first {missing[0]}: screen them before exporting")
    rows = []
    for order, t in enumerate(sorted(runs, key=lambda t: (runs[t]["start"], t))):
        trace = request("GET", f"/v1/traces/{t}")
        verdict = next(iter(trace["scores"]), None)
        rows.append({
            "id": t, "task": runs[t]["task"], "failed": runs[t]["reward"] < 1, "order": order,
            "steps": trace["spans"] if isinstance(trace["spans"], int) else len(trace["spans"]),
            "errors": trace.get("errors", 0), "rules": by_rules[t]["suspicion"],
            "signals": by_rules[t].get("signals", []), "model": by_model[t]["suspicion"],
            "admitted_by": by_model[t].get("admitted_by"),
            "judge_failed": None if verdict is None else not verdict["pass"],
            "judge_score": None if verdict is None else verdict["value"],
        })
    write_rows(args.recording, rows)
    print(f"{len(rows)} runs, {sum(r['judge_failed'] is not None for r in rows)} judged")


def write_rows(path, rows):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        # One run a line, so a change to one of them is one line of diff.
        f.write('{"runs": [\n' + ",\n".join(json.dumps(r) for r in rows) + "\n]}\n")


def verdicts(args):
    """Lab #4: both rule versions over every run, and each rubric's verdict on the runs it judged."""
    with open(args.truth, encoding="utf-8") as f:
        d = json.load(f)
    here = os.path.join(os.path.dirname(__file__), "..", "..", "cases", "trace-screening")
    rubrics = {}
    for name, file in (("outcome", "rubric-outcome.txt"), ("both", "rubric.txt")):
        with open(os.path.join(here, file), encoding="utf-8") as f:
            rubrics[f.read().strip()] = name + "_failed"
    old, new = screens(d["project"], "rules/1"), screens(d["project"], "rules/2")
    judged = {t["trace_id"] for t in request("GET", "/v1/traces?limit=1000", base=args.judged_api)}
    rows = []
    for t, r in sorted(d["runs"].items()):
        # A telecom task id spells out the faults planted in it, up to several hundred characters.
        task = r["task"] if len(r["task"]) < 9 else hashlib.sha256(r["task"].encode()).hexdigest()[:10]
        row = {"id": t, "task": task, "failed": r["reward"] < 1, "rules": old[t]["suspicion"],
               "rules_retry": new[t]["suspicion"]}
        if t in judged:
            for s in request("GET", f"/v1/traces/{t}", base=args.judged_api)["scores"]:
                row[rubrics[s["rubric"].strip()]] = not s["pass"]
        rows.append(row)
    write_rows(args.recording, rows)
    print(f"{len(rows)} runs, {sum('outcome_failed' in r for r in rows)} judged")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(required=True)
    a = sub.add_parser("load")
    a.add_argument("source")
    a.add_argument("name")
    a.add_argument("truth")
    a.add_argument("--one-per-task", action="store_true")
    a.set_defaults(run=load)
    a = sub.add_parser("export")
    a.add_argument("truth")
    a.add_argument("recording")
    a.add_argument("--rules-api", help="API holding the rules pass, when it is another one")
    a.set_defaults(run=export)
    a = sub.add_parser("verdicts")
    a.add_argument("truth")
    a.add_argument("recording")
    a.add_argument("--judged-api", required=True, help="API holding the judged runs")
    a.set_defaults(run=verdicts)
    args = p.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
