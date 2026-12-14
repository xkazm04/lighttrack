#!/usr/bin/env python3
"""Select the issue-triage case items from kubernetes/kubernetes and write cases/issue-triage/case.json.

Read-only GitHub calls only, through `gh api` (or urllib + GITHUB_TOKEN when `gh` is absent).
Issue TEXT is read to apply the body-length rule and then dropped: case.json carries ids,
updated_at and the maintainers' labels, never a title or body (cases/README.md).

    python scripts/lab/select_issues.py [--target 36] [--out cases/issue-triage/case.json]
                                        [--exclude <earlier case.json> ...]

`--exclude` keeps a new Lab's items disjoint from an earlier Lab's: when the earlier set informed a
change to the judge (Lab #2's ownership map came from reading Lab #1's misses), agreement measured
on those same items would be a training score, not a measurement.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import urllib.parse
import urllib.request
from collections import Counter
from datetime import datetime, timedelta, timezone

REPO = "kubernetes/kubernetes"
MAX_BODY_CHARS = 4000
MAX_SOURCE_BODY = 20_000
KIND_CAP_SHARE = 0.5
# An item edited after the recording is skipped by every replay, so a recently-active issue rots
# the case fast; one untouched for a month is the stable kind worth pinning.
STABLE_DAYS = 30
INPUT_TEMPLATE = "Title: {title}\n\n{body}"
# Prow command lines (`/kind bug`, `/sig node`, `/assign`, ...) are the maintainers' answer written
# into the body; left in, the case measures copying, not triage. A command word must be followed by
# blank space or end of line, so a body line that is a path (`/home/prow/go/src/...`, stack traces)
# stays: it is evidence. `\r?` because GitHub bodies are CRLF and `$` matches only before `\n` in
# both Python's `re` and Rust's `regex`. Applied to the body (every match replaced by ""), BEFORE
# truncation to max_body_chars.
STRIP_LINE_PATTERN = r"(?m)^[ \t]*/[a-z][a-z-]*(?:[ \t].*)?\r?$"
RULE = (
    "kubernetes/kubernetes issues (not PRs) labelled triage/accepted with exactly one kind/* label "
    "and at least one sig/* label; stable first: closed issues not updated for at least 30 days, "
    "then (only if short) closed issues updated more recently, then open ones in the same order; "
    "most recently updated first within each tier; bodies empty or over 20000 chars skipped; no "
    "kind above 50% of the items."
)


def gh_api(path, params=None, paginate=False):
    """GET a GitHub API path; returns parsed JSON (a list concatenated across pages when paginating)."""
    query = ("?" + urllib.parse.urlencode(params)) if params else ""
    if shutil.which("gh"):
        cmd = ["gh", "api", "-X", "GET", path + query]
        if paginate:
            cmd.insert(2, "--paginate")
            cmd += ["--jq", ".[]"]
        out = subprocess.run(cmd, check=True, capture_output=True, text=True, encoding="utf-8").stdout
        if paginate:
            return [json.loads(line) for line in out.splitlines() if line.strip()]
        return json.loads(out)
    token = os.environ.get("GITHUB_TOKEN")
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "lighttrack-lab"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    results, page = [], 1
    while True:
        p = dict(params or {})
        if paginate:
            p.update(per_page=100, page=page)
        url = f"https://api.github.com/{path}?{urllib.parse.urlencode(p)}"
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers)) as r:
            data = json.load(r)
        if not paginate:
            return data
        results += data
        if len(data) < 100:
            return results
        page += 1


def taxonomy():
    names = [lbl["name"] for lbl in gh_api(f"repos/{REPO}/labels", paginate=True)]
    kinds = sorted(n[len("kind/"):] for n in names if n.startswith("kind/"))
    sigs = sorted(n[len("sig/"):] for n in names if n.startswith("sig/"))
    return kinds, sigs


def system_prompt(kinds, sigs):
    return (
        "You triage GitHub issues for the kubernetes/kubernetes repository. Read the issue and choose "
        "the single kind label and the single owning SIG that a kubernetes maintainer would apply.\n"
        "Allowed kinds: " + ", ".join(kinds) + ".\n"
        "Allowed sigs: " + ", ".join(sigs) + ".\n"
        'Answer ONLY with a JSON object of the form {"kind": "<one allowed kind>", "sig": "<one '
        'allowed sig>", "reason": "<one sentence>"} and nothing else: no prose, no code fences.'
    )


def candidates(state, before=None):
    """Yield search hits for one issue state, most recently updated first (search caps at 1000)."""
    q = f"repo:{REPO} is:issue is:{state} label:triage/accepted"
    if before:
        q += f" updated:<{before}"
    for page in range(1, 11):
        hits = gh_api(
            "search/issues",
            {"q": q, "sort": "updated", "order": "desc", "per_page": 100, "page": page},
        )["items"]
        yield from hits
        if len(hits) < 100:
            return


def qualifies(issue, kinds, sigs):
    """The maintainers' labels when the issue meets the rule, else None."""
    if "pull_request" in issue:
        return None
    labels = [lbl["name"] for lbl in issue["labels"]]
    k = [n[len("kind/"):] for n in labels if n.startswith("kind/")]
    s = sorted(n[len("sig/"):] for n in labels if n.startswith("sig/"))
    if len(k) != 1 or not s or k[0] not in kinds or any(x not in sigs for x in s):
        return None
    body = issue.get("body") or ""
    if not body.strip() or len(body) > MAX_SOURCE_BODY:
        return None
    return {"kind": k[0], "sigs": s}


