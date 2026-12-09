#!/usr/bin/env python3
"""Speed on large files.

    cargo build --release -p pdf2word-core --example bench
    python3 tools/bench.py run --bench target/release/examples/bench   # eval/report/bench.json
    python3 tools/bench.py compare eval/report/bench.json eval/bench-baseline.json

`run` times the steps of `crates/core/examples/bench.rs` on geotopo-book
(117 pages, 5 MB, from the corpus: `python3 tools/eval.py fetch`) and on the
same book joined ten times (1,170 pages, 55 MB): opening a page for
editing, turning pages, editing a line, searching, converting.

`compare` looks at how each step grows from the book to the ten books. The
growth does not depend on the machine, unlike the times themselves: a step
that grew much faster than in the baseline (a page that reads the whole
document again, a search that reads every page twice) fails the check. The
times are shown next to the baseline's and only reported when they are
several times slower, since machines differ.

Memory is checked too: each step records the most memory it allocated at
once beyond what was already held (the Rust side: lopdf's objects, layouts,
the document written; PDFium's own memory is only in the process's peak).
Unlike times this does not depend on the machine, so a step on the ten books
that needs much more than in the baseline fails the check: editing a page
must not read the whole document into memory again.
"""
import argparse
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BOOK = ROOT / "eval" / "corpus" / "geotopo-book.pdf"
REPORT = ROOT / "eval" / "report" / "bench.json"

# The long document is converted only in flow mode (and to Markdown is the
# same reading): the other modes read its pages the same way.
RUNS = [
    {"name": "book", "repeat": 1, "convert": "flow,continuous,exact,md"},
    {"name": "ten books", "repeat": 10, "convert": "flow"},
]

# Steps shorter than this on the long document are not judged: their
# growth is mostly noise.
FLOOR = 0.25
# A step may grow this many times more than in the baseline before it fails.
GROWTH_TOLERANCE = 1.6
# Times this many times the baseline's are reported (not failed).
SLOWER = 3.0
# A step may need this many times the baseline's memory, plus MEMORY_SLACK
# megabytes, before it fails.
MEMORY_TOLERANCE = 1.5
MEMORY_SLACK = 20


def run(args):
    out = {}
    for r in RUNS:
        cmd = [args.bench, str(args.file), "--repeat", str(r["repeat"]), "--convert", r["convert"], "--json"]
        print("…", r["name"], flush=True)
        p = subprocess.run(cmd, capture_output=True, text=True)
        if p.returncode != 0:
            sys.exit(f"{' '.join(cmd)} failed:\n{p.stderr}")
        out[r["name"]] = json.loads(p.stdout.strip().splitlines()[-1])
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n")
    table(out, None)
    print(f"\nwrote {args.out}")


def growth(res, step):
    a = res["book"]["steps"].get(step)
    b = res["ten books"]["steps"].get(step)
    if a is None or b is None:
        return None
    return b / max(a, 0.005)


def table(new, base):
    steps = list(new["book"]["steps"])
    steps += [s for s in new["ten books"]["steps"] if s not in steps]
    print(f"\n{'step':<36}{'book':>9}{'ten books':>11}{'growth':>8}" + (f"{'baseline':>11}{'growth':>8}" if base else ""))
    for s in steps:
        a = new["book"]["steps"].get(s)
        b = new["ten books"]["steps"].get(s)
        g = growth(new, s)
        line = f"{s:<36}{fmt(a):>9}{fmt(b):>11}{(f'{g:.1f}×' if g else ''):>8}"
        if base:
            bb = base["ten books"]["steps"].get(s)
            bg = growth(base, s)
            line += f"{fmt(bb):>11}{(f'{bg:.1f}×' if bg else ''):>8}"
        print(line)
    mem = new["ten books"].get("memory_mb") or {}
    if mem:
        base_mem = (base or {}).get("ten books", {}).get("memory_mb") or {}
        print(f"\n{'memory a step allocates (MB)':<36}{'book':>9}{'ten books':>11}" + (f"{'baseline':>11}" if base else ""))
        for s, b in mem.items():
            a = (new["book"].get("memory_mb") or {}).get(s)
            line = f"{s:<36}{fmt_mb(a):>9}{fmt_mb(b):>11}"
            if base:
                line += f"{fmt_mb(base_mem.get(s)):>11}"
            print(line)
    for name in ("book", "ten books"):
        mb = new[name].get("peak_mb")
        if mb:
            print(f"peak memory ({name}): {mb:.0f} MB" + (f" (baseline {base[name]['peak_mb']:.0f} MB)" if base and base[name].get("peak_mb") else ""))


def fmt(v):
    return "" if v is None else f"{v:.3f}"


def fmt_mb(v):
    return "" if v is None else f"{v:.0f}"


def compare(args):
    new = json.loads(Path(args.new).read_text())
    base = json.loads(Path(args.base).read_text())
    table(new, base)
    failed, slower = [], []
    for s, b in new["ten books"]["steps"].items():
        g, bg = growth(new, s), growth(base, s)
        if g is None or bg is None or b < FLOOR:
            continue
        if g > bg * GROWTH_TOLERANCE:
            failed.append(f"{s}: {g:.1f}× from the book to ten books (baseline {bg:.1f}×)")
        bb = base["ten books"]["steps"].get(s)
        if bb and b > bb * SLOWER:
            slower.append(f"{s}: {b:.2f} s (baseline {bb:.2f} s)")
    base_mem = base["ten books"].get("memory_mb") or {}
    for s, mb in (new["ten books"].get("memory_mb") or {}).items():
        bm = base_mem.get(s)
        if bm is not None and mb > bm * MEMORY_TOLERANCE + MEMORY_SLACK:
            failed.append(f"{s}: needs {mb:.0f} MB on the ten books (baseline {bm:.0f} MB)")
    if slower:
        print("\nSlower than the baseline (other machines differ, so this is not a failure):")
        for s in slower:
            print("  " + s)
    if failed:
        print("\nGrows faster with the length of the document, or needs more memory, than in the baseline:")
        for f in failed:
            print("  " + f)
        sys.exit(1)
    print("\nNo step grows faster with the document's length, or needs more memory, than in the baseline.")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="command", required=True)
    r = sub.add_parser("run")
    r.add_argument("--bench", default=str(ROOT / "target" / "release" / "examples" / "bench"))
    r.add_argument("--file", default=str(BOOK))
    r.add_argument("--out", default=str(REPORT))
    c = sub.add_parser("compare")
    c.add_argument("new")
    c.add_argument("base")
    args = ap.parse_args()
    {"run": run, "compare": compare}[args.command](args)


if __name__ == "__main__":
    main()
