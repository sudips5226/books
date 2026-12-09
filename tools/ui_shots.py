#!/usr/bin/env python3
"""Screenshot tests for the desktop app.

    python3 tools/ui_shots.py check  --bin target/release/pdf2word-gui
    python3 tools/ui_shots.py update --bin target/release/pdf2word-gui

Each scene opens a fixture in the app (off screen, with the app's demo hooks
PDF2WORD_EDIT_DEMO and PDF2WORD_SCREENSHOT), lets the demo run and saves the
window. `check` compares the pictures with crates/gui/tests/screenshots and
fails when one differs in more than a few pixels; the differences are saved
next to the new pictures (in --out) with the changed pixels in red.
`update` writes the new pictures as the references.

To be the same on every machine the app only sees a fixed set of fonts (the
same folders as the edit trials, for the window through fontconfig and for
the pages through PDF2WORD_FONT_DIRS), a fixed date (SOURCE_DATE_EPOCH) and
an empty home folder in a fixed place, so the paths it shows are the same. The references were made
on Ubuntu 24.04 with Qt 6.4 and those font packages, as in CI.
"""

import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image, ImageChops

ROOT = Path(__file__).resolve().parent.parent
REFS = ROOT / "crates/gui/tests/screenshots"
FIXTURES = ROOT / "crates/core/tests/fixtures"
sys.path.insert(0, str(Path(__file__).resolve().parent))
from eval import TRIAL_FONT_DIRS  # noqa: E402

# Where the app runs: a fixed place, so the paths in the window are the same.
WORK = Path("/tmp/pdf2word-ui")

# name, fixture, demo (PDF2WORD_EDIT_DEMO, or "convert" to convert the file
# with PDF2WORD_AUTOCONVERT, "convert:epub" to convert it to that format),
# what it shows
SCENES = [
    ("start", "report.pdf", "", "a PDF opened, with the conversion settings"),
    ("equations", "aligned.pdf", "structure", "the detected structure of a LaTeX page: equations labelled with the matrix, case distinction and aligned lines they become in Word"),
    ("annotations", "markup.pdf", "structure", "review marks read for Word: the free-text note found as a text box, the highlight's note as a comment"),
    ("convert-fonts", "math.pdf", "convert", "a LaTeX paper converted: its Type 1 fonts (CMR10, CMBX12, …) rebuilt as TrueType and embedded, as the queue says"),
    ("convert-book", "book.pdf", "convert", "a small book converted: its running heads become header fields that follow the chapter and section headings, as the queue says"),
    ("convert-epub", "report.pdf", "convert:epub", "a report converted to an e-book: the format chosen in the Output box, the layout choice set aside for Word"),
    ("jobs", "report.pdf", "jobs", "the jobs list: the opened file's folder watched, and its PDF converted as soon as it stopped changing"),
    ("rtl-lists", "rtl-lists.pdf", "structure", "Hebrew and Arabic lists found as Word lists: numbers, bullets, Hebrew and Arabic letters, a nested level"),
    ("vertical", "vertical.pdf", "vertical:\u3000春になると、川沿いの桜が一斉に咲き始める。花びらは水面に浮かび、ゆっくりと下流へ流れていく。町の人々は、この景色を毎年楽しみにしている。",
     "a paragraph of vertical writing edited: typed beside it, the page shows the new columns right to left"),
    ("edit-text", "report.pdf", "text", "a line replaced and the text editor open on another"),
    ("find", "report.pdf", "find:Revenue", "find and replace with its matches marked"),
    ("find-stopped", "book.pdf", "findstop:3:kept", "a search through a book stopped after three pages: the matches found so far stay listed, ready to replace"),
    ("flow", "report.pdf", "flow:This paragraph has grown by several lines, so the text below it moves down: it goes around the table, which stays where it is, and what no longer fits on the page goes on to the next one, as in a word processor.",
     "a paragraph made longer with Flow on: the text below moves around the table and on to the next page"),
    ("comment", "report.pdf", "comment:Check these figures", "comments: a note, marked text and the list"),
    ("marks", "report.pdf", "marks:DRAFT", "header, footer and watermark"),
    ("shape", "report.pdf", "shape:", "a shape drawn and selected"),
    ("access", "report.pdf", "access", "the accessibility panel after Add tags"),
    ("pdfua", "report.pdf", "pdfua", "tagged, pictures described and Make PDF/UA: the file passes the PDF/UA-1 checks and is marked"),
    ("fields", "report.pdf", "fields", "form fields placed under the table (text, drop-down, check box, signature place), the popup of a list box open"),
    ("shrink", "report.pdf", "shrink", "the file made smaller (medium), the dialog showing by how much"),
    ("sign", "report.pdf", "sign:{fixtures}/signer-rsa.p12", "signed with a certificate: the signature shown on the page and checked in the panel"),
    ("compare", "report.pdf", "compare:{old}", "comparing with an older version"),
    ("searchable", "scanned.pdf", "searchable:Revenue", "a scan made searchable, with a word found in it"),
    ("scan-edit", "scanned.pdf", "scanedit:Operating costs=>• Operating costs fell thanks to the merger of data centres.",
     "a line of a scan rewritten in the picture, with the editor open on it"),
    ("scan-styles", "scanned.pdf", "scanedit:Text can be=>/bold,/heavy,/italic,/slanted,/red,/green,",
     "words of a scan replaced: each keeps the bold, italic or colour of the word it replaces"),
    ("scan-signed", "signed.pdf", "scanedit:Thank you=>/28 February/1 March",
     "a signed letter's line edited: the signature, the note and the stamp stay pictures, with no line to edit"),
]

