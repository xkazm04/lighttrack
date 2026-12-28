"""Lab #3: how many failed runs a judge budget reaches, by how the runs are chosen.

Recomputes every table of the Lab from `cases/trace-screening/recording.json`, with no model and no
network. One row per recorded run: its task, whether it failed (the dataset's own programmatic
check, never shown to a screener or a judge), and what each screener said.

    python scripts/lab/screen_stats.py [recording.json]
"""

import json
import random
import sys
from collections import defaultdict
from pathlib import Path

SEED = 20261228
BUDGETS = (0.05, 0.10, 0.20)
RESAMPLES = 2000
THINNED_DRAWS = 1000
THINNED_SHARE = 0.05


def ranked(rows, key, rng):
    """Most suspicious first. Equal scores are ordered by chance, never by file order."""
    return sorted(rows, key=lambda r: (-key(r), rng.random()))


def rules_then_model(rows, rng):
    """The model reads only the half the rules rank highest; the rest rank below it, by rules."""
    by_rules = ranked(rows, lambda r: r["rules"], rng)
    half = (len(rows) + 1) // 2
    return ranked(by_rules[:half], lambda r: r["model"], rng) + by_rules[half:]


ARMS = {
    "random": lambda rows, rng: ranked(rows, lambda r: 0, rng),
    "newest first": lambda rows, rng: ranked(rows, lambda r: r["order"], rng),
    "errors first": lambda rows, rng: ranked(rows, lambda r: r["errors"], rng),
    "rules": lambda rows, rng: ranked(rows, lambda r: r["rules"], rng),
    "small model": lambda rows, rng: ranked(rows, lambda r: r["model"], rng),
    "rules, then small model": rules_then_model,
    "longest run (not planned)": lambda rows, rng: ranked(rows, lambda r: r["steps"], rng),
}


def caught(order, budgets):
    """Share of all failures found in the first `budget` of the order, for each budget."""
    total = sum(r["failed"] for r in order)
    out = []
    for b in budgets:
        k = round(b * len(order))
        out.append(sum(r["failed"] for r in order[:k]) / total if total else 0.0)
    return out


def point(rows, arm, rng, draws=200):
    """Mean over tie orders."""
    runs = [caught(ARMS[arm](rows, rng), BUDGETS) for _ in range(draws)]
    return [sum(c) / draws for c in zip(*runs)]


def interval(values, level=0.95):
    v = sorted(values)
    cut = (1 - level) / 2
    return v[int(cut * len(v))], v[min(len(v) - 1, int((1 - cut) * len(v)))]


def bootstrap(rows, rng):
    """Resamples TASKS: four runs of one task are not four independent observations."""
    by_task = defaultdict(list)
    for r in rows:
        by_task[r["task"]].append(r)
    tasks = sorted(by_task)
    out = defaultdict(list)
    for _ in range(RESAMPLES):
        sample = [r for t in rng.choices(tasks, k=len(tasks)) for r in by_task[t]]
        for arm in ARMS:
            out[arm].append(caught(ARMS[arm](sample, rng), BUDGETS))
    return out


def thinned(rows, rng):
    """All passes and few enough failures that they are 5% of the runs, redrawn many times."""
    passes = [r for r in rows if not r["failed"]]
    fails = [r for r in rows if r["failed"]]
    n = round(len(passes) * THINNED_SHARE / (1 - THINNED_SHARE))
    out = defaultdict(list)
    for _ in range(THINNED_DRAWS):
        sample = passes + rng.sample(fails, n)
        for arm in ARMS:
            out[arm].append(caught(ARMS[arm](sample, rng), BUDGETS))
    return out, len(passes) + n, n


def auc(rows, key):
    """Chance that a failed run scores above a passed one; ties count half."""
    bad = [r[key] for r in rows if r["failed"]]
    good = [r[key] for r in rows if not r["failed"]]
    wins = sum((b > g) + 0.5 * (b == g) for b in bad for g in good)
    return wins / (len(bad) * len(good))


