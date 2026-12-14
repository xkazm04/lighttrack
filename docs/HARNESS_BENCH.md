# Harness Bench — does an instruction file change what a coding agent gets right?

A benchmark target is usually a model: it is handed a case and answers with text. An **agent
target** is a coding harness with a set of instruction files. It is handed a task and answers with
a **change to a repository**. The question it lets a benchmark ask is the one a team with a
`CLAUDE.md` cannot otherwise answer: *did my edit to the instructions make the agent better at my
tasks, or did I only make the file longer?*

```
lt-runner --sandbox docker bench --spec examples/harness-bench/harness.yaml
```

Track residue, milestone R8. What is and is not built is listed [at the end](#what-is-not-built).

## The spec

```yaml
targets:
  - label: with-skills                  # optional; default `agent:<harness>/<model>`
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
  instructions.
- **`model`** is required. `provider`, `system_prompt`, `system_prompt_file`, `schema_file` and
  `http` are refused on an agent target: the harness owns its provider, and its instructions are
  the `config` files. An inline prompt beside them would be a variable the label does not name.
- A case's **`ref`** is a branch, tag or sha; a value git would read as an option or a range is
  refused. Pin tasks to a sha, so a task does not move when the branch does.
- A case's **`env`** is described under [Scoring](#scoring-the-patch-is-checked-in-the-sandbox).

Stored, an agent target is a `BenchTarget` with `provider: "claude"` and
`kind: { "type": "agent", "harness": …, "config": […], "config_ref"?: … }`.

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

Decision [D-residue-8](DECISIONS.md) (a default, for the owner to confirm).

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
| a config path that does not exist where the target reads it | named |
| a credential-shaped name in a case's `env` | it would reach the sandbox |
| a harness other than `claude-code` | named |

## Cost and time

- An agent run spends **seat time**, not a priced call. The cost pre-flight line prices one nominal
  completion per cell and is not an estimate of an agent run; the report's `gen_cost_usd` is what
  the harness's own result envelope stated.
- Cells run `--jobs` at a time (default 4), each in its own workspace. Lower it if concurrent runs
  on one seat hit its rate limit.
- A harness run is killed after 30 minutes; `LIGHTTRACK_AGENT_TIMEOUT_SECS` changes that.
- When the harness says the seat is spent (a usage limit, a logged-out seat), the cell is not
  scored and is not counted as a failed task: it is an error on that cell, the target stops being
  dispatched, the remaining cells are skipped, and the run is `partial`. Reporting those cells as
  their own `not_run` count is [not built yet](#what-is-not-built).

## What a run records

One benchmark run per target, as for any comparison. On the run report, `target_kind` is `"agent"`.
Each case's score carries the patch in `detail.candidate`, the `exec` verdict and its audit line
(image, command, exit code) in the dimension's reasoning, and the harness's reported tokens and
cost under `generation`.

## The example

`examples/harness-bench/` is a runnable bench over a fixture that ships in this repository:

- `fixture/textkit/` — three small Python functions, one unwritten and two wrong.
- `fixture/CLAUDE.md` — the instruction file under test.
- `fixture/checks/` — one test file per task and `run.sh`, which applies the patch and runs the
  test named by `$TASK`. `fixture/Dockerfile` bakes the library and the checks into the image.
- `rubric.yaml` — one `exec` dimension. `harness.yaml` — two targets and three tasks.

The two targets read `fixture/CLAUDE.md` from the working tree and from `HEAD`. Untouched they are
the same config, so the first run is an A/A: how often the harness disagrees with itself on these
tasks. Edit the file, run again, and the `working-tree` row is your edit.

```sh
docker build -t lt-harness-bench-fixture:v1 examples/harness-bench/fixture
lt-runner --sandbox docker bench --spec examples/harness-bench/harness.yaml
```

Run it from the repository root. It needs a logged-in `claude` and spends six harness runs. The
tasks use `ref: HEAD` because the fixture ships in the repository it is checked out from, and a
commit cannot name itself; a workspace is therefore a checkout of this whole repository, and the
task text names the fixture's paths.

What has been verified, and how: the worktree lifecycle, overlay, patch, case `env`, the refusals
and the report are covered by tests that drive the real code with a **fake harness** (a script the
seam spawns in place of `claude`) and a stub sandbox (`crates/runner/src/agent_target/`). The
example's `run.sh` was run by hand, outside a container, against a solved patch (all three tasks
pass), an empty patch (fails) and a patch that rewrites a test (does not pass). **Building the
image and the `--sandbox docker` run of the example have not been run**, and no test or smoke run
has invoked the real `claude`.

## What is not built

- **Config identity.** A target's label is its `label`, or `agent:<harness>/<model>`. A digest of
  the config files in the label (so that an edited config is a new target with no inherited
  baseline) is the next milestone. Until then, give two configs two labels.
- **`not_run`.** A cell the seat could not run is an errored or skipped cell today, as above.
- **A paired verdict between two configs.** Each target is compared with its own history by the
  existing gate; the report does not yet pair target A with target B.
- **A second harness.** Only `claude-code`.
- **A hermetic run.** Only the check is sandboxed.
- **Queued agent runs**, and tasks mined from merged changes.