# A pixel counts as changed when a channel differs by more than this, and a
# scene fails when more than this share of its pixels changed (a text
# cursor caught mid-blink is well under it).
PIXEL_TOLERANCE = 40
SHARE_TOLERANCE = 0.002


def fontconfig(work):
    """A fontconfig setup of its own (none of the system's rules, which
    differ between machines): the fixed font folders, plain greyscale
    antialiasing without hinting, and DejaVu for the generic families."""
    conf = work / "fonts.conf"
    dirs = "\n".join(f"  <dir>{d}</dir>" for d in TRIAL_FONT_DIRS)
    aliases = "\n".join(f"""  <alias binding="same"><family>{generic}</family><prefer><family>{family}</family></prefer></alias>"""
                        for generic, family in (("sans-serif", "DejaVu Sans"), ("Sans Serif", "DejaVu Sans"), ("sans", "DejaVu Sans"),
                                                         ("serif", "DejaVu Serif"), ("monospace", "DejaVu Sans Mono")))
    conf.write_text(f"""<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
{dirs}
  <cachedir>{work / "fc-cache"}</cachedir>
  <match target="pattern">
    <test qual="all" name="family" compare="not_eq"><string>sans-serif</string></test>
    <test qual="all" name="family" compare="not_eq"><string>serif</string></test>
    <test qual="all" name="family" compare="not_eq"><string>monospace</string></test>
    <edit name="family" mode="append_last"><string>sans-serif</string></edit>
  </match>
{aliases}
  <match target="font">
    <edit name="antialias" mode="assign"><bool>true</bool></edit>
    <edit name="hinting" mode="assign"><bool>false</bool></edit>
    <edit name="hintstyle" mode="assign"><const>hintnone</const></edit>
    <edit name="autohint" mode="assign"><bool>false</bool></edit>
    <edit name="rgba" mode="assign"><const>none</const></edit>
    <edit name="lcdfilter" mode="assign"><const>lcdnone</const></edit>
    <edit name="embeddedbitmap" mode="assign"><bool>false</bool></edit>
  </match>
</fontconfig>
""")
    return conf


def environment(work, pdfium):
    home = work / "home"
    env = {k: v for k, v in os.environ.items() if not k.startswith(("XDG_", "QT_", "PDF2WORD_"))}
    env.update({
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_DATA_HOME": str(home / ".local/share"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "XDG_RUNTIME_DIR": str(work / "run"),
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
        "TZ": "UTC",
        # The author of new comments.
        "USER": "Tester",
        "USERNAME": "Tester",
        "LOGNAME": "Tester",
        # The dates the app writes and shows (comments, headers).
        "SOURCE_DATE_EPOCH": "1767225600",  # 2026-01-01 00:00 UTC
        "QT_QPA_PLATFORM": "offscreen",
        "QT_SCALE_FACTOR": "1",
        "FONTCONFIG_FILE": str(fontconfig(work)),
        "PDF2WORD_FONT_DIRS": os.pathsep.join(TRIAL_FONT_DIRS),
        "PDFIUM_DYNAMIC_LIB_PATH": str(pdfium),
    })
    return env


def older_version(cli, env, work):
    """A copy of report.pdf with a few words changed, for the compare scene."""
    old = work / "files" / "report-older.pdf"
    subprocess.run([str(cli), str(FIXTURES / "report.pdf"), "-q", "--replace", "Revenue=Income", "--replace",
                    "Executive=Short", "-o", str(old)], env=env, check=True, capture_output=True)
    return old


