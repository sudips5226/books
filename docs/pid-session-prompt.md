# Starting the P&ID session

## A. Before you start (about 15 minutes)

1. **Decisions to record in claude.ai** (they go into heavyPDF's ROADMAP and
   CLAUDE.md, which only you edit). The session can plan without them, but
   it stops before the step that needs each one.
   - Decision-log entry: P&ID **data extraction** returns as a heavyPDF feature
     (tag search Free; lists, comparison and markups Pro); connector navigation
     stays dropped.
   - Private-drawing rule: text may be extracted in memory from private
     drawings for P&ID checks; reports and logs carry only counts, timings and
     hashes, never tag text.
   - Dependencies: `regex`, `serde` + `toml` (needed from P4), `rust_xlsxwriter`
     (from P5). PDFium path functions (from P2).
2. **Your own folder for the second session.** Two sessions in the same folder
   would overwrite each other's work. On the desktop, in PowerShell:

   ```powershell
   cd C:\Users\sudip\Desktop\pdfeditor2
   ```

   ```powershell
   git fetch origin
   ```

   ```powershell
   git worktree add ..\pdfeditor2-pid -b feature/pid-0-plan origin/main
   ```

   Then start Claude Code in `C:\Users\sudip\Desktop\pdfeditor2-pid`. It has
   its own `target\` build folder, so the two sessions don't fight over builds.
3. **Model and effort:** Opus 5.5 at **high** effort; max only for the review of a
   big PR.
4. **Attach two files** to the first message:
   - the P&ID master spec (`pdf-app-master-spec.md`, the one you gave me);
   - `pid-intelligence-plan.md` (the verdict file from this session).
5. **Paste the prompt in section B** below the attachments.

## B. The prompt

```text
You are starting the P&ID data-extraction track of heavyPDF. A second Claude
Code session works on heavyPDF's Qt rebuild (QT-3 onward) at the same time in
another worktree. Your work must never get in its way.

Read first, in this order:
1. CLAUDE.md (all rules apply, in particular: preservation rule, verification
   tiers, "no new third-party dependency without asking", the fixed list of
   PDFium functions in src/pdfengine/src/ffi.rs, "paid features stay outside the
   engine", private documents).
2. docs/ROADMAP.md and docs/WEEKLY_PLAN.md.
3. The two attached files: the P&ID master spec, and pid-intelligence-plan.md
   (the verdict and order of work). Where they differ, the plan wins over the
   spec, and ROADMAP/CLAUDE.md win over both.

Scope
- Data extraction from vector P&IDs: page content, tags, line numbers, sheet id
  and revision, search, lists to Excel, revision comparison, later tag-linked
  markups. Off-page connector navigation is NOT in scope.
- P&ID code never changes a PDF. Everything it builds is derived data that can
  be rebuilt from the files.

Where you may write (file ownership)
- Yours: new crates src/pagecontent (portable: no PDFium, no Qt, no file I/O,
  like src/pdfdocument), src/indexstore, src/pidintel (Pro module, outside the
  engine); tools/pidcheck (command-line checker); profiles/;
  src/pdfengine/src/extraction.rs; docs/pid/.
- Shared, append only (rebase on origin/main before every PR): workspace
  Cargo.toml members, Cargo.lock, `mod` lines in src/pdfengine/src/lib.rs, new
  imports in ffi.rs, new functions in src/pdfengine/include/pdfengine.h.
- Never touch: app/, src/PdfGraphics/, native/, src/PdfEditor.App/, the
  viewer side of pdfengine (tiles, previews, pages, document_runtime,
  rotation_view, thumbnails), docs/ROADMAP.md, docs/WEEKLY_PLAN.md. If a step
  needs a change there (for example the low-priority PDFium lane), stop and
  describe it for the other track instead of making it.

Engineering rules
- One PDFium owner: all PDFium calls go through pdfengine's existing session
  and page cache, as pe_inspect_page does. No second PDFium initialisation in
  the app process. tools/pidcheck is a separate process and may open its own
  engine session.
- pe_inspect_page's limits (2,048 objects, 16,384 characters, 8 MiB) stay as
  they are for inspection; extraction.rs is a separate, unbounded path that
  copies plain owned data out (no handle crosses the boundary).
- Coordinates in pagecontent and pidintel: PDF points on the displayed page,
  origin top left, after the page's rotation. Document the convention once.
- Vendor-specific rules live only in profile files, never in code.
- New PDFium functions or new crates only after Sudip says yes in this
  session, even when the plan lists them.
- Tests first. Your PRs never change what Save writes, so they are Tier 1:
  build, cargo test, scripts/smoke.ps1, and the task's own timing checks. State
  the tier in every report.
- Private drawings: until Sudip confirms the private-drawing rule, run only on
  fixtures and synthetic files. After that: extract in memory, report counts,
  timings and hashes only; never log, quote or commit tag text, page text or
  extracts from private drawings; follow CLAUDE.md's copy, clean-up and
  leftover-scan rules.
- Small PRs from feature/pid-* branches into main, one plan step each.
  Sudip merges. Keep the branch rebased; never force-push a branch someone
  else is using.

Order of work (from the plan, section 5)
P1 page content extraction (pagecontent + extraction.rs) -> P2 shapes (needs the
PDFium path functions) -> P3 indexstore -> P4 pidintel phase 1 + pidcheck report
(needs regex, serde, toml, profile #1 and Sudip's sample sets) -> P5 lists to
Excel (needs rust_xlsxwriter) -> P6 text-level revision comparison. P7 (search
panel in the app) waits for SEARCH-1 and is coordinated with the other track.

This session's task: Step 0 for P1 only. Do not write product code yet.
1. Add docs/pid/master-spec.md and docs/pid/plan.md from the two attachments,
   unchanged (docs only, Tier 0), on branch feature/pid-0-plan.
2. Study the engine: how pe_inspect_page loads pages through the page cache,
   how errors and the C ABI are done (boundary, fail, Error), how pdfdocument is
   kept portable, how tests are organised, and what a dense page costs today.
3. Write docs/pid/p1-step0.md:
   - the pagecontent data model (Glyph, Word, TextLine, later Shape);
   - the extraction.rs API, both the Rust API and the C ABI, with how
     ownership and buffers work;
   - how words and lines are grouped (angle, distance, rotated and vertical
     text, characters written one per object);
   - which existing PDFium functions it uses (no new ones in P1);
   - how it shares the PDFium session without slowing the viewer, and what
     must wait for the other track's low-priority lane;
   - the tests: fixtures, a synthetic dense page, and a timing and memory
     report;
   - the files touched, with the shared ones marked;
   - estimates (point and high, in agent days);
   - open questions for Sudip.
4. Hard stop. Report the plan and wait for Sudip's reply before any code.
```

## C. After the first reply

- **Each later step** starts the same way: "Step 0 for P<n>", then a hard stop,
  your reply, implementation, PR, your merge.
- **To keep the two sessions in step,** tell the heavyPDF session when a P&ID PR
  merges that it should know about (for example, extraction.rs is on `main`).
  SEARCH-1 builds on P1 and P3.
- **If usage runs short,** pause this session; the heavyPDF track keeps its dates.
