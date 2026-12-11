# Integration notes: P&ID intelligence on the existing app

The master spec (section 4.1) asks for this before any code. It answers the
discovery questions about the code as it is on `main` (860556a), lists what
the spec needs that the code lacks, and proposes where each new part goes
and in what order. Nothing here is built yet: the placement waits for the
developer's approval.

## 1. What the app is today

### 1.1 PDFium access and threading

* `pdfium-render` 0.9 with its `thread_safe` feature: every call into PDFium
  goes through one process-wide mutex inside the crate. The bindings are
  bound once per process (`pdf2word_core::load_pdfium`; later calls get the
  same bindings).
* There is **no PDFium owner thread or actor**. Each public core function
  takes a path (and password), opens the file with
  `load_pdf_from_file`, works, and drops it. The GUI runs each action on a
  new `std::thread` (`crates/gui/src/converter.rs`), so several threads call
  PDFium at once, serialised call by call by the mutex.
* Consequences: it is safe, but there is no priority (a background index
  and a visible-page render take turns call by call), no cancellation, and
  a document is reopened and its pages reloaded for each request. Long jobs
  (conversion, search over 1,000 pages) slow interactive work down.

### 1.2 Document model and caches

* No "open document" object: the core API is stateless functions over a
  path. State lives in a few caches:
  * `edit::lazy::Index` / `Partial` (M1): the cross-reference table of the
    file last opened, and objects read on demand with lopdf, checked by
    file length and time stamp.
  * A parsed-lopdf cache for page details, and the edit `Session`'s font
    cache.
* The GUI keeps its state in one `Converter` QObject (CXX-Qt), which holds the
  current file, page, selection and edit history.

### 1.3 Viewer

* A page is rendered whole to a PNG 1,200 px wide (`render_page_png`) and
  shown with a QML `Image` fitted to the window (`crates/gui/qml/Main.qml`,
  `preview`). There is **no zoom, pan or tiling**.
* Overlays are QML items placed over the painted image in page fractions
  (0..1, origin top left): detected structure, editable text boxes,
  comments, search hits, compare results. This mechanism suits highlights
  and markups as is.
* For P&IDs this is the main gap: an A1 sheet at 1,200 px puts a 2.5 mm tag
  at about 4 px high. Search results cannot be read or checked without
  zooming.

### 1.4 Text and geometry extraction (reusable)

Two pipelines, both on PDFium:

* **Conversion** (`extract::extract_page` → `model::RawPage`): every glyph
  with its box, baseline, style and link. Rotated glyphs are kept apart with
  their angle (CAD text is often vertical). Also lines (`Rule`), filled boxes,
  pictures, and the path commands of vector figures (`PathCmd`: move, line,
  curve, close).
* **Editing** (`edit::page_text` → `PageText`): editable runs (`TextItem`:
  text, box, font, size, the page objects behind it), paragraphs, shapes
  (`ShapeItem`: box, colours, line width, but **no points**), pictures, and
  tables with cells (`edit::tables::find_tables`).
* **Search** (`edit::find_text_with`): literal or regular-expression search
  over all pages with capture groups, by text style too.
* **Outlined letters** (`edit::outlined_text`): text drawn as vector outlines
  recognised with Tesseract. This is relevant to AutoCAD exports with SHX
  fonts (see 3.3).

### 1.5 Annotations, comparison, Excel

* Real PDF annotations, written with lopdf: notes, highlights, underlines,
  strike-outs with replies and review states (`edit::comments`), free text
  and shapes (`edit::annots`), links. They show in every viewer.
* `edit::compare_pdfs`: words added, removed or changed per page with their
  boxes, pages added or removed, changed regions of pictures and drawings,
  written into a copy as comments. Phase 3 can build on it.
* Tables to Excel: `export::xlsx` (its own writer, no extra dependency), fed
  by the conversion layouts. `rust_xlsxwriter` is not used.

### 1.6 Structure and conventions

* Crates: `core` (`pdf2word-core`, everything), `cli` (`pdf2word`), `gui`
  (CXX-Qt + one large `Main.qml`).
