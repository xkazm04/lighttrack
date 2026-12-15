#!/usr/bin/env python3
"""Render docs/assets/viewer.gif: the bundled demo as the web viewer shows it, in three frames.

Headless Chrome against a local API that `lt demo` has seeded, so the figure can be redrawn after any
Lab instead of being re-recorded by hand. The case list is shown collapsed on purpose: an opened case
shows the GitHub issue's text, which this repository never stores.

    lighttrack-api & ; lt demo > demo.txt
    python scripts/lab/viewer_gif.py --demo-output demo.txt [--chrome <chrome.exe>]

Needs Pillow. Update the caption in README.md when the numbers in the frames change.
"""

import argparse
import os
import re
import subprocess
import sys
import tempfile

from PIL import Image

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
WIDTH, HEIGHT = 1280, 800
CHROME = r"C:\Program Files\Google\Chrome\Application\chrome.exe"


def shot(chrome, url, height):
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "s.png")
        subprocess.run([chrome, "--headless", "--disable-gpu", "--hide-scrollbars",
                        "--force-device-scale-factor=1", f"--window-size={WIDTH},{height}",
                        "--virtual-time-budget=4000", f"--screenshot={out}", url],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return Image.open(out).convert("RGB").copy()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--demo-output", required=True, help="stdout of `lt demo`")
    ap.add_argument("--chrome", default=CHROME)
    ap.add_argument("--target", default="claude-haiku-low")
    ap.add_argument("--out", default=os.path.join(REPO_ROOT, "docs", "assets", "viewer.gif"))
    a = ap.parse_args()
    with open(a.demo_output, encoding="utf-8") as f:
        urls = re.findall(r"http\S*/ui/judge\?\S+", f.read())
    if not urls:
        sys.exit("no judge page in the demo's output: is it a schema-2 recording?")
    base, query = urls[0].split("/ui/judge?", 1)
    scope = "&".join(p for p in query.split("&") if p.split("=")[0] in ("project", "benchmark"))
    project = re.search(r"project=([^&]+)", query).group(1)
    cases = shot(a.chrome, f"{base}/ui/?{scope}&run=demo-{project}-run-{a.target}", 1700)
    frames = [
        shot(a.chrome, f"{base}/ui/?{scope}", HEIGHT),
        # Scrolled to the selected row and its cases, the way a click lands.
        cases.crop((0, 555, WIDTH, 555 + HEIGHT)),
        shot(a.chrome, urls[0], HEIGHT),
    ]
    # A palette per frame: one shared by all three loses the small pass/fail greens and reds.
    gif = [f.quantize(colors=255, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE) for f in frames]
    gif[0].save(a.out, save_all=True, append_images=gif[1:], duration=[3000, 3000, 5000], loop=0,
                optimize=True)
    print(f"wrote {a.out}: {os.path.getsize(a.out) // 1024} KB, {len(frames)} frames")


if __name__ == "__main__":
    main()
