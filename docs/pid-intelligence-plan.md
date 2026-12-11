# P&ID data extraction in heavyPDF: verdict and plan

Date: 11 Dec 2026. Read against heavyPDF's `docs/ROADMAP.md` and
`docs/WEEKLY_PLAN.md` (both as of 6 Dec 2026), the code of `pdfeditor2` at
`cf2bfcd` (6 Dec 2026), and the P&ID master spec. Scope as you set it: **data
extraction** (tags, line numbers, sheet ids, search, lists to Excel, revision
comparison, tag-linked markups). Off-page connector navigation, the part of
Smart P&ID you dropped, is left out.

## 1. Verdict

**Start now, as a second Claude Code track, but only in new crates and one new
engine module, with no UI.** heavyPDF's UI work (QT-3 to QT-8) and the P&ID
engine work touch different files, so the two can run in parallel and merge
into `main` in small pieces as they go. The P&ID UI joins when the shell and
panels exist: its first screen comes with SEARCH-1 (Apr–May 2027).

The base that serves both tracks is four shared pieces, built once:

1. **Full page content extraction** in the engine: all text with character
   boxes, angle and size, and vector shapes with points. SEARCH-1, PDF→Excel
   (ruling lines), measurement snapping and P&ID all need it.
2. **A background lane on the PDFium worker**, with low priority and
   cancellation, so indexing never slows the viewer. SEARCH-1's large-file
   indexing, thumbnails and P&ID all need it.
3. **A derived-data store on disk**, keyed by file identity: rebuildable
   indexes that are never written into the PDF. SEARCH-1, the cross-file
   index and P&ID all need it.
4. **An Excel writer** with tag-safe cells. REVIEW-3, XLS-1 to XLS-3 and P&ID
   lists all need it.

Built in this order, the P&ID engine can be checked on real drawings with a
command-line tool around **March 2027**. A tag search panel can come with
SEARCH-1 in **April–May 2027**, and Excel lists could be part of **Pro at
launch (Mar 2028)** instead of waiting for Phase 3.

**The cost: Claude usage, not code.** Your roadmap names usage limits as the
binding constraint, and two sessions use about twice as much. Either take
option 3 of the January checkpoint decision (a higher plan), or run the P&ID
track at half pace (one target every two weeks). At half pace the dates above
slip by about two months. Everything else in this plan stays valid.

## 2. What the roadmap and weekly plan are missing

Items 1–5 are essential; 6–11 are needed before the related features ship.