* Errors with `anyhow`; documented public items; tests in
  `crates/core/tests` on fixtures in `tests/fixtures`. Harnesses: conversion,
  edit and scan quality (`tools/eval.py`), speed and memory
  (`tools/bench.py`). App screenshot tests. CI on Linux, macOS and Windows.
  Outputs are reproducible.
* No `serde`, `toml` or SQLite dependency yet; `regex` is present.

## 2. What the spec needs and what is possible

| Spec item | Today | Possible / effort |
|---|---|---|
| One PDFium owner, priorities, cancellation (4.2) | Mutex per call, no owner | Yes. Add an actor thread for new work (viewer tiles, indexing); move old functions over gradually. Medium. |
| Domain code without Qt or PDFium (4.3) | One core crate | Yes: a new `crates/pid` crate behind a `PageSource` trait, implemented in core over `extract`. Small. |
| Heavy-PDF viewer: zoom, pan, tiles (5) | Whole-page PNG | Yes, in QML with tiles rendered by the actor. Needed before the P&ID UI is usable. Medium to large. |
| Text with boxes and rotation | Yes (`extract`, glyph level) | Reuse; group glyphs into words by angle. Small. |
| Shapes with points (connectors, phase 5) | Path commands in `extract`; `ShapeItem` has none | Add points to what `PageSource` returns. Small. |
| Tag and line-number search (phase 1) | Regex search exists | Yes: profile patterns over the page index, inverted index. Medium. |
| Lists to Excel (phase 2) | xlsx writer for tables | Yes: generalise the writer to rows. Small. |
| Revision compare (phase 3) | `compare_pdfs` | Yes: match sheets by sheet id, then tag-level diff plus the existing region diff. Medium. |
| Tag-linked markups (phase 4) | PDF comments with replies and states | Yes: sidecar file keyed by file hash, optionally written as PDF comments. Medium. |
| Off-page connectors (phase 5) | Nothing | Yes, last, as the spec says. Large and vendor specific. |
| Project index, SQLite (10) | Nothing | Yes, later; `rusqlite` (MIT). |
| Vendor profiles in TOML (9.3) | Nothing | Yes; `serde` + `toml` (MIT/Apache). |
| Re-index after a text edit (8) | Edits append an update; the file's hash changes | Yes: re-index the edited page only. Small. |

Things the spec rules out that the app already has: high-fidelity PDF to
Word conversion and OCR. They stay as they are and are not extended for this
work.

## 3. Risks to settle with real drawings

1. **Instrument bubbles.** An ISA tag is often two lines inside a circle:
   letters on top (`PT`) and the loop number below (`101`). They are two
   separate texts in the PDF. The profile has to say how a bubble is read:
   two text lines stacked inside a circle of a given size range are joined.
   This needs the circle shapes, so the page index needs shapes from
   phase 1, not only from phase 5.
2. **Rotated and split text.** Line numbers run along vertical lines.
   CAD exporters often write each character as its own object or use odd
   spacing. Grouping at glyph level by angle and distance handles this, but
   only real sheets show the thresholds.
3. **SHX / outlined text.** AutoCAD writes SHX fonts as vector strokes: the
   PDF then has no text at all. Options, in order: (a) AutoCAD can add the
   SHX text as invisible PDF comments ("AutoCAD SHX Text"), which we can
   read (to be checked on samples); (b) the existing outlined-letter OCR,
   which is slow per sheet; (c) ask for exports with TrueType fonts. The
   spec's question "vector with real text or outlined text?" decides how
   much of this is needed.
4. **Heavy pages.** Loading a page with 100k+ paths is PDFium's cost
   whatever we ask of it. Reading text does not walk the paths; reading
   shapes through `pdfium-render` costs one FFI call per segment and can be
   slow. We measure on the developer's heaviest sheets before choosing, and
   read shapes only where a phase needs them (bubbles, connectors).
5. **Sheet identification.** The title-block region and patterns are style
   specific; file names may be a better source. This needs samples.

