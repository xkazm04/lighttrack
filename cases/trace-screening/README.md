# Trace screening (Lab #3)

Which recorded agent runs should a judge read? The results are in [`docs/LAB.md`](../../docs/LAB.md).

| file | what it is | written by |
|---|---|---|
| `recording.json` | one row per run: task, whether it failed, what each screener said, and the judge's verdict on the 150 it read | `scripts/lab/trace_lab.py export` |
| `fairness-trials.jsonl` | pass or fail for each trial of `gpt-4.1-mini` (target) and `claude-3-7-sonnet` (reference) on the same tasks | taken from the published results |
| `rubric.txt` | what the judge was asked | hand-authored |

In `recording.json`: `failed` is the dataset's own check (reward below 1). `order` is the run's place in time,
0 the oldest. `rules` and `model` are the two suspicions, 0 to 1. `admitted_by` says why the judge read it;
`judge_failed` and `judge_score` are null when it did not.

The runs come from [tau2-bench](https://github.com/sierra-research/tau2-bench), v1.0.1, commit
`fc0055dc4e0a316c3f83133267fbd6faaa770992`, `data/tau2/results/final`, MIT licence, copyright Sierra
Research. No conversation text is stored here.