def kappa(pairs):
    """Agreement beyond chance; 0 when one side gave a single answer, where it means nothing."""
    n = len(pairs)
    agree = sum(a == b for a, b in pairs) / n
    pa, pb = sum(a for a, _ in pairs) / n, sum(b for _, b in pairs) / n
    chance = pa * pb + (1 - pa) * (1 - pb)
    return (agree - chance) / (1 - chance) if chance < 1 else 0.0


def judge_table(rows, rng):
    print("\nThe judge against the dataset's own check")
    for slice_, title in (("random", "picked at random"), ("suspicion", "picked by suspicion")):
        seen = [r for r in rows if r.get("judge_failed") is not None and r.get("admitted_by") == slice_]
        if not seen:
            continue
        said = [r for r in seen if r["judge_failed"]]
        failed = [r for r in seen if r["failed"]]
        hit = sum(r["failed"] for r in said)
        by_task = defaultdict(list)
        for r in seen:
            by_task[r["task"]].append((r["judge_failed"], r["failed"]))
        tasks = sorted(by_task)
        ks = [kappa([p for t in rng.choices(tasks, k=len(tasks)) for p in by_task[t]]) for _ in range(RESAMPLES)]
        lo, hi = interval(ks)
        k = kappa([(r["judge_failed"], r["failed"]) for r in seen])
        print(f"  {title}: {len(seen)} runs, {len(failed)} failed; the judge failed {len(said)}, "
              f"{hit} of them rightly; it caught {hit} of {len(failed)}; kappa {k:.2f} [{lo:.2f}, {hi:.2f}]")


def main():
    default = Path(__file__).resolve().parents[2] / "cases" / "trace-screening" / "recording.json"
    rows = json.loads(Path(sys.argv[1] if len(sys.argv) > 1 else default).read_text(encoding="utf-8"))["runs"]
    rng = random.Random(SEED)
    failures = sum(r["failed"] for r in rows)
    print(f"{len(rows)} runs of {len({r['task'] for r in rows})} tasks, {failures} failed ({failures / len(rows):.0%})")
    print(f"AUC: rules {auc(rows, 'rules'):.3f}, small model {auc(rows, 'model'):.3f}, "
          f"longest run {auc(rows, 'steps'):.3f}\n")
    boot = bootstrap(rows, rng)
    head = "".join(f"{f'budget {b:.0%}':>22}" for b in BUDGETS)
    print(f"Share of failures caught\n{'':28}{head}")
    print(f"{'best possible':28}" + "".join(f"{min(1, round(b * len(rows)) / failures):>22.0%}" for b in BUDGETS))
    for arm in ARMS:
        cells = []
        for i, p in enumerate(point(rows, arm, rng)):
            lo, hi = interval([s[i] for s in boot[arm]])
            cells.append(f"{p:.0%} [{lo:.0%}, {hi:.0%}]".rjust(22))
        print(f"{arm:28}" + "".join(cells))
    print("\nDifference, paired over the same resampled tasks (a winner needs an interval off zero)")
    for a, b in (("small model", "random"), ("rules", "random"), ("rules, then small model", "random"),
                 ("small model", "rules"), ("small model", "longest run (not planned)")):
        cells = []
        for i in range(len(BUDGETS)):
            d = [x[i] - y[i] for x, y in zip(boot[a], boot[b])]
            lo, hi = interval(d)
            cells.append(f"{sum(d) / len(d):+.0%} [{lo:+.0%}, {hi:+.0%}]".rjust(22))
        print(f"{a + ' - ' + b[:12]:28.28}" + "".join(cells))
    thin, n, k = thinned(rows, rng)
    print(f"\nThinned to {k} failures in {n} runs ({k / n:.0%}), mean of {THINNED_DRAWS} draws")
    print(f"{'best possible':28}" + "".join(f"{min(1, round(b * n) / k):>22.0%}" for b in BUDGETS))
    for arm in ARMS:
        cells = []
        for i in range(len(BUDGETS)):
            v = [s[i] for s in thin[arm]]
            lo, hi = interval(v)
            cells.append(f"{sum(v) / len(v):.0%} [{lo:.0%}, {hi:.0%}]".rjust(22))
        print(f"{arm:28}" + "".join(cells))
    judge_table(rows, rng)


if __name__ == "__main__":
    main()