## 4. Proposed placement

```
crates/
  core/        existing; gains:
               pdf_actor.rs   the PDFium owner thread (requests over channels,
                              priority: visible tiles > interactive > background,
                              cancellation by request id, open-document cache)
               source.rs      PageSource for a PDF, over extract::extract_page
                              (words with box and angle, shapes with points)
  pid/         new; no Qt, no PDFium:
               model.rs       TextItem, Shape, PageIndex, Tag, LineNumber,
                              Connector, SheetInfo, DocumentSet
               profile.rs     TOML profile: tag and line patterns, kinds,
                              bubbles, title block, normalisation
               index.rs       page index, inverted index, disk cache keyed
                              by file hash
               lists.rs       instrument / valve / line / equipment lists
               compare.rs     revision comparison on two indexes
               markups.rs     sidecar markups (phase 4)
               connectors.rs  phase 5
  cli/         gains `pdf2word pid index|check|search|lists` for checking
               profiles and acceptance runs without the GUI
  gui/         viewer zoom and tiles; search panel; overlays reuse the
               existing fraction-based overlay items
profiles/      vendor profile TOML files
testdata/      real drawings and hand-checked expected results; not committed
               when confidential (path given by an environment variable)
```

`PageSource` as in the spec, with points on shapes and an angle on text:

```rust
pub trait PageSource {
    fn page_count(&self) -> usize;
    fn page_size(&self, page: usize) -> (f32, f32);
    fn text_items(&self, page: usize) -> Vec<TextItem>; // words: text, box, size, angle
    fn shapes(&self, page: usize) -> Vec<Shape>;        // lines, rects, circles, polylines
}
```

Coordinates in the domain crate: PDF points on the displayed page, origin
top left (what `extract` already produces after the page's rotation). The
GUI converts to fractions at the boundary, as overlays do today.

## 5. Proposed milestones

Each ends with tests, numbers on real drawings, and a stop for feedback.

1. **P0: samples and answers.** 2–3 representative sheet sets of the
   chosen vendor style and the answers in section 6. Nothing is tuned
   without them.
2. **P1: PDFium actor and viewer.** The owner thread with priorities and
   cancellation; zoom and pan with tiles rendered at the zoom level,
   low-resolution first. A benchmark on the heaviest sheets: time to first
   paint, to a sharp render, pan and zoom frame times, memory.
3. **P2: page index and profile (phase 1, engine).** `crates/pid`, profile
   #1, `PageSource` in core, tags (bubbles included), line numbers, sheet id
   and revision. `pdf2word pid check` reports matched and unmatched
   candidates per sheet and the time per page. Golden-file tests.
4. **P3: search panel (phase 1, UI).** Tag or line search over the open
   set, results list, jump to the place zoomed in and highlighted.
5. **P4: lists to Excel (phase 2).**
6. **P5: revision comparison (phase 3).**
7. **P6: tag-linked markups (phase 4).**
8. **P7: off-page connectors (phase 5).**
9. Then the project index (section 10), starting with P&IDs plus one
   instrument list.

P2 can start while P1 is in progress: the engine and the CLI check do not
need the new viewer.

## 6. Questions for the developer

From the spec (section 15), still open:

* Which vendor style is profile #1? Please send 2–3 representative sheet
  sets (redacted if needed), and say whether they may be committed or must
  stay outside the repository.
* The tag and line-number formats of that style, with examples, including
  how instrument bubbles are drawn.
* How sheets are identified: title-block position, file names, or both.
* Are the PDFs vector with real text, or is some text outlined (SHX)?
  Which CAD tool exported them?
* The largest sheet size and sheet count that must stay smooth.
* The first cross-document source (instrument list as Excel or PDF).
* Pricing and licensing, if it affects feature gating.

Specific to this codebase:

* Is a command-line report (`pdf2word pid check`) acceptable for checking
  P2 before the search panel exists?
* Windows is the main platform, as the last builds suggest? macOS is set
  aside for now.