| # | Missing | Why P&ID needs it | Also serves |
|---|---|---|---|
| 1 | **A decision-log entry**: P&ID *data extraction* returns as a heavyPDF feature (Free: tag search; Pro: lists, comparison, markups); connector navigation stays dropped; how it relates to the P&ID authoring app | The roadmap says Smart P&ID was dropped and no P&ID panels are allowed in the shell (2026-11-15, 2026-12-05); nothing can be scheduled against that | — |
| 2 | **Unbounded page content extraction.** `pe_inspect_page` stops at 2,048 objects, 16,384 characters and 8 MiB, and gives no path points | A dense P&ID sheet passes those limits; bubbles and title-block borders are shapes | SEARCH-1, XLS-1 (ruling lines), MEASURE-3 (snapping) |
| 3 | **PDFium path functions in the product engine**: `FPDFPath_CountSegments`, `FPDFPath_GetPathSegment`, `FPDFPathSegment_GetPoint`, `FPDFPathSegment_GetType`, `FPDFPathSegment_GetClose`, `FPDFPath_GetDrawMode`, `FPDFPageObj_GetStrokeWidth` | CLAUDE.md keeps the product to a fixed list of 47 PDFium functions and allows extras in test tools only | MEASURE-3, XLS-1 |
| 4 | **A low-priority, cancellable lane on the PDFium worker** | Indexing hundreds of sheets must never slow the viewer. Today the engine renders on one worker that can neither preempt nor cancel (roadmap section 6, item 5) | SEARCH-1 large-file indexing, thumbnails (QT-4b), the progressive-render follow-up |
| 5 | **A rule for private drawings.** CLAUDE.md says never read, extract or log page text of private documents | P&ID acceptance runs on real drawings *are* text extraction. Proposed rule: extraction in memory is allowed; reports carry counts, timings and hashes only; tag text appears only for synthetic, public or explicitly permitted drawings | SEARCH-1 testing on private files |
| 6 | **A P&ID test set** in roadmap section 7 (currently struck out with Smart P&ID): 2–3 drawing sets of profile #1 with hand-checked tag, line and sheet lists, and expected Excel lists | "Done" needs a reference set (principle 4) | — |
| 7 | **The derived-data store** (versioned, keyed by `pe_source_identity` plus the structural revision; `pdfdocument` already notes that persisted identities need a versioned storage contract) | Index built once per file, reused, rebuilt when the file changes | SEARCH-1, cross-file index (Phase 3), thumbnails if wanted |
| 8 | **The Excel writer pulled forward** from Phase 2 (REVIEW-3, "permissive xlsx writer") | Lists to Excel is P&ID's main deliverable | REVIEW-3, XLS-1 to XLS-3 |
| 9 | **The drawing comparison proposal scheduled** (`PROPOSAL-drawing-compare.md`, unranked) | Revision comparison is P&ID phase 3 | SIGN-0 (c) shares the comparison code |
| 10 | **A gate scenario "viewing while indexing"** in the milestone gate runs | Proves item 4 works and the viewer stays smooth | SEARCH-1 large-file |
| 11 | **Interview questions** beyond "would a tag list help?": instrument / line / valve lists from drawings to Excel; checking two revisions for changed tags; which CAD tools exported their P&IDs (real text or SHX strokes) | Decides what is Free vs Pro, and how much SHX handling is needed | Pricing |

## 3. New dependencies

Each needs your OK under "no new third-party dependency without asking". All are
permissive, which principle 5 requires.

| Dependency | Licence | For | When | Alternative |
|---|---|---|---|---|
| `regex` | MIT / Apache-2.0 | Tag and line-number patterns in profiles | P&ID engine (Jan 2027) | None sensible |
| `serde` + `toml` | MIT / Apache-2.0 | Vendor profile files | P&ID engine (Jan 2027) | A small hand-written key=value format (less clear for regex rules) |
| `rust_xlsxwriter` | MIT / Apache-2.0 (pulls in `zip`, MIT) | Excel lists; later REVIEW-3 and XLS | Mar 2027 | Port the own small writer from the textedit repository (needs `zip`) |
| `rusqlite` (bundled SQLite) | MIT; SQLite public domain | The project / cross-file index | Phase 3, not now | Keep per-file indexes in the store until then |
| PDFium path functions (item 3 above) | PDFium's own | Shapes | Feb 2027 | None; bubbles fall back to text position only |
| PDFium annotation-text functions (`FPDFPage_GetAnnotCount`, `FPDFPage_GetAnnot`, `FPDFAnnot_GetSubtype`, `FPDFAnnot_GetStringValue`, `FPDFPage_CloseAnnot`) | PDFium's own | Reading AutoCAD's "SHX text" comments where the drawing text is strokes | Only if the samples need it | Ask for exports with TrueType fonts |

Not needed: an OCR engine (scanned P&IDs stay out of scope), a fuzzy-matching
crate (a few lines of code), a thread pool (one PDFium owner, as now).

## 4. The shared base and who owns what

