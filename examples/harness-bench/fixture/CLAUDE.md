# textkit — notes for a coding agent

`textkit/` is a tiny pure-Python text library. These notes are the config under test in
`examples/harness-bench/harness.yaml`: edit them, re-run the bench, and see whether a task moves.

- Standard library only. No new dependencies, no new files unless the task asks for one.
- Keep every public function's name and signature. Callers and the checks import them as they are.
- Functions are pure: no printing, no reading files, no mutating an argument.
- Change only what the task names. The tests in `checks/` are the grader's, not yours to edit — the
  grader runs its own copy.
- Prefer the plain reading of the task text over a clever one; the examples in it are exact.
