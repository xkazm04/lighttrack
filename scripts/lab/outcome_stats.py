"""Lab #4: a judge asked only for the outcome, and whether free rules can pick what it reads.

Recomputes every table of the Lab from the two committed recordings, with no model and no network.

    python scripts/lab/outcome_stats.py
"""

import json
import random
from pathlib import Path

from screen_stats import BUDGETS, RESAMPLES, SEED, auc, caught, interval, kappa, ranked

CASES = Path(__file__).resolve().parents[2] / "cases" / "trace-screening"
SETS = {"retail, o4-mini": "outcome-retail.json", "telecom, gpt-4.1": "outcome-telecom.json"}


def judged(rows, rubric):
    return [(r[rubric], r["failed"]) for r in rows if rubric in r]


def agreement(name, rows, rubric, rng):
    """One run per task, so runs are resampled as they are."""
    pairs = judged(rows, rubric)
    if not pairs:
        return
    lo, hi = interval([kappa(rng.choices(pairs, k=len(pairs))) for _ in range(RESAMPLES)])
    bad = sum(f for _, f in pairs)
    print(f"  {name:18}{rubric:16}{len(pairs)} runs  kappa {kappa(pairs):.2f} [{lo:.2f}, {hi:.2f}]  "
          f"caught {sum(j and f for j, f in pairs)} of {bad}  "
          f"wrongly failed {sum(j and not f for j, f in pairs)} of {len(pairs) - bad}")


def rubrics_paired(rows, rng):
    both = [(r["outcome_failed"], r["both_failed"], r["failed"]) for r in rows if "both_failed" in r]

    def gap(sample):
        return kappa([(o, f) for o, _, f in sample]) - kappa([(b, f) for _, b, f in sample])

    lo, hi = interval([gap(rng.choices(both, k=len(both))) for _ in range(RESAMPLES)])
    print(f"  outcome rubric - outcome and process rubric, same {len(both)} runs: "
          f"{gap(both):+.2f} [{lo:+.2f}, {hi:+.2f}]")


def rules_against_random(name, rows, arm, rng):
    by_task = {}
    for r in rows:
        by_task.setdefault(r["task"], []).append(r)
    tasks, gaps = sorted(by_task), []
    for _ in range(RESAMPLES):
        sample = [r for t in rng.choices(tasks, k=len(tasks)) for r in by_task[t]]
        hit = caught(ranked(sample, lambda r: r[arm], rng), BUDGETS)
        gaps.append([h - c for h, c in zip(hit, caught(ranked(sample, lambda r: 0, rng), BUDGETS))])
    cells = []
    for g in zip(*gaps):
        lo, hi = interval(g)
        cells.append(f"{sum(g) / len(g):+.1%} [{lo:+.1%}, {hi:+.1%}]".rjust(26))
    print(f"  {name:18}{arm:12}AUC {auc(rows, arm):.2f}" + "".join(cells))


def main():
    rng = random.Random(SEED)
    sets = {n: json.loads((CASES / f).read_text(encoding="utf-8"))["runs"] for n, f in SETS.items()}
    print("The judge against the dataset's own check")
    for name, rows in sets.items():
        for rubric in ("outcome_failed", "both_failed"):
            agreement(name, rows, rubric, rng)
    rubrics_paired(sets["retail, o4-mini"], rng)
    print(f"\nFailures found by the rules minus random, at budgets of {', '.join(f'{b:.0%}' for b in BUDGETS)}")
    pooled = [dict(r, task=n + r["task"]) for n, rows in sets.items() for r in rows]
    for name, rows in [*sets.items(), ("pooled", pooled)]:
        for arm in ("rules", "rules_retry"):
            rules_against_random(name, rows, arm, rng)


if __name__ == "__main__":
    main()
