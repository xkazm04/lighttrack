#!/usr/bin/env python3
"""Summarise a recorded Lab run: per-target accuracy, cost, latency, and judge-vs-human agreement.

Reads only committed files (case.json + recording.json), plus the run's state file when given for
the excluded / slash-label counts. The human label is the maintainers' triage: 1 when the predicted
kind equals expected.kind AND the predicted sig is one of expected.sigs (cases/README.md).

    python scripts/lab/lab_stats.py [--state <scratch>/lab --tag full]
"""

import argparse
import json
import os
import statistics
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from lab_common import REPO_ROOT  # noqa: E402


def answer(text):
    """The first JSON object in a candidate's text (a fenced or prefixed answer still has one)."""
    dec = json.JSONDecoder()
    for i, ch in enumerate(text or ""):
        if ch == "{":
            try:
                v, _ = dec.raw_decode(text, i)
            except ValueError:
                continue
            if isinstance(v, dict):
                return v
    return {}


def norm(v):
    return str(v).strip().lower() if v is not None else None


def kappa(pairs):
    """Cohen's kappa for binary (judge, human) pairs, with the four cells."""
    n = len(pairs)
    tp = sum(1 for j, h in pairs if j and h)
    tn = sum(1 for j, h in pairs if not j and not h)
    fp = sum(1 for j, h in pairs if j and not h)
    fn = sum(1 for j, h in pairs if not j and h)
    if n == 0:
        return None, (tp, fp, fn, tn)
    po = (tp + tn) / n
    pe = ((tp + fp) / n) * ((tp + fn) / n) + ((fn + tn) / n) * ((fp + tn) / n)
    k = None if pe == 1 else (po - pe) / (1 - pe)
    return k, (tp, fp, fn, tn)


def judges_table(rec, expected, leaky):
    """Schema 2: every judge's kappa on the SAME answers, beside its repeatability floor."""
    print("\n| judge | n | kappa | judge1/human1 | judge1/human0 | judge0/human1 | judge0/human0 | flips |")
    print("|---|---|---|---|---|---|---|---|")
    primary = rec["judges"][0]["key"]
    for j in rec["judges"]:
        ps = []
        for r in rec["results"]:
            exp, got = expected[r["item"]], answer(r["output"])
            h = norm(got.get("kind")) == exp["kind"] and norm(got.get("sig")) in exp["sigs"]
            v = r["verdict"] if j["key"] == primary else (r.get("verdicts") or {}).get(j["key"])
            score = (v or {}).get("dimensions", {}).get("triage_correct")
            if score is not None:
                ps.append((score >= 0.5, h))
        k, (tp, fp, fn, tn) = kappa(ps)
        rep = j.get("repeatability")
        fl = f"{100 * rep['flip_rate']:.0f}% ({rep['flipped']}/{rep['items']}, {rep['repeats']} runs)" if rep else "-"
        ks = f"{k:.3f}" if k is not None else "undefined"
        print(f"| {j['key']} ({j.get('label', '')}) | {len(ps)} | {ks} | {tp} | {fp} | {fn} | {tn} | {fl} |")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--case", default=os.path.join(REPO_ROOT, "cases/issue-triage/case.json"))
    ap.add_argument("--recording", default=os.path.join(REPO_ROOT, "cases/issue-triage/recording.json"))
    ap.add_argument("--state")
    ap.add_argument("--tag", default="full")
    a = ap.parse_args()
    with open(a.case, encoding="utf-8") as f:
        expected = {i["id"]: i["expected"] for i in json.load(f)["items"]}
    with open(a.recording, encoding="utf-8") as f:
        rec = json.load(f)
    st = {}
    if a.state:
        with open(os.path.join(a.state, f"lab_run-{a.tag}.json"), encoding="utf-8") as f:
            st = json.load(f)
    leaky = set(st.get("residual_label_items", []))

    print(f"judge {rec['judge']}; lighttrack {rec['lighttrack']}; recorded {rec['recorded_at']}")
    if st:
        print(f"items run {len(st['items'])}; excluded (edited) {len(st['excluded'])}; "
              f"prow lines stripped {len(st.get('stripped_items', []))}; residual label mentions "
              f"{len(leaky)}; wall clock {st.get('wall_clock_s')}s")
    print("| target | rows | pass | kind acc | sig acc | human ok | triage_correct | p50 ms | $ gen | $ judge |")
    print("|---|---|---|---|---|---|---|---|---|---|")
    pairs, pairs_clean, disagreements, malformed = [], [], [], []
    for t in rec["targets"]:
        rows = [r for r in rec["results"] if r["target"] == t["id"]]
        if not rows:
            print(f"| {t['id']} | 0 | - | - | - | - | - | - | - | - |")
            continue
        kind_ok, sig_ok, human, tc, lat, gen_cost, judge_cost = [], [], [], [], [], [], []
        for r in rows:
            exp, got = expected[r["item"]], answer(r["output"])
            k = norm(got.get("kind")) == exp["kind"]
            s = norm(got.get("sig")) in exp["sigs"]
            h = k and s
            j = r["verdict"]["dimensions"].get("triage_correct")
            kind_ok.append(k)
            sig_ok.append(s)
            human.append(h)
            if not got:
                malformed.append((t["id"], r["item"]))
            if j is not None:
                tc.append(j)
                pairs.append((j >= 0.5, h))
                if r["item"] not in leaky:
                    pairs_clean.append((j >= 0.5, h))
                if (j >= 0.5) != h:
                    disagreements.append((t["id"], r["item"], j, h))
            if "latency_ms" in r:
                lat.append(r["latency_ms"])
            if "cost_usd" in r:
                gen_cost.append(r["cost_usd"])
            judge_cost.append(r["verdict"].get("judge_cost_usd", 0.0))
        pct = lambda xs: f"{100 * sum(xs) / len(xs):.0f}%"  # noqa: E731
        gen = f"${sum(gen_cost):.4f}" if len(gen_cost) == len(rows) else (
            "unpriced" if not gen_cost else f">=${sum(gen_cost):.4f} ({len(gen_cost)}/{len(rows)} priced)")
        print(f"| {t['id']} | {len(rows)} | {pct([r['verdict']['pass'] for r in rows])} | {pct(kind_ok)} "
              f"| {pct(sig_ok)} | {pct(human)} | {statistics.mean(tc):.3f} | "
              f"{statistics.median(lat) if lat else '-'} | {gen} | ${sum(judge_cost):.4f} |")

    for name, ps in (("all rows", pairs), ("rows whose input has no residual label mention", pairs_clean)):
        k, (tp, fp, fn, tn) = kappa(ps)
        ks = f"{k:.3f}" if k is not None else "undefined"
        print(f"\njudge triage_correct>=0.5 vs human label, {name}: n={len(ps)} kappa={ks} "
              f"[judge1/human1={tp} judge1/human0={fp} judge0/human1={fn} judge0/human0={tn}]")
    if rec.get("judges"):
        judges_table(rec, expected, leaky)

    print("\ndisagreements (target, issue, judge triage_correct, human):")
    for d in disagreements:
        print(f"  {d[0]} #{d[1]} judge={d[2]} human={int(d[3])}")
    print(f"\noutputs with no JSON object: {malformed or 'none'}")


if __name__ == "__main__":
    main()