def select(target, kinds, sigs, excluded=frozenset()):
    cap = int(target * KIND_CAP_SHARE)
    items, per_kind, seen = [], Counter(), set(excluded)
    stable_before = (datetime.now(timezone.utc) - timedelta(days=STABLE_DAYS)).strftime("%Y-%m-%d")
    tiers = [("closed", stable_before), ("closed", None), ("open", stable_before), ("open", None)]
    for state, before in tiers:
        for issue in candidates(state, before):
            if len(items) >= target:
                return items
            if issue["number"] in seen:
                continue
            seen.add(issue["number"])
            expected = qualifies(issue, kinds, sigs)
            if expected is None or per_kind[expected["kind"]] >= cap:
                continue
            per_kind[expected["kind"]] += 1
            items.append(
                {"id": str(issue["number"]), "updated_at": issue["updated_at"], "expected": expected}
            )
    return items


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--target", type=int, default=36)
    ap.add_argument("--minimum", type=int, default=30)
    ap.add_argument("--out", default="cases/issue-triage/case.json")
    ap.add_argument("--exclude", action="append", default=[],
                    help="an earlier case.json whose items must not be selected again (repeatable)")
    a = ap.parse_args()

    excluded = set()
    for path in a.exclude:
        with open(path, encoding="utf-8") as f:
            excluded |= {int(i["id"]) for i in json.load(f)["items"]}
    kinds, sigs = taxonomy()
    items = select(a.target, kinds, sigs, frozenset(excluded))
    if len(items) < a.minimum:
        sys.exit(f"only {len(items)} qualifying issues found; need at least {a.minimum}")
    rule = RULE
    if excluded:
        rule += f" Excludes the {len(excluded)} items of the earlier set(s) passed with --exclude."
    case = {
        "schema": "lighttrack-case/1",
        "name": "issue-triage",
        "source": {"kind": "github-issues", "repo": REPO},
        "selection": {
            "rule": rule,
            "selected_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        },
        "taxonomy": {"kinds": kinds, "sigs": sigs},
        "input_template": INPUT_TEMPLATE,
        "strip_line_pattern": STRIP_LINE_PATTERN,
        "max_body_chars": MAX_BODY_CHARS,
        "system_prompt": system_prompt(kinds, sigs),
        "items": items,
    }
    with open(a.out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(case, f, indent=2, ensure_ascii=False)
        f.write("\n")
    spread = Counter(i["expected"]["kind"] for i in items)
    print(f"wrote {a.out}: {len(items)} items; kinds {dict(spread.most_common())}")


if __name__ == "__main__":
    main()