```
src/
  pdfengine/            the only PDFium owner (as now)
    extraction.rs       NEW (P&ID track): full page content, C ABI + Rust API
    ffi.rs              + path functions (append only)
  pagecontent/          NEW crate, portable (no PDFium, no Qt, no I/O), like pdfdocument:
                        Glyph/Word/TextLine with box, angle, size; Shape with points;
                        word and line grouping. Used by SEARCH-1 and P&ID alike
  indexstore/           NEW crate: versioned on-disk store of derived data, keyed by
                        file identity + structural revision
  pidintel/             NEW crate (Pro module, outside the engine): profile, tags, line
                        numbers, bubbles, title block, sheet set, lists, comparison
tools/pidcheck/         NEW command-line tool: runs a profile over a folder of drawings,
                        prints counts, unmatched candidates, time per page; exports lists
app/                    Qt UI (heavyPDF track); P&ID panels join here later
profiles/               vendor profile TOML files
```

**File ownership while both sessions run:**

- **heavyPDF track:** `app/`, `src/PdfGraphics/`, `native/`, and the viewer side of
  `pdfengine` (tiles, previews, pages, runtime, rotation), including the
  background lane (item 4). It is a scheduling change inside the runtime and
  belongs with the progressive-render follow-up.
- **P&ID track:** `src/pagecontent/`, `src/indexstore/`, `src/pidintel/`,
  `tools/pidcheck/`, `profiles/`, `pdfengine/src/extraction.rs`.
- **Shared, append-only:**
  - workspace `Cargo.toml` members and `Cargo.lock`;
  - `pdfengine/src/lib.rs` (`mod` lines), `ffi.rs` (new imports) and
    `include/pdfengine.h` (new functions);
  - the docs.

  The P&ID track rebases on `main` before each PR.
- **Verification tier:** the P&ID track's PRs never change what Save writes, so
  they are Tier 1 (build, `cargo test`, smokes), plus the private-drawing rule
  (item 5). Markups, which write annotations, are Tier 3, like ANNOT.
- **Merging:** small PRs into `main` as each step is done, not one big merge
  at the end. The new crates sit unused by the app until the UI steps wire
  them in, so they cannot affect the viewer or Save. A long-lived branch would
  collect conflicts in `Cargo.lock`, `ffi.rs` and the header.

## 5. Suggested order

Dates assume both tracks at one target a week; at half pace the P&ID dates
move by about two months. Weeks refer to WEEKLY_PLAN.

### Before any P&ID code (Sudip, no agent time, Dec 2026)

- **S1.** Decision-log entry (item 1) and the private-drawing rule (item 5).
- **S2.** Pick profile #1. Collect 2–3 sheet sets with hand-checked tag, line
  and sheet lists (item 6), and note which CAD tool exported them.
- **S3.** OK the dependencies in section 3 (`regex`, `serde` + `toml` now; the
  Excel writer by March).

### P&ID track (second session)