def shoot(app, cli, pdfium, out):
    """Runs every scene and returns {name: picture path}."""
    shutil.rmtree(WORK, ignore_errors=True)
    for d in ("home/.config", "home/.local/share", "home/.cache", "run", "files", "fc-cache"):
        (WORK / d).mkdir(parents=True, exist_ok=True)
    os.chmod(WORK / "run", 0o700)
    env = environment(WORK, pdfium)
    old = older_version(cli, env, WORK)
    out.mkdir(parents=True, exist_ok=True)
    shots = {}
    for name, fixture, demo, _ in SCENES:
        # Each scene starts from an empty home, so nothing carries over.
        shutil.rmtree(WORK / "home", ignore_errors=True)
        for d in ("home/.config", "home/.local/share", "home/.cache"):
            (WORK / d).mkdir(parents=True, exist_ok=True)
        pdf = WORK / "files" / f"{name}.pdf"
        shutil.copy(FIXTURES / fixture, pdf)
        shot = out / f"{name}.png"
        shot.unlink(missing_ok=True)
        e = dict(env, PDF2WORD_SCREENSHOT=str(shot), PDF2WORD_EDIT_DEMO=demo.replace("{old}", str(old)).replace("{fixtures}", str(FIXTURES)))
        if demo == "convert" or demo.startswith("convert:"):
            # Not an edit demo: the file is converted (to the format named), then the window saved.
            e.update(PDF2WORD_EDIT_DEMO="", PDF2WORD_AUTOCONVERT=demo.partition(":")[2] or "1")
        t0 = time.time()
        p = subprocess.run([str(app), str(pdf)], env=e, capture_output=True, text=True, timeout=120)
        if not shot.exists():
            sys.exit(f"{name}: no screenshot (exit {p.returncode})\n{p.stderr[-2000:]}")
        errors = [l for l in p.stderr.splitlines() if "qml" in l.lower() and ("error" in l.lower() or "warning" in l.lower())]
        for l in errors:
            print(f"  {name}: {l}")
        print(f"{name:12} {time.time() - t0:5.1f}s")
        shots[name] = shot
    return shots


def compare(new, ref, diff_path):
    """The share of pixels that changed; saves a picture of them if any did."""
    a, b = Image.open(new).convert("RGB"), Image.open(ref).convert("RGB")
    if a.size != b.size:
        return 1.0
    d = ImageChops.difference(a, b).convert("L").point(lambda v: 255 if v > PIXEL_TOLERANCE // 3 else 0)
    # convert("L") averages the channels; a change of PIXEL_TOLERANCE in one
    # channel is about a third of that in the average.
    changed = d.histogram()[255]
    share = changed / (a.size[0] * a.size[1])
    if changed and share > SHARE_TOLERANCE:
        # Where: the box round the changes and a coarse map (8 x 6 cells,
        # a digit 1-9 for the share of each cell that changed), for logs
        # where the pictures cannot be seen.
        print(f"    changes in {d.getbbox()}")
        cw, ch = a.size[0] // 8, a.size[1] // 6
        for row in range(6):
            cells = ""
            for col in range(8):
                n = d.crop((col * cw, row * ch, (col + 1) * cw, (row + 1) * ch)).histogram()[255]
                cells += "." if n == 0 else str(min(9, 1 + 9 * n // (cw * ch // 10 + 1)))
            print("    " + cells)
    if changed:
        grey = b.convert("L").convert("RGB").point(lambda v: 128 + v // 2)
        red = Image.new("RGB", a.size, (230, 30, 30))
        Image.composite(red, grey, d).save(diff_path)
    return share


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["check", "update"])
    ap.add_argument("--bin", default=str(ROOT / "target/release/pdf2word-gui"), help="the app")
    ap.add_argument("--cli", default=None, help="the command-line tool (default: next to the app)")
    ap.add_argument("--pdfium", default=os.environ.get("PDFIUM_DYNAMIC_LIB_PATH", str(ROOT / "pdfium")))
    ap.add_argument("--out", default=str(ROOT / "eval/report/ui"), help="where the new pictures go")
    args = ap.parse_args()
    app = Path(args.bin).resolve()
    cli = Path(args.cli).resolve() if args.cli else app.with_name("pdf2word")
    shots = shoot(app, cli, Path(args.pdfium).resolve(), Path(args.out))
    if args.command == "update":
        REFS.mkdir(parents=True, exist_ok=True)
        for name, shot in shots.items():
            shutil.copy(shot, REFS / f"{name}.png")
        print(f"{len(shots)} references written to {REFS}")
        return
    failed = []
    for name, shot in shots.items():
        ref = REFS / f"{name}.png"
        if not ref.exists():
            failed.append(f"{name}: no reference (run update)")
            continue
        share = compare(shot, ref, shot.with_name(f"{name}-diff.png"))
        status = "ok" if share <= SHARE_TOLERANCE else "DIFFERS"
        print(f"{name:12} {share * 100:6.3f}% of pixels changed  {status}")
        if share > SHARE_TOLERANCE:
            failed.append(f"{name}: {share * 100:.2f}% of pixels changed (see {shot.with_name(name + '-diff.png')})")
    if failed:
        print("\n" + "\n".join(failed))
        sys.exit(1)
    print(f"all {len(shots)} scenes match")


if __name__ == "__main__":
    main()
