//! `agent` targets and the task keys they read (`ref`, `env`), as a spec states them.

use std::path::Path;

use lighttrack_core::TargetKind;

use super::parse::from_str;

const HEAD: &str =
    "name: harness\nrubric:\n  dimensions: [ { key: ok, kind: exact, weight: 1 } ]\n";

fn spec(targets: &str, cases: &str) -> anyhow::Result<super::ResolvedSpec> {
    from_str(
        &format!("{HEAD}targets:\n{targets}cases:\n{cases}"),
        Path::new("."),
    )
}

const TASK: &str = "  - { id: t1, input: do it, ref: HEAD~1, env: { TASK: slugify } }\n";

#[test]
fn an_agent_target_resolves_onto_the_agent_kind() {
    let s = spec(
        "  - label: with-skills\n    agent: { harness: claude-code, config: [CLAUDE.md, .claude/skills], config_ref: main }\n    model: sonnet\n    effort: high\n  - agent: { harness: claude-code }\n    model: opus\n",
        TASK,
    )
    .expect("an agent spec parses");
    let a = &s.targets[0];
    assert_eq!(
        (a.provider.as_str(), a.model.as_str()),
        ("claude", "sonnet")
    );
    assert_eq!(a.display_label(), "with-skills");
    assert!(a.effort.is_some());
    assert_eq!(
        a.kind,
        TargetKind::Agent {
            harness: "claude-code".into(),
            config: vec!["CLAUDE.md".into(), ".claude/skills".into()],
            config_ref: Some("main".into()),
        }
    );
    // No label and no config: a bare harness, shown under a name that says what it is.
    let b = &s.targets[1];
    assert_eq!(b.display_label(), "agent:claude-code/opus");
    assert_eq!(
        b.kind,
        TargetKind::Agent {
            harness: "claude-code".into(),
            config: vec![],
            config_ref: None,
        }
    );
    // The task keys the agent target reads.
    assert_eq!(s.cases[0].git_ref.as_deref(), Some("HEAD~1"));
    assert_eq!(s.cases[0].env.as_ref().unwrap()["TASK"], "slugify");
}

#[test]
fn what_an_agent_target_cannot_be_is_refused_by_name() {
    let bad = |targets: &str, needle: &str| {
        let e = spec(targets, TASK).expect_err(needle).to_string();
        assert!(e.contains(needle), "wanted `{needle}` in: {e}");
    };
    // Only the harness this build drives.
    bad(
        "  - agent: { harness: codex }\n    model: gpt-5\n",
        "harness `codex` is not one this build drives",
    );
    bad(
        "  - agent: { config: [CLAUDE.md] }\n    model: sonnet\n",
        "`harness` is required",
    );
    bad(
        "  - agent: { harness: claude-code }\n",
        "`model` is required",
    );
    // A typo inside the block is a typo, not an ignored key.
    bad(
        "  - agent: { harness: claude-code, confg: [CLAUDE.md] }\n    model: sonnet\n",
        "unknown key `confg` in targets[0].agent",
    );
    // The harness owns its provider and its instructions.
    for (k, v) in [
        ("provider", "anthropic"),
        ("system_prompt", "be brief"),
        ("http", "https://x.example.com/a"),
    ] {
        bad(
            &format!("  - agent: {{ harness: claude-code }}\n    model: sonnet\n    {k}: {v}\n"),
            &format!("`{k}` has no meaning on an `agent` target"),
        );
    }
    // A config path stays inside the checkout; a ref is never an option.
    bad(
        "  - agent: { harness: claude-code, config: [../secrets] }\n    model: sonnet\n",
        "leaves the repository",
    );
    bad(
        "  - agent: { harness: claude-code, config_ref: \"--upload-pack=x\" }\n    model: sonnet\n",
        "config_ref",
    );
}

#[test]
fn a_task_ref_and_env_are_checked_where_they_are_written() {
    let bad = |case: &str, needle: &str| {
        let e = spec(
            "  - agent: { harness: claude-code }\n    model: sonnet\n",
            case,
        )
        .expect_err(needle)
        .to_string();
        assert!(e.contains(needle), "wanted `{needle}` in: {e}");
    };
    bad("  - { input: x, ref: \"-f\" }\n", "is not a git ref");
    bad("  - { input: x, ref: \"a..b\" }\n", "is not a git ref");
    // The credential-shaped refusal a rubric's `check.env` already had, now on the case too.
    bad(
        "  - { input: x, env: { GITHUB_TOKEN: abc } }\n",
        "`GITHUB_TOKEN`, whose name looks like a credential",
    );
    bad(
        "  - { input: x, env: { api_key: abc } }\n",
        "looks like a credential",
    );
}

/// The shipped example is a spec this build accepts, and each of its parts points at something
/// that exists: every task's `TASK` has a test in the fixture, every config path is in the
/// repository, and the one `exec` dimension is a valid one.
#[test]
fn the_harness_bench_example_is_a_valid_spec_over_its_own_fixture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = root.join("examples/harness-bench");
    let s = super::parse::load(&dir.join("harness.yaml").to_string_lossy())
        .expect("the example parses");
    assert_eq!(s.targets.len(), 2);
    for t in &s.targets {
        t.validate_agent().expect("a runnable agent target");
        let TargetKind::Agent { config, .. } = &t.kind else {
            panic!("{} is not an agent target", t.display_label());
        };
        for path in config {
            assert!(
                root.join(path).is_file(),
                "config `{path}` is not in the repository"
            );
        }
    }
    assert!(!s.model_judged(), "scored by its check, not by a judge");
    let exec = &s.rubric.dimensions[0];
    assert!(exec.kind.is_exec());
    exec.check
        .validate_exec(&exec.key)
        .expect("a valid exec check");
    assert_eq!(s.cases.len(), 3);
    for c in &s.cases {
        let task = &c.env.as_ref().expect("env")["TASK"];
        assert_eq!(c.id.as_deref(), Some(task.as_str()));
        assert_eq!(c.git_ref.as_deref(), Some("HEAD"));
        assert!(
            dir.join(format!("fixture/checks/test_{task}.py")).is_file(),
            "task `{task}` has no check"
        );
    }
}
