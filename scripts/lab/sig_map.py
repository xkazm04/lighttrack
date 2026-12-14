#!/usr/bin/env python3
"""Generate the judge's SIG ownership map from kubernetes/community `sigs.yaml` at a pinned commit.

Lab #1's judge read each issue alone and called plausible-but-different SIG routing "reasonable":
it could not know which SIG owns what. Lab #2 gives it that knowledge as the rubric's `context`.
The map is generated, never written by hand: a hand-written summary drafted after reading Lab #1's
misses would be fitted to them, and the agreement it earned would be a training score.

Kept: each SIG's label, name and mission statement, and its subproject names, for the SIGs in the
case taxonomy. Dropped: leadership, contacts, meetings and OWNERS links (personal data, and cost).

    python scripts/lab/sig_map.py [--sha <kubernetes/community commit>] [--out cases/issue-triage/sig-map.md]

Read-only GitHub calls through `gh api`. Needs PyYAML.
"""

import argparse
import json
import os
import subprocess
import sys

import yaml

SOURCE_REPO = "kubernetes/community"
# Pinned so the map Lab #2 measured is the map anyone regenerates. Change it only with a new Lab.
DEFAULT_SHA = "3d002c1bc595e0f608556696d4bacabb261bd9b4"
HERE = os.path.dirname(os.path.abspath(__file__))
CASE = os.path.join(HERE, "..", "..", "cases", "issue-triage", "case.json")


def fetch(sha):
    out = subprocess.run(
        ["gh", "api", f"repos/{SOURCE_REPO}/contents/sigs.yaml?ref={sha}",
         "-H", "Accept: application/vnd.github.raw"],
        check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    return yaml.safe_load(out)


def render(doc, sigs_in_taxonomy, sha):
    lines = [
        "Kubernetes SIG ownership map: which Special Interest Group owns which part of the project.",
        f"Generated from {SOURCE_REPO} sigs.yaml at commit {sha[:12]}; one entry per SIG label.",
        "",
    ]
    by_label = {g["label"]: g for g in doc["sigs"]}
    for label in sorted(sigs_in_taxonomy):
        g = by_label.get(label)
        if g is None:
            lines.append(f"sig/{label}: (no entry in sigs.yaml)")
            lines.append("")
            continue
        mission = " ".join((g.get("mission_statement") or "").split())
        subs = ", ".join(p["name"] for p in g.get("subprojects", []))
        lines.append(f"sig/{label} ({g['name']}): {mission}")
        if subs:
            lines.append(f"  Subprojects: {subs}.")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--sha", default=DEFAULT_SHA)
    ap.add_argument("--case", default=CASE)
    ap.add_argument("--out", default=os.path.join(HERE, "..", "..", "cases", "issue-triage", "sig-map.md"))
    a = ap.parse_args()
    with open(a.case, encoding="utf-8") as f:
        sigs = json.load(f)["taxonomy"]["sigs"]
    text = render(fetch(a.sha), sigs, a.sha)
    with open(a.out, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print(f"wrote {a.out}: {len(text)} chars, {len(sigs)} SIGs", file=sys.stderr)


if __name__ == "__main__":
    main()
