"""Helpers shared by the Lab scripts: the local API, read-only GitHub fetches, a throwaway API process."""

import json
import os
import subprocess
import time
import urllib.error
import urllib.request
from datetime import datetime, timezone

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
UNAUTHENTICATED_PHRASE = "yes, anyone who can reach this port is an admin"


def now():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def head_sha():
    return subprocess.run(["git", "rev-parse", "HEAD"], cwd=REPO_ROOT, check=True,
                          capture_output=True, text=True).stdout.strip()


def api(base, method, path, body=None):
    data = None if body is None else json.dumps(body).encode("utf-8")
    req = urllib.request.Request(base + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.load(r)
    except urllib.error.HTTPError as e:
        raise SystemExit(f"{method} {path} -> {e.code}: {e.read().decode('utf-8', 'replace')}")


def gh_issue(repo, number):
    out = subprocess.run(
        ["gh", "api", f"repos/{repo}/issues/{number}"],
        check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    return json.loads(out)


def start_api(base, state_dir, exe=None):
    """Start lighttrack-api on `base` over a sqlite DB inside `state_dir`; returns the process.

    `exe` is the binary to run: a released `lighttrack-api` from an unpacked archive (a Lab measures
    what users install), else the development build.

    Dev auth on a loopback port with a throwaway DB: the Lab's API holds nothing worth protecting
    and nothing that outlives the run except what export_recording.py reads back out of it.
    """
    bind = base.split("://", 1)[1].rstrip("/")
    db = os.path.join(state_dir, "lab.db").replace("\\", "/")
    env = dict(os.environ)
    env.update(
        LIGHTTRACK_BIND=bind,
        LIGHTTRACK_DATABASE_URL=f"sqlite://{db}",
        LIGHTTRACK_AUTH_MODE="dev",
        LIGHTTRACK_ALLOW_UNAUTHENTICATED=UNAUTHENTICATED_PHRASE,
    )
    log = open(os.path.join(state_dir, "api.log"), "a", encoding="utf-8")
    exe = exe or os.path.join(REPO_ROOT, "target", "debug", "lighttrack-api.exe")
    # cwd = repo root so the API seeds its price book from config/pricing.json.
    proc = subprocess.Popen([exe], cwd=REPO_ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
    for _ in range(60):
        try:
            with urllib.request.urlopen(base + "/health/live", timeout=2):
                return proc
        except OSError:
            if proc.poll() is not None:
                raise SystemExit(f"lighttrack-api exited ({proc.returncode}); see {state_dir}/api.log")
            time.sleep(0.5)
    proc.kill()
    raise SystemExit("lighttrack-api did not come up within 30s")


def binary_version(exe):
    """`<name> <version>` as the binary itself reports it, so a recording names the bytes that ran."""
    out = subprocess.run([exe, "--version"], check=True, capture_output=True, text=True).stdout
    return out.strip().split()[-1]


def stop_api(proc):
    if proc is not None and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
