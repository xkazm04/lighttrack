# Harness Bench — does an instruction file change what a coding agent gets right?

> **Experimental (v0.0.12).** Tested end to end with a stand-in harness only; it has not yet been run
> with the real `claude` CLI. Expect rough edges, and check the first run's patches by hand.

A benchmark target is usually a model: it is handed a case and answers with text. An **agent
target** is a coding harness with a set of instruction files. It is handed a task and answers with
a **change to a repository**. The question it lets a benchmark ask is the one a team with a
`CLAUDE.md` cannot otherwise answer: *did my edit to the instructions make the agent better at my
tasks, or did I only make the file longer?*

```
lt-runner --sandbox docker bench --spec examples/harness-bench/harness.yaml --gate
```

Track residue, milestones R8 and R9. What is and is not built is listed
[at the end](#what-is-not-built).

## The spec

```yaml
targets:
  - label: with-skills                  # optional; what the report shows beside the identity
    agent:
      harness: claude-code              # the only harness this build drives
      config: [CLAUDE.md, .claude/skills]
      config_ref: main                  # optional; absent = the working tree
    model: sonnet
    effort: high                        # optional
cases:
  - id: slugify
    input: "In textkit/slug.py, implement slugify(text) …"   # the request the harness is given
    ref: 4f2a91c                        # where the task's workspace starts; absent = HEAD
    env: { TASK: slugify }              # literal values handed to the task's check
```

- **`agent.harness`** is `claude-code`. Any other name is refused by name, in the spec and at
  `POST /v1/projects/:id/benchmarks`.
- **`agent.config`** lists the files and directories under test, relative to the repository root,
  written with `/`. A path that is absolute, contains `..`, or reaches into `.git` is refused. An
  empty list is allowed: the harness then reads whatever the task's `ref` carries.
- **`agent.config_ref`** is the git ref the config is read from. Absent, the config is read from
  the **working tree**, uncommitted edits included — "the instructions as I have them right now".
  Two targets that differ only in `config_ref` are the same harness under two versions of its
  instructions: the A and the B of a paired test ([Identity](#identity-a-target-is-its-config)).
- **`model`** is required. `provider`, `system_prompt`, `system_prompt_file`, `schema_file` and
  `http` are refused on an agent target: the harness owns its provider, and its instructions are
  the `config` files. An inline prompt beside them would be a variable the label does not name.
- A case's **`ref`** is a branch, tag or sha; a value git would read as an option or a range is
  refused. Pin tasks to a sha, so a task does not move when the branch does.
- A case's **`env`** is described under [Scoring](#scoring-the-patch-is-checked-in-the-sandbox).

Stored, an agent target is a `BenchTarget` with `provider: "claude"` and
`kind: { "type": "agent", "harness": …, "config": […], "config_ref"?: … }`.

## Identity: a target is its config

A label is what you called a target. It survives an edit to `CLAUDE.md` unchanged, and a run keyed
by it would compare today's instructions with a baseline that yesterday's earned. So an agent
target is keyed by what it **is**:

```
agent:claude-code@e4606d3333c9/sonnet
      └ harness   └ digest      └ model (and `@effort`, when the target sets one)
```

- **The digest** is the first 12 hex characters of a sha256 over the config files: every file under
  the listed paths, in path order, each as its path and its bytes. Line endings are normalised, so
  a CRLF working tree and the LF blob git stores are one config. The order the paths are listed in
  does not matter; a rename, an added empty file and a line moved from one file to the next all do.
- **It is computed before the first harness run**, from the place the target reads its config:
  the working tree (uncommitted edits included, and every file in a listed directory, tracked or
  not — the same files the overlay copies) or the commit `config_ref` resolved to. The cells then
  use that commit, not the ref again, so a branch that moves mid-run cannot put files in front of
  the harness that the key does not describe. A listed path that is not there is refused by name.
  Do not edit a working-tree config while a run is in flight: the key was taken at the start.
- **The key is the run's `target`**, the score label (`<bench>:<key>#case<n>`), the row in the
  matrix, and what the previous run is looked up under. **Edit a config file and the target is a
  new one, with no inherited baseline**: its first run reads `no_baseline`, whatever the label
  still says. Revert the edit and the old key, with its history, is back.
- **The label is kept for the reader**: the console prints `<label> = <key>` before the run, and
  the run report carries it.

```json
"target": "agent:claude-code@e4606d3333c9/sonnet",
"target_kind": "agent",
"agent": {
  "identity": "agent:claude-code@e4606d3333c9",
  "config_digest": "e4606d3333c9",
  "harness": "claude-code",
  "config": ["CLAUDE.md", ".claude/skills"],
  "config_ref": "main",            // null = the working tree
  "config_commit": "4f2a91c…",     // what config_ref resolved to
  "label": "with-skills"
}
```

### A/B: two targets, two `config_ref`s

Put the same harness and model in a spec twice, reading the config from two places — the working
tree and `main`, or two tags. Each gets its own digest, its own run and its own history, and the
matrix summary tests them against each other **paired, task by task, on the tasks both ran**
(`best` in the stored matrix verdict and the line under the table: the delta, its p-value, the
number of tasks the test ran over, and how many were dropped because only one side ran them). At a
handful of tasks that test is rarely decisive, and the line says so rather than naming a winner.

**A/A.** If the two places hold byte-identical files, the two targets are one target. The run says
so before it starts, keeps both — the second one's key takes `#2`, and its report names its twin
(`agent.twin_of`) — and any difference between the rows is the harness disagreeing with itself on
your tasks, which is worth knowing before you read an A/B. `--gen-samples 2` asks the same
question of a single target: each task is run twice in two fresh workspaces, and `gen_agreement`
per task (and `agreement` on the run) is how often the two runs got the same verdict.

**The gate is the existing one.** Each target is judged against the benchmark's floor and paired
with its own previous run; `--gate` exits 0, 3 (a target regressed) or 4 (unverified) by the same
rules as any comparison ([CI_GATE.md](CI_GATE.md)). Two things follow that are easy to misread. A
target on its first run under a new digest is `no_baseline`, but the run's headline is `passed` if
another target held against its own baseline. And the A-against-B test is reported, not gated: the
exit code never comes from it.

## What one cell does

For each (task, target) the runner:

1. **Creates a throwaway workspace**: `git worktree add --detach <temp>/lt-agent-<pid>-<id>/w <sha>`,
   at the commit the case's `ref` names. The repository is the checkout `lt-runner` was started in,
   or `--agent-repo <dir>` (`LIGHTTRACK_AGENT_REPO`). A worktree and not a clone: it is created in
   the time it takes to write the files, and it shares the object store, so a `config_ref` needs no
   fetch.
2. **Lays the target's config over it.** Each listed path is *replaced*: what the task's ref had
   at that path is removed, then the target's version is copied in (from the working tree) or
   checked out (from `config_ref`). A skill the target deleted does not linger from the ref. A
   listed path that does not exist at the source is an error naming it.
3. **Runs the harness** in the workspace with the case's `input` as the request, under the posture
   [below](#posture-what-the-harness-may-do).
4. **Takes the patch.** The workspace is staged and written as a tree (`git add -A`,
   `git write-tree`) before and after the run; the candidate is `git diff --binary` between the two
   trees. So a **new file is in the patch**, the **config overlay is not** (it is in both trees),
   and the patch is the same on Windows and Linux (both sides are normalised blobs). The config
   paths are also excluded from the diff: a harness that rewrites its own instructions has not
   changed the product. **Ignored files are not in the patch** — a dependency directory the
   harness produced is not its answer, and a task whose answer is a git-ignored file cannot be
   scored this way.
5. **Removes the workspace**: `git worktree remove --force`, the directory, then
   `git worktree prune`. This happens on every exit path — success, a failed harness run, a panic —
   because the workspace is a value that is dropped on all of them. If the directory cannot be
   deleted (a handle still open on Windows), a warning names it.

An empty patch is a candidate like any other: the harness ran and changed nothing, and the check
fails it.

`--gen-samples 2` runs each task twice per target, each in its own workspace, and scores both
patches; `gen_agreement` on the case is how often the same config agreed with itself. An agentic
run has no sampling control to pin, so every agent run is stamped `best-effort`.

## Scoring: the patch is checked in the sandbox

The patch is scored by the existing `exec` dimension ([BENCHMARK_FRAMEWORK.md](BENCHMARK_FRAMEWORK.md) §3d):
it is written to `check.write` inside the sandbox, `check.cmd` runs, and the exit code is the
verdict. Nothing about the harness run is sandboxed; the check is.

An `exec` dimension's `image`, `cmd` and `write` are the rubric's, so every task runs the same
command. A task says which task it is through its **`env`**: literal `NAME: value` pairs added to
that case's `exec` checks on top of the rubric's own `check.env` (the case wins a clash).

```yaml
# rubric: one command for every task
- key: check
  kind: exec
  check: { image: my-fixture@sha256:…, write: /work/patch.diff, cmd: sh /checks/run.sh }
# case: which task this is
- { id: slugify, input: "…", ref: 4f2a91c, env: { TASK: slugify } }
```

- The values are literal. The host environment is never forwarded.
- A name must be a variable name, and one that looks like a credential (`KEY`, `TOKEN`, `SECRET`,
  `PASSWORD`, `CREDENTIAL`, `COOKIE`, any case) is refused: in the spec, at
  `POST /v1/projects/:id/benchmarks` (400), before the first harness run, and again when the
  sandbox job is built. It is the rule a rubric's `check.env` already answered to.
- `env` is applied in **compare mode** — any benchmark with targets — for every target kind, not
  only agent targets. A benchmark with no targets, which judges outputs already stored on its
  cases, does not apply it.

**The check needs the repository; the sandbox gets only the patch.** So the fixture is baked into
the image at the repository's own paths, and the command applies the patch to a copy of it:

```sh
cp -R /fixture/. /tmp/work/ && cd /tmp/work          # the image's root is read-only under docker
git apply --include='src/*' /work/patch.diff         # only the product; see below
python /checks/test_$TASK.py
```

Two rules make such a check honest. Keep the **tests outside the tree the patch is applied to**
(the image's own copy), and apply only the paths that are the task's product, so a patch cannot
rewrite its own grader. And keep installs in the image: under `--sandbox docker` the container has
no network.

**A sandbox is required.** A rubric with an `exec` dimension and no `--sandbox` is refused by name
*before* the first harness run — for a model target that refusal arrives with the first judged
case, which here would be after a harness had already spent seat time on a patch nothing could
check. `--sandbox docker` keeps its defaults: a local container, network off.

The stored candidate (`detail.candidate` on each score) is the patch, cut to 8192 characters with
`truncated: true` when it is longer. **The check always receives the whole patch.**

## Posture: what the harness may do

Decision [D59](DECISIONS.md) (a default, for the owner to confirm).

The harness runs through the engine's one invocation seam in edit mode:

```
claude -p --output-format json --model <model> [--effort <e>]
       --permission-mode acceptEdits --disallowedTools Bash PowerShell
```

with the workspace as its working directory and the request on stdin.

- **Edits are accepted inside the workspace and nothing else is pre-approved.** No tool is on the
  allow list, so a tool that would need a permission prompt gets none in a headless run.
- **The host shells are denied by name.** A deny outranks every allow rule — including one in a
  `.claude/settings.json` that the target's own config overlays, which is the case that matters:
  the settings are part of what is under test and must not be able to grant the run a shell.
- **`bypassPermissions` is never used.** `--bare` is refused with an agent target: it skips
  `CLAUDE.md`, skills and settings, the files being tested.

What this does **not** give you:

- **It is the harness that enforces it.** LightTrack states the posture with flags; it does not
  confine the process. The run is on your machine, as you.
- **The run is not hermetic.** The harness also reads your user-level configuration, as any seat
  run does. Two targets on one machine share it, so a comparison between them is still fair; a
  result is not portable to another machine without saying so.
- **Config is code.** A hook or an MCP server named in an overlaid `.claude/settings.json` is a
  process on this host, started by the harness, outside the tool deny list. Run an agent target
  only over config you would run by hand.
- **A task that needs a command cannot be done.** With no shell the harness cannot run the tests it
  is asked to make pass; it can read and edit. Tasks are written for that.

## What is refused, and when

Before the first harness run, and so before any seat time is spent:

| Refused | Because |
|---|---|
| an `exec` dimension with no `--sandbox` | the patch could not be checked |
| `--pairwise` | a patch is graded by its check, not by a game |
| `--bare` | it skips the files under test |
| a run claimed from the job queue (`lt-runner serve`) | a worker has no checkout it was asked to edit |
| not inside a git checkout | there is nothing to cut a workspace from |
| a case `ref` or a `config_ref` that names no commit | named, with the case id |
| a config path that does not exist where the target reads it | named; found while computing the digest |
| a credential-shaped name in a case's `env` | it would reach the sandbox |
| a harness other than `claude-code` | named |

## Cost and time

- An agent run spends **seat time**, not a priced call. The cost pre-flight line prices one nominal
  completion per cell and is not an estimate of an agent run; the report's `gen_cost_usd` is what
  the harness's own result envelope stated.
- Cells run `--jobs` at a time (default 4), each in its own workspace. Lower it if concurrent runs
  on one seat hit its rate limit.
- A harness run is killed after 30 minutes; `LIGHTTRACK_AGENT_TIMEOUT_SECS` changes that.

## When the seat runs out: `not_run`

A harness that says the seat is spent (a usage limit, a logged-out seat) has not failed the task.
The cell it stopped on, and every cell of that target not yet started, are **not run**:

- the run report says `not_run: <n>` for that target, and the matrix row carries the same count;
- they are **not** in `errored_cases`, and **no score is written** for them — a later reader of
  `/v1/scores` cannot mistake a spent allowance for a failed task;
- they are in no paired test. Pairing is by task, on the tasks both sides ran, so the test's `n`
  drops by the cells that did not run and the report says how many were left out. With one task
  left in common the test is not run at all, and the line says that;
- the target's run, and the comparison, are `partial`. Under `--gate` that is exit 4 (unverified)
  — the same exit a budget-halted run gets, and not a regression. The report's `exhausted` block
  has the harness's own words and the wait it stated, if it stated one. A run in which the seat was
  spent before any task was scored measured nothing and exits 1, as any such run does.

```
  case 2: NOT RUN, not failed: generation error — claude-code seat exhausted: … usage limit reached
  EXHAUSTED: this target's seat is spent — … NOT RUN: 2 of 3 case(s) — each call that met the limit
  and every case not started by then. They are not failures: …
```

With `--jobs` above 1, the cells already in flight when the limit was met finish and are scored;
`not_run` counts the calls that met the limit and the cells never started. `--jobs 1` makes it
"this task and everything after it".

`not_run` is not special to agent targets: a model target whose seat or quota is exhausted
(`FailureClass::Exhausted`) is reported the same way. A **refused** configuration — a missing
credential, an unsupported setting — is a different fact and is unchanged: its first cell is an
errored case and the rest are `latched_cases`.

Re-run when the seat resets. `--cases <ids>` re-runs only the tasks that did not run, but a
targeted re-run is never a baseline or a gate verdict; for those, run the whole thing.

## What a run records

One benchmark run per target, as for any comparison. On the run report, `target` is the
[identity key](#identity-a-target-is-its-config), `target_kind` is `"agent"`, `agent` holds the
identity, the config digest, where the config was read from and the label, and `not_run` counts
the cells a spent seat kept from running. Each case's score carries the patch in
`detail.candidate`, the `exec` verdict and its audit line (image, command, exit code) in the
dimension's reasoning, and the harness's reported tokens and cost under `generation`. The matrix
verdict (`GET /v1/benchmarks/:id/matrices/:id`) holds the paired test between the targets.

**The patch reaches the check byte for byte.** An `exec` check trims its subject by default
(`check.trim`), which is right for a model's answer and wrong for a patch: `git apply` calls a
patch without its final newline corrupt. For an agent target's cells the runner turns that trim
off, whatever the rubric says. (The first real `--sandbox docker` run of the example found this:
every check exited 128.)

## The example

`examples/harness-bench/` is a runnable bench over a fixture that ships in this repository:

- `fixture/textkit/` — three small Python functions, one unwritten and two wrong.
- `fixture/CLAUDE.md` — the instruction file under test.
- `fixture/checks/` — one test file per task and `run.sh`, which applies the patch and runs the
  test named by `$TASK`. `fixture/Dockerfile` bakes the library and the checks into the image.
- `rubric.yaml` — one `exec` dimension. `harness.yaml` — two targets and three tasks.

The two targets read `fixture/CLAUDE.md` from the working tree and from `HEAD`. Untouched they are
the same config, so the first run is an A/A (one digest, the second key ending `#2`): how often the
harness disagrees with itself on these tasks. Edit the file and run again: `working-tree` is a new
target with a new digest and no baseline, `committed` keeps its digest and its history, and the
line under the table is your edit against the committed file.

```sh
docker build -t lt-harness-bench-fixture:v1 examples/harness-bench/fixture
lt-runner --sandbox docker bench --spec examples/harness-bench/harness.yaml --gate
```

The first run has no baseline and exits 4. The second, unchanged, pairs each target with its own
first run and exits 0.

Run it from the repository root. It needs a logged-in `claude` and spends six harness runs. The
tasks use `ref: HEAD` because the fixture ships in the repository it is checked out from, and a
commit cannot name itself; a workspace is therefore a checkout of this whole repository, and the
task text names the fixture's paths.

What has been verified, and how:

- The worktree lifecycle, overlay, patch, case `env`, the digest, the identity key, the A/B and
  A/A, `not_run`, the refusals and the report are covered by tests that drive the real code with a
  **fake harness** (a script the seam spawns in place of `claude`) and a stub sandbox
  (`crates/runner/src/agent_target/`).
- The example itself was run end to end under `--sandbox docker` on Windows with Docker Desktop:
  the image built from `fixture/Dockerfile`, the real `checks/run.sh` in the container
  (`--network=none`, read-only root, uid 10001), a local API, and a **fake harness** that writes
  canned solutions. Untouched (A/A): all six checks pass, exit 4 then exit 0 on the repeat. With
  one line added to the working-tree `CLAUDE.md` (A/B): a new digest, no inherited baseline, and
  the one task the fake solves differently under that config fails its check. With the fake
  reporting a usage limit on the second task: `not_run` on both targets, no score for those
  cells, exit 4. After every run `git worktree list` showed the repository alone and no workspace
  directory or container was left.
- **No test or smoke run has invoked the real `claude`**: a harness run spends a seat. What a real
  harness does with these tasks is the one thing here nobody has watched.

## What is not built

- **A gate on A against B.** The paired test between two configs is reported in the matrix
  verdict; the exit code comes from each target against its own baseline, as for any comparison.
- **A verdict at small n.** Three tasks cannot separate two configs unless one fails nearly
  everything; the report says "not decidable at this sample size" rather than naming a winner. How
  many tasks a given difference needs is the calibration track's power function, not built here.
- **Seat-window scheduling.** A run that meets the limit stops and reports `not_run`; it does not
  wait for the seat to reset and carry on.
- **A digest of what the harness loads that you did not list.** The identity covers the `config`
  paths. A user-level `~/.claude/CLAUDE.md`, the harness's own version and the model behind the
  alias are not in it.
- **A second harness.** Only `claude-code`.
- **A hermetic run.** Only the check is sandboxed.
- **Queued agent runs**, and tasks mined from merged changes.