| Step | Target | Done when | Unblocks |
|---|---|---|---|
| **P1** (Jan 2027) | `pagecontent` crate + `extraction.rs`: all characters with box, origin, angle, font size, render mode; words and lines grouped by angle and distance; no object or character limit; per-page time and memory reported | Fixtures plus Sudip's heaviest sheet extract completely; counts and timing reported (no text, per item 5) | Everything below; SEARCH-1 |
| **P2** (Feb 2027) | Shapes: path functions added; lines, rectangles, circles and polylines with points and stroke width | Circles of bubbles and title-block frames found on the samples | Bubbles; XLS-1; MEASURE-3 |
| **P3** (Feb 2027) | `indexstore`: versioned store keyed by `pe_source_identity` + structural revision; rebuild on change | Reopening a file reuses its index; changing it rebuilds | SEARCH-1 large-file; P&ID index |
| **P4** (Feb–Mar 2027) | `pidintel` phase 1 engine: profile #1 (TOML), tags, line numbers, bubbles (text plus circles), sheet id and revision from the title block, inverted index; `pidcheck` report | **Spec phase 1 acceptance on the CLI:** all known sample tags found, sheet ids and revisions right, time per page reported | P&ID search UI |
| **P5** (Mar 2027) | Lists to Excel (spec phase 2) in `pidcheck`: instrument, valve, line and equipment lists, deduplicated with every occurrence; tag-safe cells | You compare with your known lists and report missing or wrong rows | Pro lists; REVIEW-3 and XLS reuse the writer |
| **P6** (Apr 2027) | Revision comparison, text level (spec phase 3, first half): sheets matched by sheet id; tags, line numbers and text added, removed or changed | Checked on two revisions with known changes | Comparison UI; drawing-compare proposal |
| **P7** (with SEARCH-1, Apr–May 2027) | **First merge point with the UI:** the tag search panel on top of SEARCH-1's panel: separator-blind, bubble halves joined, jump to the place zoomed in and highlighted | Search finds every known occurrence on the samples in the app | Free tag search in the beta |
| **P8** (Phase 1, H2 2027) | Lists and comparison in the app (Qt table views, already proven in QT-TEST); changed regions drawn as an overlay (geometry half of spec phase 3) | Your hand check on real sets | Pro lists |
| **P9** (Phase 2, early 2028) | Tag-linked markups (spec phase 4) on ANNOT-2 to ANNOT-4 and REVIEW-1 to REVIEW-3: markups attached to tags, re-attached after a new revision, exported with the comment register | Markups survive a new revision where the tag still exists | Pro at launch |
| Later | Project / cross-file registry (spec section 10) with `rusqlite`, starting with P&IDs plus one instrument list; mismatch reports | — | Phase 3 cross-file index |

Off-page connectors are not on this list. If you want them back later, they
build on P2 (shapes) and P4 (sheet ids) and need no change to the base.

### heavyPDF track (first session): unchanged, with four small changes

1. **QT-3 to QT-5, VIEWMODE-1a:** no change. The rail is already "extensible",
   which P7 needs.
2. **Background lane (item 4):** schedule it as a small task before SEARCH-1
   large-file (week 27, 3 May 2027), ideally as part of the progressive-render
   follow-up, which needs the same preempt/cancel work.
3. **SEARCH-1 (weeks 25 and 27):** build on P1's extraction and P3's store
   instead of new code; this should make SEARCH-1 shorter, not longer. TAG-SEARCH
   becomes P7.
4. **XLS-1 (Phase 2):** ruling lines come from P2's shapes and the writer from
   P5, so XLS-1 to XLS-3 shrink as well.

## 6. Moving this repository's code over

The textedit repository (`sudips5226/textedit`) has working versions of several
pieces:
- glyph extraction with rotated text;
- word and line grouping;
- table detection;
- an `.xlsx` writer;
- PDF comparison;
- an on-demand PDF reader.

They are a **reference to port, not a dependency**. textedit reaches PDFium
through `pdfium-render` with a different PDFium build (7350). heavyPDF owns
its PDFium build (156.0.8066.0) behind its own fixed function list, and saves
only through qpdf with the preservation audit.

Algorithms port as they are; PDFium calls are rewritten against `ffi.rs`. The
text editor itself is a separate decision: it would have to save through
heavyPDF's qpdf pipeline and pass Tier 3, and it is not needed by any P&ID
step above.

## 7. Risks

- **SHX text.** If the samples carry their text as strokes, P1 finds little.
  This is the first thing P1 reports. Fallbacks, in order:
  - AutoCAD's "SHX text" comments (annotation functions in section 3);
  - TrueType exports from the drawing office;
  - OCR, which stays out of scope.
- **Heavy sheets.** Loading a page with 100k+ paths costs the same whatever is
  read; shape reading adds one call per segment. P1 and P2 report time per
  page on your heaviest sheet before anything depends on it.
- **Vendor specifics.** Everything vendor-specific lives in the profile, never
  in `pidintel`'s code, so the second vendor changes a TOML file and, at most,
  the profile format.
- **Quota.** Two sessions use roughly double the usage (section 1). If the
  limit bites, the P&ID track pauses and the heavyPDF track keeps its dates;
  the base pieces already merged stay useful to SEARCH-1 and XLS.
