#!/usr/bin/env python3
"""What each judge's kappa is worth: beside a rule with no model in it, and where only the SIG is open.

The human label is "kind AND sig are right". A judge whose prompt shows the maintainers' kind can
reach a high kappa by comparing one word, so every judge is printed beside the rule that does exactly
that (`kind == reference`), and again over only the answers whose kind is right, where agreement has
to come from judging the SIG. Intervals resample ISSUES, not answers: four models' answers to one
issue are not four independent observations.

    python scripts/lab/judge_stats.py      # reads case.json, recording.json, with-reference.json
"""

import argparse
import json
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lab_common import REPO_ROOT  # noqa: E402
from lab_stats import answer, kappa, norm  # noqa: E402

CASE_DIR = os.path.join(REPO_ROOT, "cases", "issue-triage")
DRAWS, SEED = 4000, 7
DIM = "triage_correct"


def load(name):
    with open(os.path.join(CASE_DIR, name), encoding="utf-8") as f:
        return json.load(f)


def interval(by_issue, stat):
    """95% percentile interval of `stat(keys)` over issues drawn with replacement."""
    rng, issues, vals = random.Random(SEED), list(by_issue), []
    for _ in range(DRAWS):
        v = stat([k for i in rng.choices(issues, k=len(issues)) for k in by_issue[i]])
        if v is not None:
            vals.append(v)
    vals.sort()
    return vals[int(0.025 * len(vals))], vals[int(0.975 * len(vals)) - 1]


def main():
    argparse.ArgumentParser(description=__doc__.splitlines()[0]).parse_args()
    expected = {i["id"]: i["expected"] for i in load("case.json")["items"]}
    rec = load("recording.json")
    kind, sig, judges = {}, {}, {}
    run = rec["judges"][0]
    for r in rec["results"]:
        key, exp, got = f"{r['item']}|{r['target']}", expected[r["item"]], answer(r["output"])
        kind[key] = norm(got.get("kind")) == exp["kind"]
        sig[key] = norm(got.get("sig")) in exp["sigs"]
        judges.setdefault(f"{run['judge']}, sees kind (the run)", {})[key] = r["verdict"]["dimensions"][DIM]
    for name, j in load("with-reference.json")["judges"].items():
        judges[f"{j['judge']}, {name}, sees kind"] = j["scores"]
    for j in rec["judges"][1:]:
        judges[f"{j['judge']}, {j['key']}, BLIND"] = {
            f"{r['item']}|{r['target']}": r["verdicts"][j["key"]]["dimensions"][DIM]
            for r in rec["results"] if j["key"] in r.get("verdicts", {})}
    human = {k: kind[k] and sig[k] for k in kind}
    passes = {n: {k: v >= 0.5 for k, v in s.items()} for n, s in judges.items()}
    passes = {"RULE: kind == reference (no model)": kind, **passes}
    open_sig = [k for k in kind if kind[k]]

    def group(keys):
        out = {}
        for k in keys:
            out.setdefault(k.split("|")[0], []).append(k)
        return out

    all_by, sig_by = group(kind), group(open_sig)
    print(f"{len(human)} answers, {sum(human.values())} right; kind wrong {sum(not v for v in kind.values())}; "
          f"kind right but sig wrong {sum(not sig[k] for k in open_sig)}\n")
    print("| judge | n | kappa, all [95%] | wrong kinds caught | kappa, kind right [95%] | wrong SIGs caught | right answers failed |")
    print("|---|---|---|---|---|---|---|")
    for n, p in passes.items():
        k_all = lambda ks, p=p: kappa([(p[k], human[k]) for k in ks if k in p])[0]  # noqa: E731
        k_sig = lambda ks, p=p: kappa([(p[k], sig[k]) for k in ks if k in p])[0]  # noqa: E731
        a, (lo, hi) = k_all(kind), interval(all_by, k_all)
        wrong_k = [k for k in kind if not kind[k] and k in p]
        wrong_s = [k for k in open_sig if not sig[k] and k in p]
        right = [k for k in human if human[k] and k in p]
        if n.startswith("RULE"):
            s = "0.00"
        else:
            b, (slo, shi) = k_sig(open_sig), interval(sig_by, k_sig)
            s = f"{b:.3f} [{slo:.2f}, {shi:.2f}]"
        print(f"| {n} | {len(p)} | {a:.3f} [{lo:.2f}, {hi:.2f}] | {sum(not p[k] for k in wrong_k)}/{len(wrong_k)} "
              f"| {s} | {sum(not p[k] for k in wrong_s)}/{len(wrong_s)} | {sum(not p[k] for k in right)}/{len(right)} |")
    print("\npaired differences (same answers):")
    names = list(passes)
    for cond in ("sees kind", "BLIND"):
        x, y = ([n for n in names if f", {k}, {cond}" in n] for k in ("issue-only", "sig-map"))
        if not x or not y:
            continue
        for title, keys, by, truth in (("all answers", list(kind), all_by, human), ("kind right", open_sig, sig_by, sig)):
            d = lambda ks, p=passes[x[0]], q=passes[y[0]], t=truth: (  # noqa: E731
                None if None in (u := (kappa([(p[k], t[k]) for k in ks if k in p and k in q])[0],
                                       kappa([(q[k], t[k]) for k in ks if k in p and k in q])[0])) else u[1] - u[0])
            lo, hi = interval(by, d)
            print(f"  SIG map effect, {cond}, {title}: {d(keys):+.3f} [{lo:+.2f}, {hi:+.2f}]")


if __name__ == "__main__":
    main()
