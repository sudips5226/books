# pdf2word — PDF to Word converter (Rust · PDFium · Qt · OCR)

Converts PDF documents to editable Word (`.docx`) files while keeping the
layout and formatting of the original, including scanned pages through OCR.
The same analysis also writes OpenDocument text (`.odt`), web pages
(`.html`), Markdown (`.md`), EPUB e-books and Excel workbooks of the
tables (`.xlsx`).

* **Rust** conversion engine (`pdf2word-core`), command-line tool (`pdf2word`)
  and a **Qt 6 / QML** desktop application (`pdf2word-gui`, built with [CXX-Qt](https://kdab.github.io/cxx-qt/)).
* **PDFium** (via [`pdfium-render`](https://crates.io/crates/pdfium-render)) parses and renders PDFs.
* **Tesseract** OCR for scanned pages, linked through its stable C API.
* A purpose-built WordprocessingML writer: no Office, LibreOffice or other runtime needed.
* **Text editing in the PDF itself**: change, restyle, move, delete or add
  text, rewrite whole paragraphs (they re-wrap), find and replace, edit
  Hebrew/Arabic and text drawn as vector outlines (recognised with OCR), then
  save the corrected PDF (or convert it to Word).

## What is preserved

| Area | Details |
|---|---|
| Characters | font family (PostScript names mapped to Word fonts), size, bold, italic, small caps, colour, underline, strike-through, highlight, super/subscripts with exact baseline shift, hyperlinks, ligatures expanded |
| Fonts | the PDF's own fonts are **embedded** into the DOCX when their licence allows: TrueType as it is (subset fonts get a rebuilt Unicode map), Type 1 and CFF (LaTeX, print) **rebuilt as TrueType** with the same outlines; otherwise each run gets **character spacing / scaling** so that it keeps its PDF width with the font Word substitutes (built-in metrics of Word's core fonts plus installed system fonts) |
| Paragraphs | left/centre/right/justified alignment, left/right indents, first-line and hanging indents, exact line pitch, original vertical spacing, tab stops (including right tabs for page numbers), hyphenation joined in flowing text, intentional line breaks (addresses, titles) kept |
| Styles | **paragraph styles** built from the document: Normal from the body text, Heading 1–6, Caption, Footnote Text, TOC 1–3 and recurring formats; runs only carry what differs from their style, so restyling the document in Word works |
| Structure | multi-column layouts (recursive XY-cut, reading order preserved); **Word lists** (bullets, numbers, letters, roman numerals, nested levels) instead of typed markers; **headers and footers** from repeated page tops/bottoms, with **PAGE/NUMPAGES fields**, a distinct first page, even/odd pages of two-sided layouts, roman-numbered front matter and chapter openings without header; **running heads** (the chapter or section title beside the page number) become **STYLEREF fields** that follow the headings, or else headers of their own page by page; **footnotes** whose markers appear in the text |
| Navigation | the **PDF outline** sets heading levels and bookmarks (Word's navigation pane mirrors it); **links inside the document** become hyperlinks to bookmarks; **tables of contents** become TOC paragraphs with dot leaders, links to the headings and a TOC field Word can update |
| Review & forms | sticky notes and commented markup become **Word comments** (author, date); highlight, underline, squiggly and strike-out annotations format the text they cover, in **their own colours** (highlights as shading, coloured and wavy underlines); **free-text notes become text boxes** with their font, colour, fill and border, editable in Word; callouts, ink, shapes and stamps are kept as transparent pictures over the page; **form fields** (text, check boxes, radio buttons, lists) become **content controls** with their values |
| Scripts | **right-to-left** Hebrew and Arabic (visual → logical order, mirrored brackets, Arabic presentation forms and lam-alef ligatures normalised, bidi paragraphs and tables, **Word lists** with numbers, bullets, Hebrew or Arabic letters and nested levels, indented from the right); **rotated text** and **vertical East Asian text** as positioned text boxes |
| Equations | maths fonts (TeX, Cambria Math, STIX …) become **native Word equations (OMML)**: fractions, radicals, sums/integrals with limits, super/subscripts, inline and display; **matrices** and **case distinctions** become Word matrices inside growing delimiters, and the lines of an **aligned block** (`align`) one equation with the lines lined up at their relation signs |
| Tables | ruled tables with merged cells (row/column spans), per-edge borders, cell shading; **booktabs tables** (horizontal rules only); whitespace-aligned tables (invoices, statements) with per-column alignment; a distinct first row repeats as **header row** on every page |
| Graphics | embedded raster images (PNG/JPEG); **simple vector charts and diagrams as editable shapes and text boxes** (with the picture as fallback), other figures rasterised with their labels; background images/watermarks behind text; pictures with text flowing beside them; text inside pictures becomes their **alternative text** |
| Pages | page size and orientation per page, margins derived from content, one section per page so pages stay aligned (or one continuous flow, see below) |
| Scans | Tesseract OCR with per-letter boxes and baselines, **several pages recognised in parallel**; scans are **straightened** (skew) and **turned upright** (sideways or upside-down pages); the OCR **language is detected** from the document; **bold** (stroke width), **italic** (slant) and **font class** (serif / sans / monospace → Times New Roman / Arial / Courier New) from the letter shapes; colour, bullet repair, **table rulings and underlines recovered from pixels**, pictures cropped from the scan; **signatures, handwriting and stamps stay pictures** (the scrawl OCR misreads as words is told from print and kept as it was scanned); PDFs that already carry an invisible OCR text layer reuse it; scanned PDFs can also be **made searchable** in place: an invisible text layer over the untouched scan, and **edited**: changed words are rewritten in the scanned picture, in the installed font that **looks most like the scan's** (measured from the letters' ink) |

Three layout modes:

* **Flow** (default): real, editable paragraphs on the PDF's pages; columns
  become borderless tables and text reflows naturally when edited.
* **Continuous** (`-m continuous`): one flowing document. Sections only start
  where the page size or the number of text columns changes, text columns
  become **Word columns**, and paragraphs and tables that the PDF broke
  across pages or columns are **joined** again (a repeated table header row is
  dropped and becomes a Word header row). Best for reusing the text.
* **Exact**: every text block is a frame (`w:framePr`) at its absolute page
  position, with pictures and tables anchored there too. This gives the highest
  visual fidelity and suits forms and complex layouts.

Other formats (chosen by the output's extension or with `-f/--format`) are
flowing text built from the same analysis; headers, footers and comments
are left out:

| Format | What it holds |
|---|---|
| OpenDocument text (`.odt`) | paragraph and heading styles, character formatting with each run's font, lists with their numbering (also Hebrew and Arabic letters, right to left), tables with merged cells, borders, shading and header rows, pictures, footnotes, links and bookmarks, equations as **formula objects** (MathML) that LibreOffice opens and edits; the page size and margins of the first page |
| Web page (`.html`) | one page with its pictures inside (`data:` URLs), headings with anchors, nested lists, tables (`colspan`/`rowspan`, header rows, shading), links, bold, italic, scripts, colours, equations as **MathML**, the notes at the end with links there and back, the document's language |
| Markdown (`.md`) | headings, nested lists, GitHub tables (HTML for tables with merged cells), links, emphasis, footnotes (`[^1]`), equations as LaTeX (`$…$`, `$$…$$`); the pictures go in a folder beside the file (`report_files/`) |
| E-book (`.epub`) | EPUB 3: a chapter at each top-level heading, a table of contents from the headings, the pictures as files, the notes on a page of their own, links between chapters kept |
| Excel workbook (`.xlsx`) | each data table on a sheet of its own (named by table and page), merged cells, a bold header row that stays in view, **numbers as numbers** (thousands separators, currency signs, percentages, negatives in brackets), column widths from the PDF; a document without tables makes no workbook |

## Architecture

```
            ┌──────────────┐   glyphs, fonts, colours, links,
 PDF ──────▶│  extract.rs  │── images, rules, filled boxes,         ┐
  PDFium    │  annots.rs   │   figures (raster + shapes), comments,  │
            └──────────────┘   form fields, annotation overlays      │
                │ scanned page?                                      │  RawPage
                ▼                                                    │
            ┌──────────────┐   straighten, words → pseudo-glyphs,    │
            │ scan.rs      │── rulings and figures from the bitmap   ┘
  Tesseract │ ocr.rs       │   (worker threads)
            └──────────────┘
                                         ┌──────────────┐    PageLayout     ┌──────────────┐
                                RawPage ▶│  layout.rs   │──────────────────▶│ structure.rs │
                                         └──────────────┘  paragraphs,      │ navigate.rs  │
                                 segments → XY-cut tree →  tables, lists,   └──────────────┘
                                 lines → paragraphs/tables pictures, rules   headers/footers, lists,
                                                                             footnotes, styles, outline,
                                                                             links, TOC, comments
                                                                                    │
                                                          reflow.rs (continuous) ───▶ docx.rs ──▶ .docx
                                                                                  └──▶ export/ ──▶ .odt .html .md .epub .xlsx
```

* `crates/core`: the library (`convert()`, `inspect()`, `render_page_png()`, `page_structure()`, progress events, cancellation;
  `edit::page_text()`, `edit::outlined_text()`, `edit::apply_edits()`, `edit::find_text()`, `edit::replace_matches()`,
  `edit::compact()` for editing PDFs).
  Modules: `extract` (PDFium), `annots` (outline, link targets, annotations, form fields),
  `ocr` and `scan` (Tesseract, straightening, language), `layout` (reconstruction, bidi, text boxes, tables),
  `structure` (headers/footers, lists, footnotes, styles), `navigate` (outline, links, TOC, comments, controls),
  `reflow` (continuous mode), `math` (equations → OMML), `metrics` (font widths, compensation),
  `embed` (font embedding), `truetype` (Type 1/CFF outlines rebuilt as TrueType), `docx` (writer),
  `export` (the ODT, HTML, Markdown, EPUB and XLSX writers), `batch` (watching a folder for
  finished PDFs), `edit` (PDF text editing)
* `crates/cli`: `pdf2word` command-line front-end
* `crates/gui`: Qt Quick application (`src/converter.rs` QObject bridge + `qml/Main.qml`)
* `tools/`: `fetch-pdfium.sh` (prebuilt PDFium download), `make_test_pdfs.py` and `math-fixture.tex`
  (sample documents), `eval.py` (quality harness), `bench.py` (speed and memory on large files, with `crates/core/examples/bench.rs`), `gen_metrics.py` (built-in font metrics), `make_icons.py` (application icon)
* `packaging/`: icons, Windows resource and Inno Setup script, macOS `Info.plist`, Linux `.desktop`

## Downloads

Every push builds ready-to-run packages in GitHub Actions (workflow
**Release builds**); tagged versions (`v*`) publish them as a GitHub release:

| Platform | Package |
|---|---|
| Windows x64 | `pdf2word-setup-<version>-x64.exe` installer (Start menu, optional desktop icon, *Open with* for PDFs) or the portable folder |
| macOS (Apple Silicon) | `pdf2word-<version>-macos-arm64.dmg` |
| macOS (Intel) | `pdf2word-<version>-macos-x86_64.dmg` |
| Linux x86_64 | `pdf2word-<version>-linux-x86_64.AppImage` |

All packages include PDFium, Tesseract and OCR data for English, German,
French, Spanish, Italian, Portuguese and Dutch.

**Signing.** The workflow signs the programs when the repository has these secrets:

* Windows: `WINDOWS_CERTIFICATE` (base64 of a code-signing `.pfx`) and
  `WINDOWS_CERTIFICATE_PASSWORD`; the programs and the installer are signed
  with `signtool` and timestamped.
* macOS: `MACOS_CERTIFICATE` (base64 of a *Developer ID Application* `.p12`),
  `MACOS_CERTIFICATE_PASSWORD` and `MACOS_SIGNING_IDENTITY`; the app is signed
  with the hardened runtime. With `APPLE_ID`, `APPLE_TEAM_ID` and
  `APPLE_APP_PASSWORD` (an app-specific password) the disk image is also
  notarised and stapled.

Without them the builds are unsigned (macOS: ad-hoc signed), so Windows
SmartScreen and macOS Gatekeeper warn on first start (macOS: right-click → Open).

## Building

Requirements:

* Rust 1.88+ (`rust-toolchain.toml` pins the release CI uses, 1.100, which
  rustup installs on the first `cargo` command; lint with it so warnings match CI)
* PDFium shared library at **runtime** (not needed to compile): `tools/fetch-pdfium.sh` downloads build 7350 from
  [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries)
* Tesseract 4/5 development files for OCR (`ocr` feature, on by default)
* Qt 6.4+ (Core, Gui, Qml, Quick, QuickControls2) for the GUI only

### Linux (Debian/Ubuntu)

```sh
sudo apt install libtesseract-dev libleptonica-dev tesseract-ocr-eng \
                 qt6-base-dev qt6-declarative-dev qml6-module-qtquick-controls \
                 qml6-module-qtquick-layouts qml6-module-qtquick-dialogs qml6-module-qtquick-templates \
                 qml6-module-qtquick-window qml6-module-qtqml-workerscript
tools/fetch-pdfium.sh ./pdfium

cargo build --release                          # core + CLI
QMAKE=qmake6 cargo build --release -p pdf2word-gui
```

### macOS

```sh
brew install tesseract qt@6
tools/fetch-pdfium.sh ./pdfium
cargo build --release
QMAKE=$(brew --prefix qt@6)/bin/qmake cargo build --release -p pdf2word-gui
```

### Windows

Install Qt 6 (online installer, MSVC kit) and Tesseract via vcpkg
(`vcpkg install tesseract:x64-windows`), then:

```bat
set TESSERACT_LIB_DIR=C:\vcpkg\installed\x64-windows\lib
rem Use the name of the tesseract*.lib file that vcpkg installed:
set TESSERACT_LIB_NAME=tesseract53
set QMAKE=C:\Qt\6.x.x\msvc2022_64\bin\qmake.exe
bash tools/fetch-pdfium.sh pdfium win-x64
cargo build --release -p pdf2word -p pdf2word-gui
```

Copy `pdfium.dll` next to the executables (and run `windeployqt` on `pdf2word-gui.exe`).

To build without OCR, use `--no-default-features`, which needs no Tesseract.

### Where PDFium is looked up

1. `--pdfium <path>` (CLI)
2. `PDFIUM_DYNAMIC_LIB_PATH` (file or directory)
3. the executable's directory, `./lib`, `../lib`, `../Frameworks`
4. the current directory
5. the system library path

## Usage

### Desktop app

```sh
PDFIUM_DYNAMIC_LIB_PATH=./pdfium target/release/pdf2word-gui [file.pdf …]
```

Open or drop one or several PDFs: they are listed under **Files** and
converted one after the other with the same options (**Convert N files**);
each shows its progress and result, and its document can be opened from
there. The Word documents go next to each PDF or into a chosen **output
folder**. Page through the preview of the selected file; **Show detected
structure** draws the headings, paragraphs, lists, tables, columns,
pictures, editable figures, equations and comments the converter finds on the page;
an equation says what it becomes (a matrix, a case distinction, aligned lines).
Choose the **format** in the Output box (Word, OpenDocument, web page,
Markdown, e-book, or an Excel workbook of the tables: the files' names take
its extension), the layout mode (for Word) and the content, structure and OCR options; they are
remembered for the next start. Conversions run in the background and can be
cancelled.

**Jobs…** under the file list shows every conversion, newest first, from the
list and from a watched folder: when it ran, how long it took, what it made
(pages, tables, OCR) or why it failed, with **Open**, **Retry** and **×**
for each, and it is kept between sessions. **Watch a folder…** in it converts
each PDF that arrives in that folder, with the Output box's format, options
and output folder, as soon as the file has stopped changing (a PDF that
is still being copied is left until it is whole); files whose converted
copy is newer are skipped. The folder is checked every two seconds
until **Stop watching**; files that arrive during a list conversion wait
for it.

**Edit text** outlines the page's text. In **Lines** mode click a line and
type on the page itself (right-to-left lines from their right edge, a
column of vertical Japanese or Chinese down the column, and
outlined text once recognised, too): the caret and selection are on the line, the new
text shows at once and the real rendering replaces it as soon as it is
ready. A toolbar next to it changes bold, italic, underline,
strike-through, superscript/subscript, size, font family, letter spacing,
letter width and colour, with a live preview of the page; Enter applies, Tab applies and
moves to the next line, Esc cancels. Drag a line to move it (it snaps to the
left edges and tops of the other lines, shown by guides); Ctrl-click
several lines (or Ctrl+A for all) and press Delete to remove them, the arrow
keys to move them by a point (with Shift by ten), or Ctrl+C / Ctrl+X to copy
or cut them with their font, size, weight and colour: Ctrl+V pastes them
where the pointer is, keeping their places relative to each other (text
copied elsewhere is pasted as new text). Ctrl+F opens Find and replace. **Look ▾** copies the look of a line or
paragraph (font, size, weight, slant, colour; for paragraphs also the
alignment and spacing) and paints it on each line or paragraph clicked
next (Ctrl+Shift+C; Esc stops), pastes it on the selection (Ctrl+Shift+V),
selects all text on the page that looks like the chosen text (to restyle
every heading at once), and keeps looks as named styles that are applied
from the same menu and remembered between sessions. A font that is not
installed is replaced by one with the same letter widths (Liberation Sans
for Arial). In **Paragraphs** mode click a
paragraph to rewrite it on the page, in a rich-text editor laid over it at
its own size and width: select words and make them
bold, italic or underlined (Ctrl+B/I/U), struck through, raised or lowered,
another size, font or colour, and set the paragraph's alignment, line
spacing, indents, space before and after, or a list marker. It wraps over as
many lines as it needs (the editor grows with it), and the text below moves down (or the paragraph gets
smaller to fit), or up when it gets shorter. With **Flow on to the next
column and page** ticked, what no longer fits goes on in the next column and
then the next page (a page is added at the end when needed), around
pictures, tables and framed text, which stay where they are; drag the
handles on its sides to change the width it wraps in, or the one on top to
move it. A paragraph of **vertical writing** (Japanese or Chinese in
columns) is typed in the editor panel while the page shows its new columns,
right to left, as long as its longest column (**Keep within its columns**
makes the text smaller instead of adding columns); its size and colour
change column by column in **Lines** mode. Click empty space to add text (several lines, any installed font,
bold, italic, underline, strike-through, any colour), or drag a box there
for a **text box** whose text wraps inside it, left, centred, right or
justified. **Link another box…** in the text box dialog lets the text go on
in the next box you draw, on this page or another, like threaded text
frames (the boxes are numbered on the page while you make them); text that
does not fit the last box is reported. In paragraph mode, **Flow into a
box…** opens a paragraph's text in that dialog with its look: what no
longer fits its own place goes on in the box you draw.
Tab types a tab: it goes to the next **tab stop** (left, right, centred or
on the decimal point, with dot or other leaders: "300r." is a right tab at
300 pt with dots), so contents pages and price lists line up; in a box,
tabs without stops go to its right edge with dot leaders. The **ﬁ ▾** menu
of the line, paragraph and new-text editors sets **small capitals** and
OpenType features: old-style or tabular figures, fractions, ligatures off or
rare ones, kerning off, or any other tags ("ss01 salt=2"). **Recognise outlined text** appears on pages whose
letters are drawn as shapes, and makes them editable too. Ctrl-click
paragraphs and **Join paragraphs** rewraps them as one; select lines and
**Make a paragraph** splits them off the paragraph they are in (or joins
lines taken for separate paragraphs). Form fields and free-text notes are
outlined in purple: click a text field, list or note to fill it in, a check
box or radio button to tick it. **Find and replace…** lists every match
(also across line breaks and hyphenated words, optionally matching case or
whole words, as a regular expression, or only in bold, italic, a font or a
size) to tick before replacing, and can give the replacement its own look
(bold, italic, underlined, coloured); **Check spelling** lists the words the
installed Hunspell dictionaries do not know, each with suggestions to click.
On a long document the matches show up while the search goes on, with the
page it has reached; **Stop** ends it and keeps the matches found so far.
While you type, in a line or a paragraph, unknown words get a wavy red
underline: right-click one for suggestions (a swapped pair of letters, as in
"teh", comes first), to ignore it for the session or to add it to your
dictionary (kept in `words.txt` in the app's settings folder; **Mark while
typing** in Find and replace turns the underlines off).
Click a picture to replace, **crop** (drag over the part to keep), turn,
mirror, fade or delete it; drag it to move it, its corner to resize it.
**Shapes** shows the page's lines, boxes and drawings: click one to change
its fill, outline colour or width or to delete it, drag it to move it.
**Draw ▾** draws a rectangle, ellipse, line or arrow (choose its fill,
outline and width in the same menu) where you drag.
**Draw ▾ → Form field** places a text box, check box, radio button,
drop-down list, list box or signature place: drag its box (a click is
enough for a check box or radio button), then give it a name (or leave the
automatic one), a description for screen readers, its choices and the
value it starts with, and whether it is required. Radio buttons with the
same group name are one choice. A signature place is signed later with
**Signatures…**, in its own box.
Links are outlined in blue with a 🔗 badge: click it to send the link
elsewhere or remove it. Select lines or paragraphs and **Link…** makes them
a link: type a page number, a web address (https:// is added) or an e-mail
address.
**Page ▾ → Headers, footers and watermark…** adds text at the left, centre
or right of the top and bottom of every page (or of the pages listed), with
`{page}`, `{pages}`, `{bates}`, `{date}` and `{file}` filled in, Bates numbers
(prefix, start, digits, suffix; bottom right unless placed) and a big
see-through watermark, behind the text or over it, at any angle.
**Comment ▾** adds sticky notes (click where one goes) and highlights,
underlines, strike-outs or squiggles over the selected lines. Comments show
on the page; click a note or a badge to edit its text, answer it, mark it
Accepted, Rejected, Completed or Cancelled, recolour or remove it. The menu
also lists the page's comments by author, saves a summary of the whole
document's comments as text, and sets the name comments are signed with.
While a line is edited, characters its font lacks are named with the font
that will show them. After each edit the page is compared with how it was, in the background so
the next edit is not held up: if anything outside the edited text changed,
the status line and the log say so.
Signed, PDF/A and tagged documents say what editing does to them. **Undo**
and **Redo** step through the edits (each kept as just the bytes it added
to the file, so long editing sessions take little disk space; they are
restored when the file is opened again), and **Save PDF…** writes the
corrected PDF. A file with edits shows ✎ in the list, and converting it uses the
edited version.
**History** lists every edit of the file by name and time; click one to go
back (or forward) to it in one step. With **Autosave** on, each edit (and
each undo) writes the PDF again where it was last saved, through a temporary
file so a failed write leaves the saved PDF whole. If the program did not
close properly, the next start offers to open the files whose edits were not
saved as PDFs, with those edits, or to discard them; **Unsaved edits…** in
the file list offers the same at any time.
**Compare** (in **Document ▾**) compares the file with another PDF (the
older version) or with itself as it was opened. A panel lists what changed,
page by page — words added, removed or changed, lines that moved, pictures
and drawings that changed, pages added or removed — and the changes are
outlined on the page in colour (removed text as a red bar where it was);
click a change to go to its page. The list can be saved as text, or a copy
of the file saved with every change marked as a comment (changed text
highlighted with what it was, the rest as notes).
**Document ▾** (next to Page ▾) holds the panels for the file as a whole:
comparing, accessibility, signatures and making the file smaller.
**Make smaller…** offers three levels: lossless (the same file without
unused and repeated objects, thumbnails and leftovers, everything
compressed), medium (also pictures at 150 dpi where they are shown, photos
as JPEG) and strong (96 dpi, for e-mail). The result is a new version;
the dialog says how much smaller it became.
**Signatures…** lists the file's digital signatures, each checked: valid
and covering the whole file, valid for the version signed with changes
after it, or invalid, with who signed, when, why, where and the
certificate. **Sign** signs the file with a certificate and its key (a
.p12 or .pfx file and its password), with a reason and a location, shown
at the bottom of the current page or invisible. Signing is a new version;
edits made after it are added after the signature, which stays valid for
the version signed.
**Accessibility…** checks the file for screen readers. It lists the
problems (not tagged, no title or language, pictures without alternative
text, skipped heading levels, tables without headers, text left out of the
tags, links not in the tags) and the tags of the current page in reading
order. The tags are also drawn on the page as numbered, coloured boxes.
Each tag's role can be changed (heading, paragraph, list item, figure,
artifact…), pictures can be given alternative text, and tags can be moved
up or down the reading order. The title and language are set at the top.
An untagged file can be tagged with **Add tags**: headings by size,
paragraphs, lists, tables with header rows, pictures and charts as
figures, captions, links, and page numbers, running headers and decoration
as artifacts. The page itself does not change.
Ticking **PDF/UA-1** lists the problems against PDF/UA-1, the standard for
accessible PDF, with the ones the app fixes itself marked, and its line
says whether the file passes and is marked. Once only those are left,
**Make PDF/UA** fixes them and marks the file as PDF/UA-1 (a new version).
When the open file has scanned pages, **Make searchable** (in the toolbar)
recognises them and puts their text over the scan as an invisible layer:
the pages look exactly the same, but their text can be found, selected and
copied, and is read aloud. It is a step in the file's history like any
edit.
The text of a scan can also be **changed**: in edit mode, **Recognise
scanned text** reads the page's lines, and a line is then edited like any
other. Only the words that change are rewritten: their letters are taken
out of the scanned picture (the paper's own shade and grain fill in where
they were), the new words are written in their place in the line's size
and ink colour, and the words after them move as scanned pixels: up, when
the new words are shorter, or on into the free space at the line's end
(and a little closer together) when they are longer, so a formula or a
superscript further along is never retyped. Each new word takes the style
of the word it replaces: a word that was **bold**, *italic* or in red stays
so. The editor names the font the letters look like (an installed one),
which new words are written in. Find and replace works on scans the same
way.

### Editing the text of a PDF

Only the edited text changes: the page's content stream is rewritten at the
operators that draw that text, so every other line keeps its exact
position, kerning and font. For a change inside a line, the unchanged
start and end of the line are kept as they were too.

* New text keeps the **original font** when the PDF is known to contain the
  needed letters. PDFs usually embed only the letters they use, so this is
  learned from the characters the font draws anywhere in the document; fonts
  that are not embedded can show any letter of their encoding, and fonts
  embedded in full any letter of their program (the font's widths and text
  mapping are extended).
* Letters the font lacks are set in a **similar installed font**: the same
  family if installed, else the installed font that **looks most like it**,
  compared by the widths of its letters (so metric-compatible clones such
  as Liberation Sans for Arial come first), its weight, x-height and cap
  height, and whether it is italic, serif or monospaced; then a generic
  serif/sans/monospace font, then any font with the letters. The app says
  when this happens, and `edit::check_glyphs()` tells before editing which
  characters of a new text the font lacks and which font would show them. Shaped
  (kerning, ligatures, Arabic joining, Indic scripts) and embedded as a
  **subset** of the glyphs used, so a correction adds kilobytes, not the whole
  font. TrueType and CFF/OpenType fonts are used.
* **Right-to-left text** is written in display order (Unicode bidi), keeps its
  right edge, and mixes with left-to-right words.
* **Restyling** uses the installed bold/italic face of the family when there
  is one, else a synthetic bold (stroked outline) or slant. **Moving** text
  keeps its exact glyphs and spacing.
* **Paragraphs** are found by layout: a heading in a different size, each
  list item (after a bullet, "1.", "a)" …) and the lines of a paragraph are
  told apart, and a superscript or subscript stays in its line. A heading
  that gets longer wraps at the width of its text column, and text pushed
  down moves line by line, bullets with their text.
* **Paragraphs** are rebuilt line by line with their alignment (left, right,
  centred, justified), first-line indent and line spacing; unchanged words
  keep their fonts and colours, new words take the style of the word before.
* **Typesetting.** Lines are broken over the whole paragraph (total fit, as
  in TeX and InDesign's paragraph composer) rather than line by line, so
  justified text has even spacing. Words are **hyphenated** with the
  patterns of the paragraph's language (detected; on by default in justified
  paragraphs), never twice in a row or just before the last line. Justified
  lines stretch their spaces to 133 %, then space their letters (up to 3 %
  of an em) and widen glyphs (up to 2 %). *Make smaller to fit* first sets
  letters closer and narrower, and only then reduces the size. When text
  flows on to the next column or page, a paragraph never leaves a single
  first line (orphan) or last line (widow) alone.
* **Text flow.** With `TextEdit::Paragraph { flow: true, .. }` the lines below
  a paragraph that grew move down its column, past the pictures in their
  way (keeping their distance to the text above, not the picture's height
  as well), and what passes the bottom of the body text moves to the top of
  the next column, then to the next page, whose text moves down in turn;
  pages are added at the end when needed. Drawings that touch each other
  count as one block (a table's grid and shading, a frame, a chart): over two
  or more lines of text they keep those lines in place, and flowing text goes
  around them. A paragraph that got shorter (with `push_down` or `flow`)
  pulls the text below it in its column up, as far as the next picture.
* **Text boxes.** New text with `NewTextStyle::width` wraps at word
  boundaries inside a box of that width, its lines aligned by
  `NewTextStyle::align`; new lines in the text start new paragraphs.
* **Formatting.** Parts of a paragraph can be styled (`StyledSpan`): bold,
  italic, another installed font family, size, colour, underline,
  strike-through, superscript and subscript, letter spacing and horizontal
  scale. Paragraphs take an alignment, line spacing, first-line or hanging
  indent, space before and after, a list marker (bullet or number) with a
  hanging indent, and a new box (left and right edges, top), so they can be
  narrowed, widened and moved, re-wrapping as they go. Single lines can be
  restyled the same way.
* **Keep within the width** condenses longer text (down to half its width).
  Otherwise text after the edit on the same line moves along. Text followed
  by **dot leaders** (a contents line, a price list) is not condensed: the
  leaders give way, redrawn in the room left before the page number or
  price, which stays where it was.
* **Tab stops.** New text can contain tabs: `NewTextStyle::tabs` holds
  `TabStop`s (left, right, centre, decimal, with an optional leader
  character; `TabStop::parse_list("300r.")`), every half inch without them.
* **Linked boxes.** `TextEdit::Story` sets new text through a list of
  `Frame`s (page and box): lines wrap at each box's width, as many as fit
  its height, and the rest go on in the next box, on any page. Lines left
  over are reported in the edit's notes. A paragraph that goes on in the
  next box stays justified there. The boxes are linked when the text is
  set; editing it later edits each box's text on its own.
* **OpenType features.** `StyleChange::features` and `NewTextStyle::features`
  take a list like "onum tnum -liga ss01 salt=2" (a tag turns a feature on,
  "-tag" off, "tag=n" picks an alternate). The text is shaped with them in the
  installed font of its family (a PDF's embedded subset rarely has the
  alternate glyphs). `small_caps` draws lowercase letters as capitals at
  78 % of the size, which works in any font; `size_scale` makes text a
  share of its size. Variable fonts are used at their default instance.
* Text inside **form XObjects** is edited in a copy of the form used only at
  that place, so other pages using the same form keep it.
* **Pictures and shapes.** `ImageChange` crops (`Crop`: a clip inside the
  picture's own space), turns by quarter turns and mirrors about the
  middle (`Rotate`, `Flip`, on the display, so rotated pages behave), and
  fades (`Opacity`, an ExtGState; refused in PDF/A-1). `page_text()` lists
  drawn shapes (`ShapeItem`: box, fill, outline, width), found again in the
  content by their box; `TextEdit::Shape` deletes one (its path stays and
  ends with `n`, so a clip it sets keeps working), moves it or changes its
  colours, width and fill/outline (the painting operator is rewritten);
  `TextEdit::InsertShape` draws rectangles, ellipses, lines and arrows.
* **Links.** `page_links()` lists a page's links with their boxes and
  targets (`LinkTarget::Uri`, or `Page` with the spot on it, from /Dest or
  GoTo actions, named destinations included); `TextEdit::Link` adds one
  over a box, sends one elsewhere or removes it (the text stays).
* **Comments.** `page_comments()` lists notes, marked text, text boxes,
  drawings and stamps with author, date, colour, the comment each answers and
  its latest review state; `TextEdit::Comment` adds notes (with a pop-up) and
  highlights, underlines, strike-outs and squiggles (with quad points and
  appearances that follow turned pages), answers, sets review states,
  changes text and colour, and removes a comment with its answers, states and
  pop-up. `comment_summary()` writes them all out page by page.
* **Undo history.** `History` keeps each version as the bytes its edit
  appended; `commit_labelled` names the edit, `steps()` lists the versions
  with their names and times, and `go_to(n)` jumps to any of them, rebuilding
  the file once.
* **Comparing.** `compare_pdfs()` pairs the pages of two PDFs (aligned by
  their words, so added and removed pages are found), diffs each pair's
  lines and then the words of the lines that differ, in reading order, with
  words hyphenated at a line end joined and changes of spacing alone
  ignored, reports lines that read the same but moved, and renders both
  pages to find pictures and drawings that changed away from the text.
  `Comparison::report()` writes it out; `mark_changes()` writes a copy of
  the newer PDF with each change as a comment (underlines on PDF/A-1).
* **Accessibility.** `accessibility()` reads the tag tree (with the text
  and boxes of each tag, including marked content inside form XObjects) and
  lists what a screen reader would trip over. `apply_access()` sets the
  title (Info, XMP and DisplayDocTitle) and language, changes roles and
  alternative text and moves tags. `auto_tag()` tags an untagged PDF by
  marking its content and building the structure tree, parent tree, MCRs
  and link OBJRs; the page renders exactly as before. Text in form
  XObjects is marked inside the form; where it cannot be (a form inside a
  form, or one shown again after its content was tagged) the `Do` that
  shows the form is marked instead, and later showings of a tagged form
  become artifacts, so no text is left out of the tags (on the corpus, the
  untagged runs of tam-review, tracemonkey and geotopo-book went from 993,
  205 and 79 to none).
* **PDF/UA.** `check_pdfua()` checks a PDF against the requirements of
  PDF/UA-1 (ISO 14289-1) that a program can test: those of
  `accessibility()` (as errors where PDF/UA requires them: the tagged mark,
  the title shown by viewers, untagged text, skipped heading levels, the tab
  order), the XMP metadata with its title, standard structure types or a
  role map to them (and standard types not remapped), lists and tables
  nested as they should be, notes with an ID, every visible annotation in
  the tags under Link, Form or Annot with a description, form fields with a
  name for screen readers (TU), embedded fonts whose text maps to Unicode,
  encryption that lets assistive technology read the text, named layer
  configurations and attached files with both names. Each problem says
  whether `mark_pdfua()` fixes it. `mark_pdfua()` sets the marks and
  settings, the tab order, note IDs, layer and file names, writes the
  metadata (with a PDF/A extension schema for the identification when the
  file is PDF/A), embeds fonts that were not, and writes the file with
  `pdfuaid:part` 1 only if it then passes. A font without a program
  (Helvetica, Times and Courier are rarely embedded) gets an installed font
  with the same letter widths (Liberation Sans, Serif and Mono), as a
  subset of the letters its encoding has: it becomes a Type 0 font with a
  one-byte CMap in place, so the page content keeps its character codes and
  the widths it was laid out with, and every line stays where it was. Symbol
  and Dingbats fonts are left to the user. What only a person can judge
  (the reading order, whether alternative text says what a picture shows,
  whether a tag says what its content is, colour contrast) is not checked,
  and the report says so. The fixtures were not checked with an outside
  validator such as veraPDF.
* **Digital signatures.** `verify_signatures()` checks each signature
  field's CMS signature (`adbe.pkcs7.detached` and `ETSI.CAdES.detached`):
  that the bytes it covers still hash (SHA-1/256/384/512) to the digest it
  signed, that the signature was made with its certificate's key (RSA
  PKCS #1 v1.5, ECDSA P-256/P-384), that the certificate is the one the
  signed attributes name, and whether the file was changed after signing
  (the later updates are counted). It reports the signer, the time, reason
  and location and the certificate's issuer and dates. Whether the
  certificate is trusted (its issuer, revocation) needs a trust list and is
  not checked; a timestamp is reported but not checked. `sign_pdf()` signs
  with the key and certificate of a PKCS #12 file (.p12/.pfx): a new
  signature field, invisible or shown in a box on a page (who signed, the
  date, reason and location, upright on turned pages, its font embedded),
  tagged as a form in a tagged file, and a PAdES baseline B-B signature
  (SHA-256, with the signing-certificate attribute) over the whole file. It
  is written as an incremental update, so earlier signatures stay valid,
  and edits made after it are updates too: the signature stays valid for
  the version signed. poppler's `pdfsig` accepts the signatures it makes.
* **Headers, footers and watermarks.** `page_mark_edits()` turns a
  `PageMarks` (three header and three footer texts with `{page}`, `{pages}`,
  `{bates}`, `{date}` and `{file}`, the pages, the first number, `Bates`
  numbers and a `Watermark`) into `TextEdit::Stamp`s: text placed from the
  page's edges as it is shown (rotated pages too) or across its middle at
  an angle and opacity, behind the content or over it, and marked as a
  pagination artifact so it stays out of the tag structure and the reading
  order.
* **Outlined text** (letters converted to vector shapes, common in print and
  design exports) is recognised with Tesseract; editing removes the shapes of
  those letters and writes real text in an installed font of the recognised
  style, size and colour.
* Text in OCR text layers (invisible text) can be corrected the same way.
* **Searchable scans.** `make_searchable()` renders the pages that are only
  a picture, recognises them (in parallel, straightening crooked, sideways
  and upside-down pages for the OCR) and writes each word as invisible text
  (`TextEdit::HiddenText`, render mode 3) on its baseline in the scan,
  stretched to its width and turned with the page, in an installed font
  with its Unicode values. Words of a line share its baseline and size and
  are separated by spaces, so copied text reads in lines; bullets read as
  letters are repaired. The scan is not touched, and pages that already
  have text are left alone. `scan::image_pdf()` (and the `scan` example)
  makes a scan-like copy of a PDF to try it on.
* **Signatures, handwriting and stamps.** OCR reads a pen's loops as
  words ("avavavay") with very low confidence. `ocr::split_marks()` tells
  them from print: a doubtful word joined, a word gap at a time along its
  row, to a better read one is poorly read print and stays (a line read
  with a scrawl at its end loses confidence too); one that is not, or is
  far taller than the text, is a mark. Marks are left out of the
  recognised words (`ScanReport::marks` holds their boxes): conversion
  keeps them as pictures with all the ink round them (and makes no ruling
  of a signature's stroke), the searchable layer holds no text for them,
  and scan editing offers no line there. A stamp's turned words, which OCR
  does not read, stay a picture as before.
* **Editing scans.** `scanned_text()` recognises the lines of a scanned page
  with their exact box (`TextItem::scan`: baseline start, direction, and
  each word's place along it, with its own bold, italic and colour), font,
  bold, size and ink colour. The font
  is named by the letters' shapes: each letter's ink is measured in the
  scan (its own blob of pixels, paired with the recognised letter when the
  word's blobs and letters agree), and the widths of the letters and the
  x-height, over the cap height, are compared with every installed face's
  glyphs (bold and regular faces alike, so a page all in bold is told
  too), line by line with the lines round it in the same style; very heavy
  or light, condensed and expanded faces, rare in documents, count a little
  against. A scan of
  Times gives Liberation Serif or another Times clone, Helvetica a
  Helvetica clone; the new words are written in that font.
  `TextEdit::ScanText` rewrites such a line (an empty text removes it): the
  words before and after the change stay as scanned; the ink of the changed
  words is taken out of the picture under them (also 1-bit and grey scans,
  kept in their format; the faint marks JPEG leaves round letters go too,
  and an OCR text layer over them is removed) and the new words are drawn
  along the line, each in the style of the word it replaces (word for
  word; otherwise most of those replaced). Words after a shorter change
  move up as pixels, with their text layer; after a longer one they move on
  into the free space before the column's edge (`ScanBox::room`) and a
  little closer together, each group of words with the gap after it (ink
  OCR did not read there, a superscript, goes along), and letters reaching
  out of the line's box move whole. Only when that is not enough are the
  new words condensed a little, or the rest of the line rewritten.
  `replace_matches()` and `match_edits()` turn matches on a scan's OCR layer
  into such edits, and `scan_replace()` finds and replaces on scans without
  one, several replacements at once (a line is read and rewritten once).
  Edited scans stay scans (`PageText::scanned`).
* **Tagged PDFs** keep their logical structure: text redrawn on its own is
  closed and reopened in its marked-content sequences, the pieces get
  marked-content ids that are added to the original structure element, a
  stale /ActualText is removed, new text becomes a paragraph element of
  the page and drawn lines are artifacts, so screen readers and reflow see
  the edited text. On tagged pages, `page_text()` groups lines into
  paragraphs by the structure (a heading set tight above its text stays a
  heading; a paragraph with a gap in it stays one) and reports each
  paragraph's role (P, H1, LI …).
* **Form fields and free-text annotations.** `edit::annotation_texts()`
  lists the text of free-text annotations (text boxes, callouts) and the
  values of form fields (text fields, combo and list boxes, check boxes,
  radio buttons) with their boxes; `TextEdit::AnnotationText` changes them.
  The value is stored where viewers read it (/Contents and rich text; /V,
  /I, /AS) and a new appearance is drawn in an embedded font (multi-line
  wrapping, automatic size, comb fields, list highlights, the widget's
  background and border; a callout keeps its frame and line). Values are
  checked (read-only fields, maximum length, choices). On the command
  line: `pdf2word form.pdf --fill name=Ada --fill agree=on`.
* **Shrinking.** `shrink_pdf()` with `ShrinkOptions::LOSSLESS` drops
  earlier revisions, objects nothing uses, page thumbnails and private
  application data (/PieceInfo), keeps identical streams and font
  dictionaries once, compresses streams (undoing old ASCII and LZW
  encodings) and packs objects into compressed object streams (not in
  PDF/A-1 files, which must stay PDF 1.4). `MEDIUM` and `STRONG` (or any
  `image_dpi` and `jpeg_quality`) also scale pictures down to the
  resolution of their largest use on a page, measured through the page
  content and form XObjects; photos are stored as JPEG, drawings and
  screenshots (few colours) stay lossless, and soft masks follow their
  picture. Pictures used where their size cannot be measured (annotations,
  patterns) keep their size, and unusual encodings (1-bit, indexed, CMYK,
  JPEG 2000, JBIG2) are left alone. A file that cannot get smaller is
  copied as it is; a signed one is told its signatures no longer hold.
  Password-protected files are refused rather than unprotected. On the
  evaluation corpus at medium: geotopo-book 5.1 → 3.0 MB, tracemonkey 992 →
  807 KB, a file with a large private data block 2.2 MB → 74 KB, with the
  same text and the same pages at 40 dpi.
* **Creating form fields.** `add_form_fields()` adds `NewField`s: text
  fields (multi-line, maximum length), check boxes, radio buttons (a group
  per name, joined by later buttons with the same name), combo boxes
  (editable or not) and list boxes with their choices, and empty signature
  fields that `sign_pdf()` signs in place (`SignOptions::field`). Each gets
  a name (automatic when none is given: Text1, Check1 …), a description
  for screen readers (/TU), the required and read-only flags, a border and
  background, and an appearance: text and choices are drawn as filling them
  draws them (an embedded font), check marks and radio dots as shapes. On a
  turned page they stand upright; in a tagged file each is tagged as a Form
  and the page's tab order follows the structure. The fields are written as
  an update, so they can be filled like any form afterwards.
* **Vertical text** (CJK columns in -V fonts) is replaced down its column:
  in the PDF's font when it has the characters, else in an installed font
  set vertically with its vertical forms; `fit` keeps the column's length,
  and its size and colour can be changed. Columns are found by how their
  letters stack (`TextItem::vertical`), and the columns of a paragraph,
  right to left with their tops level, make one paragraph (joined without
  spaces). `TextEdit::Paragraph` on one sets the new text down columns as
  long as its longest, at its column pitch, leftwards from its first column
  (`vertical_columns()`: a closing mark, small kana or prolonged-sound mark
  hangs at the foot of a column rather than start the next, an opening
  bracket moves on to the next; `\n` starts a column); with `fit` it is set
  smaller to keep the paragraph's columns. A vertical paragraph has one
  look: styled parts and paragraph formatting are refused.
* **Search.** `find_text_with()` searches literally or with regular
  expressions (`FindOptions::regex`, groups usable as `$1` in the
  replacement) and only in text of a given look (`StyleFilter`: font,
  bold, italic, size range, colour; with an empty query, all text of that
  look). `replace_matches_styled()` gives the replacement a look of its own
  (bold, colour, size …) while the rest of the line keeps its own, using
  `TextEdit::StyledRun` (a run with styled parts, not rewrapped).
* **Spell check.** `spell_check()` checks each paragraph against the
  installed Hunspell dictionary of its language (`/usr/share/hunspell`,
  `~/Library/Spelling`, a `dictionaries` folder next to the program, or
  `PDF2WORD_DICTIONARIES`), skipping abbreviations, names in mixed case,
  numbers, addresses and the letters of formulas (a word touching raised or
  lowered smaller text, like the "mc" of "E = mc²"), and the user's own words
  (`personal_words_path()`), and returns matches with suggestions that
  `replace_matches()` applies. `Speller` checks text being typed: it keeps
  the dictionaries loaded, returns the unknown words of a string, suggests
  replacements, and ignores or learns words.
* **Joining and splitting paragraphs.** A paragraph edit rewraps exactly
  the lines whose objects it is given: the objects of two paragraphs join
  them into one, the objects of some lines of a paragraph split those lines
  off and leave the others where they are.
* **PDF/A** files stay conformant: fonts are embedded as subsets with a
  CID set, the document information and XMP dates are updated together
  (the metadata stays uncompressed), and pictures added to PDF/A-1 files
  are flattened (no transparency). `edit::document_status()` reports
  whether a file is tagged, its PDF/A level and its **signatures**; editing
  a signed file says that the signatures will not cover the edits.
* **Edit quality check.** `edit::check_edits()` renders each edited page
  (and, when text flowed on, the following ones) before and after, and
  reports the regions that changed outside the places the edits account
  for, plus any untouched text that moved or changed, with a 0–100 score.
  The test suite runs every kind of edit through it; `--check` runs it on
  command-line edits and fails when anything else on the page changed.
* Edits are saved as **incremental updates** (fast, the original bytes are
  kept); **Save PDF…** writes a compacted file without the earlier revisions,
  so removed text is really gone.

### Command line

```sh
pdf2word report.pdf                         # → report.docx
pdf2word report.pdf -o out.docx -m exact    # positioned frames
pdf2word report.pdf -o report.odt           # OpenDocument (.html, .md, .epub, .xlsx likewise)
pdf2word book.pdf -f epub                   # → book.epub, a chapter per top heading
pdf2word statements/*.pdf -f xlsx -o tables/   # the tables of each, as workbooks
pdf2word book.pdf -m continuous             # one flowing document, Word columns
pdf2word scan.pdf --ocr always -l eng+deu   # force OCR, several languages
pdf2word a.pdf b.pdf c.pdf -o converted/    # batch
pdf2word --watch inbox/ -o converted/ -f odt   # convert each PDF that arrives, until Ctrl-C
pdf2word --watch inbox/ --once --json       # what is there now, one JSON line per file
pdf2word *.pdf --json | jq -r 'select(.ok|not).input'   # the files that failed
pdf2word big.pdf -p 1-5,10-                 # page selection
pdf2word in.pdf --replace "2023=2024" --replace "Acme=Acme Ltd" -o fixed.pdf
                                            # correct the PDF's text (no conversion)
pdf2word in.pdf --regex --replace '(\d{4})-(\d\d)-(\d\d)=$3/$2/$1'
pdf2word form.pdf --fill name=Ada --fill agree=on   # fill in form fields
pdf2word in.pdf --add-field "text+required:Name@1:0.1,0.8,0.35,0.03" --add-field "check:Agree@1:0.1,0.85,0.025,0.018"   # in-form.pdf
pdf2word in.pdf --add-field "combo:Country@1:0.5,0.8,0.2,0.03=France" --field-choices "Country=UK|France|Japan"
pdf2word in.pdf --add-field "signature:Approver@1:0.55,0.85,0.3,0.06" -o place.pdf
pdf2word place.pdf --sign me.p12 --sign-field Approver   # signed in its place
pdf2word in.pdf --replace "Acme=Acme Ltd" --check   # …and verify nothing else changed
pdf2word in.pdf --spell-check               # list unknown words with suggestions
pdf2word --compare old.pdf new.pdf          # what changed, page by page
pdf2word --compare old.pdf new.pdf -o marked.pdf   # …and a copy with the changes as comments
pdf2word in.pdf --accessibility             # problems a screen reader would meet
pdf2word in.pdf --auto-tag --title "Report" --doc-lang en-US   # tag it (in-tagged.pdf)
pdf2word in.pdf --pdfua-check               # against PDF/UA-1, and what --pdfua would fix
pdf2word in.pdf --auto-tag --title "Report" --doc-lang en-US --alt "1=Logo" --pdfua   # marked PDF/UA-1 (in-ua.pdf)
pdf2word scan.pdf --searchable              # invisible OCR text over the scan (scan-searchable.pdf)
pdf2word big.pdf --shrink                   # smaller: pictures at 150 dpi, photos as JPEG (big-small.pdf)
pdf2word big.pdf --shrink lossless          # smaller with nothing changed
pdf2word *.pdf --shrink strong -o small/    # for e-mail, each into small/
pdf2word in.pdf --verify-signatures         # check the digital signatures
pdf2word in.pdf --sign me.p12 --sign-password secret --sign-reason "Approved" --sign-box 1:0.55,0.86,0.4,0.08   # in-signed.pdf
pdf2word scan.pdf --replace "2025=2026"     # rewrites the words in the scanned picture
```

Run `pdf2word --help` for all options. `-f/--format docx|odt|html|md|epub|xlsx`
chooses what to write (otherwise the extension of `-o` does, and Word
without one). Content: `--no-images`, `--no-figures`,
`--no-shapes`, `--no-tables`, `--no-headings`, `--no-embed-fonts`,
`--no-width-compensation`. Structure: `--no-headers-footers`, `--no-lists`,
`--no-footnotes`, `--no-styles`, `--no-navigation`, `--no-comments`. OCR:
`--ocr auto|always|never`, `-l/--lang` (`auto` by default: detected from the
document among the installed languages), `--ocr-dpi`, `--ocr-font`,
`--tessdata`, `--no-straighten`, `--no-picture-text`, `--threads`. Also
`--password` and `--pdfium`. With `--replace OLD=NEW` (repeatable) the PDF's
text is corrected and a PDF is written instead (default `<input>-edited.pdf`;
on scanned pages the lines are recognised with `--lang` and the words are
rewritten in the picture, all the replacements in one pass);
`--match-case` and `--whole-word` narrow the matches, `--regex` makes OLD a
regular expression (NEW can use its groups as `$1`), `--check` compares the
pages before and after each edit, and `--keep-history`
writes an incremental update instead of a compacted file. `--auto-tag`
tags an untagged PDF (default `<input>-tagged.pdf`); `--title` and
`--doc-lang` set its title and language, with or without `--auto-tag`,
and `--alt N=TEXT` the alternative text of picture N (in the order
`--accessibility` lists them). `--pdfua` then makes it a PDF/UA-1 file
(default `<input>-ua.pdf`); it fails, listing what is left, when something
needs a person. `--pdfua-check` fails when a file does not pass.
`--shrink [lossless|medium|strong]` makes PDFs smaller (default
`<input>-small.pdf`; with several files `-o` is a folder); `--image-dpi`
and `--jpeg-quality` set the picture resolution and JPEG quality.
`--add-field KIND[+FLAGS]:NAME[/EXPORT]@PAGE:X,Y,W,H[=VALUE]` (repeatable)
adds form fields (default `<input>-form.pdf`): KIND is text, check, radio,
combo, list or signature; FLAGS are multiline, required, readonly and
editable; EXPORT is a check box's or radio button's value when selected;
the box is in fractions of the page from its top left; VALUE is the
starting text or choice (`on` selects a button). `--field-choices
NAME=A|B|C` gives a combo or list box its choices.
`--sign FILE.p12` signs the PDF (default `<input>-signed.pdf`) with
`--sign-password` (or `PDF2WORD_SIGN_PASSWORD`), `--sign-reason`,
`--sign-location`, `--sign-field` (a new field's name, or an empty
signature field to sign in its place) and `--sign-box N:X,Y,W,H` (page, then
fractions of the page from its top left) to show it; without a box it is
invisible. `--verify-signatures` lists each signature and fails when one is
not valid.
`--searchable` gives the scanned pages an invisible text layer (default
`<input>-searchable.pdf`), using `--lang`, `--ocr-dpi`, `--pages`,
`--tessdata`, `--no-straighten` and `--threads`.
`--watch FOLDER` converts each PDF that arrives in FOLDER (into `-o` if
given, else next to it) once it has stopped changing, checking every
`--interval` seconds (2 by default) until Ctrl-C; PDFs already converted
(their output is newer) are skipped, and `--once` converts what is there
and stops. `--json` prints one JSON object per line on standard output
instead of the progress text (log messages go to standard error): for a
conversion `input`, `output`, `format`, `ok`, `pages`, `paragraphs`,
`tables`, `images`, `ocr_pages`, `ocr_language`, `embedded_fonts`,
`running_heads`, `warnings` and `seconds` (or `error` when it failed); with
`--pdfua-check` the file, whether it `passes`, whether it claims PDF/UA,
and its `errors` and `issues`; with `--verify-signatures` the file and its
`signatures`. The exit code is still non-zero when a file fails.

### Library

```rust
use pdf2word_core::{convert, ConvertOptions, LayoutMode};

let opts = ConvertOptions { layout_mode: LayoutMode::Flow, ..Default::default() };
let report = convert("in.pdf".as_ref(), "out.docx".as_ref(), &opts, None, &mut |p| println!("{p:?}"))?;
println!("{} pages, {} tables", report.pages, report.tables);
// Any other format by its extension, or with `format: Some(export::OutputFormat::Epub)`.
convert("in.pdf".as_ref(), "out.epub".as_ref(), &ConvertOptions::default(), None, &mut |_| {})?;
```

## Testing

```sh
PDFIUM_DYNAMIC_LIB_PATH=./pdfium cargo test
```

Unit tests cover geometry, font names and metrics, width compensation,
ToUnicode parsing, font rebuilding and obfuscation, bidi reordering, list
markers, hyphenation, paragraph and column detection, the equation parser,
skew estimation, language detection, table-of-contents lines, paragraph and
table joining, the DOCX writer and the other formats' writers (list
numbering in ODT, Markdown escaping, numbers read from table cells), and a
watched folder handing over a file only once it stops changing.
Integration tests
(`crates/core/tests/convert.rs`) convert the sample PDFs in
`crates/core/tests/fixtures`. Regenerate them with
`python3 tools/make_test_pdfs.py DIR`, which needs `reportlab`, `pypdf`,
`fonttools`, `python-bidi` and `arabic-reshaper`. `math.pdf` comes from
`pdflatex tools/math-fixture.tex`, and `cff.pdf` (two lines in Inter set as OpenType CFF and
bare CID-keyed CFF) from `cargo run -p pdf2word-core --example make_cff_fixture`, and
`aligned.pdf` (math.pdf's page with an `align` block added in its own fonts) from
`cargo run -p pdf2word-core --example make_align_fixture`. `markup.pdf` (coloured highlight,
underline, squiggly and strike-out marks and a free-text note) and `book.pdf` (seven A5
pages, two chapters, running heads on the outer side) come from `make_test_pdfs.py`. The integration tests check:

* headings, merged cells, formatting, links, lists, reading order, alignment;
* headers/footers with page fields and a blank first page, nested Word lists, footnotes, paragraph styles;
* running heads: the chapter (in capitals) on even pages and the section on odd pages become
  `STYLEREF` fields in flow and continuous mode, chapter openings keep no header, and without
  headings each page gets a header with its own title;
* booktabs tables, repeated header rows, and continuous mode joining pages, columns and tables;
* outline headings and bookmarks, the TOC field and links, comments, highlights, content controls, editable chart shapes;
* review marks in their colours on their words only (a green highlight, a red underline, a blue wavy
  underline, a strike-out) and a free-text note as a text box with its fill and border, in flow and exact mode;
* exact-mode frames and page selection;
* width compensation for condensed and letter-spaced text;
* the embedded font: it must parse, carry the right family name and map every character;
* Type 1 (LaTeX's CMR10 and CMBX12) and CFF fonts rebuilt as TrueType: each letter has
  the PDF's outline (its box within 4% of the size), widths and a space;
* right-to-left order with numbers and Latin runs;
* right-to-left lists (`rtl-lists.pdf`): Hebrew numbers with a nested Hebrew-letter level, Arabic
  bullets and Arabic letters become Word lists in right-to-left paragraphs, lam-alef in reading order;
* rotated and vertical text boxes;
* vertical writing (`vertical.pdf`, an embedded IPA Gothic subset with vertical forms): two
  paragraphs of columns found as such under a horizontal heading, one rewritten down its
  columns in the installed IPA Gothic;
* equations (fractions, radicals, n-ary operators, scripts), a matrix and a case
  distinction as Word matrices, and three aligned lines as one two-column array;
* reproducible output: the same PDF converted four times in a row gives the same Word file and
  web page byte for byte (maps of styles, fonts and sizes use a fixed hasher, so a tie between two
  equally common ones goes the same way on every run; it used to depend on the run);
* the other formats (`crates/core/tests/export.rs`): every XML part well formed; the web page's
  headings, lists, merged cell, links, scripts, pictures, MathML and notes; Markdown's lists, notes,
  tables, LaTeX equations and picture files; the e-book's chapters, contents and notes with links
  both ways; the OpenDocument file's styles, lists, Hebrew numbering, tables, pictures, notes and
  formula objects; the workbook's sheets, header rows and numbers, and no workbook without tables;
* reading on demand (`crates/core/tests/lazy.rs`): every object of every fixture, and of six
  damaged copies of each, read from the file as lopdf loads it (or the file loaded whole), and the
  edit trials on eight fixtures giving the same objects read on demand or whole;
* OCR: table rulings from pixels, bold/italic/font class, a sideways and skewed scan
  turned upright, parallel OCR with automatic language, and a signed letter
  (`signed.pdf`) whose signature, margin note and stamp stay pictures;
* edits on a 1-bit CCITT scan (`scanned-bw.pdf`) keep the picture at its stored size;
* PDF/UA: the report is tagged, titled and its pictures described, then marked
  PDF/UA-1 with its fonts embedded and every line where it was; a tag that is
  not standard, a remapped standard tag and a list item outside a list are found;
* signatures: a PDF signed invisibly with RSA and then visibly with ECDSA (test
  identities from `tools/make_test_certs.sh`): both valid, the first no longer
  covering the whole file, the appearance drawn only in its box, the original
  bytes kept; a changed byte, an edit after signing, a taken field name and a
  wrong password; poppler's `pdfsig` agrees where it is installed; damaged
  copies of a signature never check as valid;
* form fields: a text, multi-line and read-only text field, a check box, a
  radio group, a combo and a list box and a signature place are added to the
  report (their values read back, drawn only in their boxes, the original
  bytes kept), filled like any form (not the read-only one), joined by
  another radio button, the signature place signed in its box, and tagged
  and described in a tagged file;
* shrinking: a page with an oversized photo, its duplicate, a two-colour
  drawing, a picture used only in an annotation and a leftover object —
  lossless keeps every picture and the page pixel for pixel; medium scales
  the photo to its largest use at 150 dpi as JPEG and the drawing losslessly,
  keeps the annotation's picture's size, and the page stays within 0.2% of
  its pixels; strong is smaller still; a signed file is told its signature
  breaks;
* text flow: a paragraph that grows above a picture, and above a ruled table,
  sends the text below around it (nothing drawn over it, the table's cells in
  place, the text below the picture at its old distance) and on to a new page
  with every word in order; a paragraph that gets shorter pulls the text
  below up by the lines it lost, keeping its spacing, and leaves it alone
  without push-down.

Without PDFium (or Tesseract language data), those tests are skipped.

`cargo run -p pdf2word-core --example dump_layout -- file.pdf [page]` prints
the analysed layout tree (`DUMP_GLYPHS=1` adds glyphs, rules and rotated text).

### Fuzzing

Damaged PDFs must give errors, never panics. `pdf2word_core::robustness`
damages a file the way real files are damaged and the way an attacker
would (flipped bytes, cuts, odd numbers and names, references pointed at
missing objects or at themselves, changed content-stream operators; half
the cases work on a decompressed copy, whose content streams are text) and
runs the library on it: information, text, links, comments, form fields,
accessibility and the PDF/UA check, signatures, search, a replacement and compaction,
and in thorough cases also conversion, the edit trials, tagging, marking
PDF/UA, adding a form field, shrinking and comparing. The test suite
runs 108 fixed cases (`tests/robustness.rs`, twelve of them on a signed file); for longer runs:

```sh
PDFIUM_DYNAMIC_LIB_PATH=./pdfium cargo run --release -p pdf2word-core --example fuzz -- --seconds 600 [--thorough] [file.pdf…]
```

Each case runs in a child process, so crashes, aborts and hangs (over
`--timeout`, 120 s) are caught too, and the run reports how many calls
still returned a result, which shows that the damaged files get past the
first error. Failing cases are kept in `target/fuzz/failures` with what
happened; cases come from `--seed`, so a run can be repeated. The Fuzz
workflow runs it for 30 minutes every week (or by hand, for as long as
asked) and uploads what fails.

### App screenshots

```sh
python3 tools/ui_shots.py check --bin target/release/pdf2word-gui   # needs Pillow
python3 tools/ui_shots.py update --bin target/release/pdf2word-gui  # after an intended change
```

Twenty-six scenes open a fixture in the app off screen, run one of its demos
(opening a PDF, the detected structure of a page of equations and of a page of review marks, a LaTeX paper converted with its Type 1 fonts embedded, a small book converted with headers that follow its chapters, a report converted to an e-book, a folder watched with its PDFs converted in the jobs list, Hebrew and Arabic lists found, a paragraph of vertical Japanese rewritten down its columns, editing a line, find and replace, a search through a book stopped part way, a paragraph flowing around
a table on to the next page, comments, headers and a
watermark, a shape, the accessibility panel, a file made PDF/UA-1, form fields placed, a file made smaller, a file signed, comparing, a scan made
searchable and searched, a line of a scan rewritten, words of a scan
replaced in their own bold, italic and colour, a line of a signed letter
edited) and compare the
window with `crates/gui/tests/screenshots`. A scene fails when more than
0.2% of its pixels changed; the new pictures and the differences (in red)
go to `eval/report/ui`, which CI uploads when the check fails. To look the
same on every machine the app sees only the edit trials' font folders
(fontconfig for the window, `PDF2WORD_FONT_DIRS` for the pages), a fixed
date (`SOURCE_DATE_EPOCH`, which fixes every date the program writes) and an
empty home folder under `/tmp/pdf2word-ui`. The references come from Ubuntu
24.04 with its Qt 6.4 and the packages the CI's Linux job installs; on
other systems use `update` to make your own.

### Conversion quality

`tools/eval.py` measures conversion quality on real PDFs (`eval/corpus.json`
plus the fixtures): each document is converted in flow and exact mode, the
DOCX is rendered back to PDF with LibreOffice and compared with the original
(rendered ink, words seen on the pages, reading order, page count, line breaks).

```sh
python3 tools/eval.py fetch                                 # download the corpus
python3 tools/eval.py run --bin target/release/pdf2word     # report in eval/report
python3 tools/eval.py compare eval/report/results.json eval/baseline.json
```

The CI runs it on every push and reports drops against `eval/baseline.json`
(informational, since LibreOffice versions differ between machines).

### Edit quality

`pdf2word --edit-trials file.pdf…` tries a fixed set of everyday edits on
each file, each on a copy: replace a word, lengthen a line, make it bold,
move it, delete another, add text below the last line, add a footer,
highlight the line (underline on PDF/A-1) and rewrite the longest paragraph.
Each edit is scored with `check_edits` (the page is rendered before and after,
and anything that changed outside the edited text lowers the score; text
that moved is listed) and the edited page is read back to see that it says
what the edit meant (word by word for right-to-left text). It prints one JSON
line per edit; `edit_trials()` does the same from Rust.

```sh
python3 tools/eval.py edits --bin target/release/pdf2word   # eval/report/edits.md
python3 tools/eval.py compare-edits eval/report/edits.json eval/edit-baseline.json
```

Where a PDF's own font lacks a letter, the edit draws it with an installed
font, so results depend on the fonts a machine has. `eval.py edits`
therefore only lets the trials see the Ubuntu 24.04 packages
fonts-dejavu-core, fonts-liberation, fonts-crosextra-carlito,
fonts-crosextra-caladea, fonts-freefont-ttf and fonts-ipafont-gothic
(through `PDF2WORD_FONT_DIRS`, a PATH-style list of folders that replaces
the installed-font search; set it yourself to use others), and the CI
installs exactly those.

On the corpus and the fixtures 313 of 316 edits pass. Any edit that passed
in `eval/edit-baseline.json` and no longer does fails the CI. Known
shortfalls: on `google-docs`, PDFium draws the footnotes' letters slightly
differently once the same font has been drawn as synthetic bold (the file is
unchanged there; Poppler renders it identically), and `arabic-rotated` has
runs whose characters PDFium attributes to the wrong text objects, so
rewriting them is not reliable.

### Scan quality

`eval.py scans` makes scans of seven fixture pages the way a desk scanner
would: printed at 200 dpi, turned a little, blurred, with paper grain, and
saved as a JPEG picture or as a 1-bit (CCITT) picture. Each is made
searchable, and the words of its text layer are counted against the page's
real text (`recall`: the share of real words read; `precision`: the share of
words read that are real). Then one word read on the page is replaced, with
`--replace --check`, and the edit is scored and read back like the edit
trials. The scans are made the same way on every run.

```sh
python3 tools/eval.py scans --bin target/release/pdf2word   # eval/report/scans.md
python3 tools/eval.py compare-scans eval/report/scans.json eval/scan-baseline.json
```

| scan | recall | precision | edit |
|---|---|---|---|
| report (JPEG) | 0.992 | 0.989 | 100 |
| report (1-bit) | 0.992 | 0.989 | 100 |
| two columns | 1.000 | 1.000 | 100 |
| invoice | 1.000 | 1.000 | 100 |
| typography | 1.000 | 1.000 | 100 |
| tables | 0.952 | 0.970 | 100 |
| signed letter | 1.000 | 1.000 | 100 |

The CI fails when a scan's recall or precision falls by more than 0.01 from
`eval/scan-baseline.json`, or its edit no longer reads as meant. The report
lists the words read that are not on the page: on `report` the pieces of the
formulas (mc², H₂O), on `tables` superscript note numbers read together with
the word before them. Measuring found one bug: PDFium gave the 1-bit picture
back two pixels smaller than it is stored, so writing the edited picture
resampled the whole page and the edit scored 0. Edits now work on the stored
picture.

### Speed

```sh
cargo build --release -p pdf2word-core --example bench
python3 tools/bench.py run        # eval/report/bench.json
python3 tools/bench.py compare eval/report/bench.json eval/bench-baseline.json
```

`bench.py run` times the steps of `crates/core/examples/bench.rs` on
geotopo-book (117 pages, 5 MB, from the corpus) and on the same book joined
ten times (1,170 pages, 55 MB), and counts the memory each step allocates
beyond what is already held (the Rust side: lopdf's objects, layouts, the
document written; PDFium's own memory only shows in the peak). The figures
below are from one Linux machine (4 cores):

| step | book | ten books | memory (ten books) |
|---|---|---|---|
| open a page for editing (text, notes, links, comments, status) | 0.04 s | 0.13 s | 54 MB |
| turn to the next page | 0.02 s | 0.02 s | 22 MB |
| edit a line and save | 0.03 s | 0.13 s | 106 MB |
| find a word | 0.19 s | 2.0 s | 1 MB |
| find a common word ("die") | 0.28 s | 3.1 s | 2 MB |
| convert (flow) | 2.5 s | 24 s | 234 MB |
| peak memory of the process | 135 MB | 552 MB | |

Machines differ, so the check does not judge the times: it fails when a step
grows from the book to the ten books more than 1.6 times as much as in
`eval/bench-baseline.json` (a page that reads the whole document again, say).
The memory a step allocates does not depend on the machine: the check fails
when a step on the ten books needs more than 1.5 times the baseline's, plus
20 MB.
Measuring found what made long documents slow, each now fixed:

* Every page the editor opened read the whole file again with lopdf for its
  notes, links, comments and status; the parsed file is now kept while it
  does not change (its length and time stamp are checked).
* Editing a line learned the codes of its font from every page; now only
  from pages that use the font, and none it has already read (15 s → 0.3 s
  on the ten books).
* Search analysed the layout of every page; a page whose plain text cannot
  hold the word is now skipped.
* PDFium's characters were looked up object by object, each lookup going
  through all the characters of the page; they are now grouped once.
* Decoding a picture made pdfium-render rewrite the page's content, which
  cost more the longer the document and cropped some figures (geotopo-book
  scores 0.86 instead of 0.79 since); pages that are only read are no
  longer rewritten.

Conversion now takes time in proportion to the pages (it took 119 s for the
ten books before). See below for its memory.

#### Memory when converting

A conversion looks at the whole document before it writes anything
(headers and footers repeated on many pages, headings, lists and footnotes
that go on across pages, links between pages), so every page's layout is
kept until the Word file is written. What else it held was cut: on the ten
books a conversion allocated 476 MB (peak 475 MB of Rust memory, 791 MB for
the process with the edits before it) and now allocates 234 MB (process
peak 552 MB), in the same time:

* Annotation colours and styles, and the font programs to embed, were read
  by loading the whole file with lopdf (200 MB each time). They are now read
  on demand like editing does: the page tree and annotations, and only the
  font dictionaries with what they use.
* A page's glyphs and pictures as read are let go as soon as its layout is
  made, not once every layout is; their lists are trimmed to what they hold
  while they wait.
* A picture's bytes are shared by its copies (the page read, its layout, the
  Word file's media) instead of being copied.
* The text of the Word file (60 MB of XML on the ten books) is written into
  the file as it is, not copied first.

The files written are byte for byte what they were: conversions are
reproducible (no hash map's order depends on the run), so outputs before and
after a change can be compared, and `crates/core/tests/lazy.rs` converts
fixtures read on demand and whole and compares the files.

#### Reading on demand

Editing used to load the whole file with lopdf before changing a page: on
the ten books that is 145 MB of objects for 55 MB of file, and an edit
held three copies at once (the document edited, the document as it was, for
the incremental save, and the file's bytes): 346 MB allocated for one line,
533 MB for the process. Now the objects are read from the file as they are
needed, by their offsets in the cross-reference table (`crates/core/src/edit/lazy.rs`):

* When a file is first opened, lopdf goes through it once with every object
  dropped as soon as it is parsed: this finds where each object is and
  checks that the file reads cleanly, and keeps only the cross-reference
  table and trailer. Showing a page, editing it or saving then reads the
  catalog, the page tree, and the pages concerned with everything they use
  (contents, resources, fonts, annotations); nothing else is kept.
* Learning a font's character codes from other pages looks at their
  resources only (without what they draw) to find the pages that use the
  font, and reads just those. A page read only to learn from is dropped
  again, except its fonts, which the next page usually shares.
* Bytes are read 64 KB at a time, so the objects of a page, which usually
  lie together, cost one read; up to 64 object streams are kept unpacked.
* The edit is saved as an update appended to the file, as before: the
  objects as they were are needed only for what was read.

Editing a line of the ten books now allocates 106 MB (of which 55 MB is the
file's bytes, which lopdf's incremental save writes out first), and takes
0.13 s instead of 0.30 s, since less is parsed. Opening a page for editing
allocates 54 MB instead of 202 MB.

What is read must be exactly what lopdf would load, or an edit could come
out differently. The reader parses objects the way lopdf does (numbers,
strings, names, nesting limits, streams whose length is wrong or given in
another object, object streams), and anything it is not sure of is loaded
whole instead: encrypted files and files opened with a password, files
whose cross-reference table lopdf repairs or that has objects where the
table does not put them, and files whose page tree lopdf would rebuild.
`crates/core/tests/lazy.rs` checks every object of every fixture, and of
damaged copies of them, against lopdf's whole load, and that the edit
trials come out the same either way (dates and annotation names made from
the time aside). Setting `PDF2WORD_FULL_LOAD=1` loads every file whole, as
before.

Text edits, page details (text, notes, links, comments of one page) and the
document's status read on demand, as does conversion for what it reads with
lopdf (annotation details, fonts to embed). Work on the whole document still
loads it whole: compacting and shrinking, page operations (joining,
splitting, rotating), signing and checking signatures, form fields, tagging
for accessibility and the PDF/UA check, and lists over every page (all
notes, all comments).

## Limitations

* **Fonts.** Embedding needs a font program in the PDF with a usable encoding.
  Type 1 and CFF fonts (common in LaTeX and print PDFs) are rebuilt as
  TrueType: the outlines are the same to within half a font unit, but their
  hints are dropped, so small text on screen can look a little softer than
  in the PDF. TeX's math fonts are not embedded: equations use Cambria Math
  in Word. Fonts not embedded in the PDF get width compensation. Embedded subsets only
  contain the characters of the document, so text typed later in Word falls
  back to another font. LibreOffice applies kerning by default, so line breaks
  can differ slightly there. Word does not kern unless told to.
* **Headers and footers** are taken from one representative page (two for
  two-sided layouts). A running title is recognised only on the line of the
  page number or other repeated header text; one alone on its line stays in
  the page body. Titles that repeat a heading (matched by its text, also in
  capitals) become `STYLEREF` fields; others are kept page by page, and in
  continuous mode, where pages are not kept, they are left out. A footer is
  moved towards the page edge where it would otherwise take room the body
  text needs.
* **Continuous mode** joins paragraphs on textual evidence (no sentence end,
  lower-case continuation); floating pictures are anchored to the nearest
  paragraph, so they move with the text.
* **Rotated and vertical text** use standard DrawingML text boxes.
  LibreOffice ignores shape rotation (30° text shows horizontally) and turns
  vertical CJK glyphs sideways. This has not been checked in Word.
* **Equations** are rebuilt from geometry. Matrices and case distinctions
  set on a line of their own become Word matrices; other two-dimensional
  layouts (commutative diagrams, a matrix whose rows sit in lines of text)
  are kept as pictures or read line by line. Aligned lines are joined when
  their relation signs stand one under the other; a continuation line
  without one stays an equation of its own. Aligned blocks are written as a
  two-column matrix, not Word's equation array, so Word's alignment tools do
  not apply to them.
* **Figures** become editable shapes only when they consist of paths and
  horizontal labels (no images, shadings or rotated text); clipping is ignored.
* **Annotations.** Strike-out colours are not kept (Word strikes in the text
  colour); free-text callouts are kept as pictures, with their arrows. Some
  viewers (LibreOffice among them) draw every underline in the text colour.
  Footnotes are not detected in exact mode (frames cannot hold them).
* **OCR** classifies fonts as serif, sans or monospace only, not by name.
  Very short words inherit bold or italic from their line. Automatic language
  detection chooses among the installed languages only.
* **Other formats** are flowing text: pages, headers, footers, comments,
  exact positions and the PDF's fonts are not kept (ODT names each run's
  font). Markdown loses colours, underlines and the direction of
  right-to-left text. ODT formula objects get their size when
  the office program opens them. The workbook holds only tables the layout
  analysis found; dates stay text.
* **Right-to-left** lists: markers in Arabic-Indic digits (١., ٢.) and
  numbers with several levels (1.2) stay typed text.
* **PDF text editing.** Letters missing from an embedded font subset come from
  an installed font, so they can look different (Arabic and other scripts
  that join letters always use an installed font). Paragraph detection is
  heuristic: lines of one paragraph that are far apart or in different sizes
  are edited separately. Moving text when a paragraph grows or shrinks moves
  only the text of its column; without *Flow on* only when there is room
  above the next picture or the page margin, and text pulled up stops at the
  next picture. Text that flowed on to the next page does not come back when
  the paragraph is later shortened. Pictures and tables stay where they are
  rather than moving with the text. Outlined text is recognised by OCR: the font is chosen
  by style (serif, sans, monospace), not by name. Vertical text drawn a
  letter at a time (each its own text object) is not found as columns, and
  a vertical paragraph that grows takes more columns to its left whatever is
  there. Editing invalidates digital signatures.
