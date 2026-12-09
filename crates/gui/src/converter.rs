//! The `Converter` QObject exposed to QML.
//!
//! It keeps a queue of PDF files that are converted one after the other with
//! the same options. All PDF work (inspection, preview rendering, structure
//! analysis, conversion) runs on background threads; results are queued back
//! onto the Qt event loop with `CxxQtThread`. Options are saved between runs.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QString, QUrl};
use pdf2word_core::edit::History;
use pdf2word_core::export::OutputFormat;
use pdf2word_core::{CancelToken, ConvertOptions, LayoutMode, OcrMode, Progress};
use serde_json::{json, Value};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
        include!("cxx-qt-lib/qlist.h");
        type QList_QUrl = cxx_qt_lib::QList<QUrl>;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, input_path, cxx_name = "inputPath")]
        #[qproperty(QString, output_path, cxx_name = "outputPath")]
        #[qproperty(QString, output_folder, cxx_name = "outputFolder")]
        #[qproperty(i32, page_count, cxx_name = "pageCount")]
        #[qproperty(QString, document_info, cxx_name = "documentInfo")]
        #[qproperty(i32, scanned_pages, cxx_name = "scannedPages")]
        #[qproperty(i32, preview_page, cxx_name = "previewPage")]
        #[qproperty(QUrl, preview_source, cxx_name = "previewSource")]
        #[qproperty(bool, show_structure, cxx_name = "showStructure")]
        #[qproperty(QString, structure_json, cxx_name = "structureJson")]
        #[qproperty(QString, queue_json, cxx_name = "queueJson")]
        #[qproperty(i32, selected)]
        #[qproperty(i32, pending)]
        #[qproperty(bool, busy)]
        #[qproperty(f64, progress)]
        #[qproperty(QString, status)]
        #[qproperty(QString, log)]
        #[qproperty(QString, last_output, cxx_name = "lastOutput")]
        #[qproperty(i32, layout_mode, cxx_name = "layoutMode")]
        #[qproperty(i32, output_format, cxx_name = "outputFormat")]
        #[qproperty(QString, jobs_json, cxx_name = "jobsJson")]
        #[qproperty(QString, watch_folder, cxx_name = "watchFolder")]
        #[qproperty(bool, watching)]
        #[qproperty(bool, jobs_busy, cxx_name = "jobsBusy")]
        #[qproperty(i32, ocr_mode, cxx_name = "ocrMode")]
        #[qproperty(QString, ocr_language, cxx_name = "ocrLanguage")]
        #[qproperty(i32, ocr_dpi, cxx_name = "ocrDpi")]
        #[qproperty(bool, straighten)]
        #[qproperty(bool, picture_text, cxx_name = "pictureText")]
        #[qproperty(QString, page_range, cxx_name = "pageRange")]
        #[qproperty(QString, password)]
        #[qproperty(bool, extract_images, cxx_name = "extractImages")]
        #[qproperty(bool, vector_figures, cxx_name = "vectorFigures")]
        #[qproperty(bool, vector_shapes, cxx_name = "vectorShapes")]
        #[qproperty(bool, detect_tables, cxx_name = "detectTables")]
        #[qproperty(bool, detect_headings, cxx_name = "detectHeadings")]
        #[qproperty(bool, headers_footers, cxx_name = "headersFooters")]
        #[qproperty(bool, word_lists, cxx_name = "wordLists")]
        #[qproperty(bool, paragraph_styles, cxx_name = "paragraphStyles")]
        #[qproperty(bool, navigation)]
        #[qproperty(bool, comments)]
        #[qproperty(bool, embed_fonts, cxx_name = "embedFonts")]
        #[qproperty(bool, keep_widths, cxx_name = "keepWidths")]
        #[qproperty(QString, ocr_engine, cxx_name = "ocrEngine")]
        /// Named text styles (JSON array of `{name, style, format}`), kept in the settings.
        #[qproperty(QString, text_styles, cxx_name = "textStyles")]
        #[qproperty(QString, comment_author, cxx_name = "commentAuthor")]
        #[qproperty(QString, history_json, cxx_name = "historyJson")]
        #[qproperty(bool, auto_save, cxx_name = "autoSave")]
        #[qproperty(QString, recoverable_json, cxx_name = "recoverableJson")]
        #[qproperty(bool, crashed)]
        #[qproperty(QString, screenshot_path, cxx_name = "screenshotPath")]
        #[qproperty(bool, auto_convert, cxx_name = "autoConvert")]
        #[qproperty(bool, edit_mode, cxx_name = "editMode")]
        #[qproperty(QString, page_text_json, cxx_name = "pageTextJson")]
        #[qproperty(i32, edit_count, cxx_name = "editCount")]
        #[qproperty(i32, redo_count, cxx_name = "redoCount")]
        #[qproperty(bool, edit_busy, cxx_name = "editBusy")]
        #[qproperty(bool, previewing)]
        #[qproperty(bool, ocr_busy, cxx_name = "ocrBusy")]
        #[qproperty(QString, find_json, cxx_name = "findJson")]
        #[qproperty(bool, find_busy, cxx_name = "findBusy")]
        #[qproperty(QString, edit_demo, cxx_name = "editDemo")]
        #[qproperty(QString, doc_status, cxx_name = "docStatus")]
        #[qproperty(QString, glyph_hint, cxx_name = "glyphHint")]
        /// The last comparison: JSON `{"old", "count", "pages": [{"old",
        /// "new", "changes": [{"kind", "old", "new", "boxes", "oldBoxes"}]}]}`
        /// (pages from 1, 0 when the page is only in one file); "{}" for none.
        #[qproperty(QString, compare_json, cxx_name = "compareJson")]
        #[qproperty(bool, compare_busy, cxx_name = "compareBusy")]
        /// What screen readers get from the file: JSON `{"tagged", "title",
        /// "displayTitle", "lang", "pages", "issues": [{"error", "message",
        /// "page", "elem"}], "elements": [{"id", "parent", "depth", "tag",
        /// "role", "alt", "text", "block", "boxes": [[page, x, y, w, h]]}],
        /// "roles"}` (pages from 1); "{}" until read.
        #[qproperty(QString, access_json, cxx_name = "accessJson")]
        #[qproperty(bool, access_busy, cxx_name = "accessBusy")]
        #[qproperty(QString, signatures_json, cxx_name = "signaturesJson")]
        type Converter = super::ConverterRust;
    }

    extern "RustQt" {
        /// Adds one PDF (file dialog, drop, command line) and selects it.
        #[qinvokable]
        #[cxx_name = "openPdf"]
        fn open_pdf(self: Pin<&mut Converter>, url: &QUrl);

        /// Adds several PDFs to the queue.
        #[qinvokable]
        #[cxx_name = "addUrls"]
        fn add_urls(self: Pin<&mut Converter>, urls: &QList_QUrl);

        /// Shows a queued file in the preview.
        #[qinvokable]
        #[cxx_name = "selectItem"]
        fn select_item(self: Pin<&mut Converter>, index: i32);

        #[qinvokable]
        #[cxx_name = "removeItem"]
        fn remove_item(self: Pin<&mut Converter>, index: i32);

        /// Removes every file that is not being converted.
        #[qinvokable]
        #[cxx_name = "clearQueue"]
        fn clear_queue(self: Pin<&mut Converter>);

        /// Sets the selected file's output from a save dialog URL.
        #[qinvokable]
        #[cxx_name = "setOutputUrl"]
        fn set_output_url(self: Pin<&mut Converter>, url: &QUrl);

        /// Sets the selected file's output path (typed in).
        #[qinvokable]
        #[cxx_name = "setOutputText"]
        fn set_output_text(self: Pin<&mut Converter>, text: &QString);

        /// Chooses what conversions write (an index into Word, OpenDocument,
        /// web page, Markdown, e-book, workbook): the outputs take its extension.
        #[qinvokable]
        #[cxx_name = "setFormat"]
        fn set_format(self: Pin<&mut Converter>, index: i32);

        /// Watches a folder: each PDF put there is converted (with the current
        /// settings) once it is completely written. An empty URL stops it.
        #[qinvokable]
        #[cxx_name = "setWatchFolderUrl"]
        fn set_watch_folder_url(self: Pin<&mut Converter>, url: &QUrl);

        /// Looks at the watched folder again (the window calls it every few seconds).
        #[qinvokable]
        #[cxx_name = "pollWatch"]
        fn poll_watch(self: Pin<&mut Converter>);

        /// Converts a job of the jobs list again.
        #[qinvokable]
        #[cxx_name = "retryJob"]
        fn retry_job(self: Pin<&mut Converter>, id: i32);

        /// Takes a job off the list (not one that is running).
        #[qinvokable]
        #[cxx_name = "removeJob"]
        fn remove_job(self: Pin<&mut Converter>, id: i32);

        /// Takes the finished and failed jobs off the list.
        #[qinvokable]
        #[cxx_name = "clearJobs"]
        fn clear_jobs(self: Pin<&mut Converter>);

        /// Puts the documents of the waiting files into this folder (empty URL: next to each PDF).
        #[qinvokable]
        #[cxx_name = "setOutputFolderUrl"]
        fn set_output_folder_url(self: Pin<&mut Converter>, url: &QUrl);

        /// Renders the given (1-based) page into the preview.
        #[qinvokable]
        #[cxx_name = "showPage"]
        fn show_page(self: Pin<&mut Converter>, page: i32);

        /// Shows or hides the detected structure over the preview.
        #[qinvokable]
        #[cxx_name = "setStructureVisible"]
        fn set_structure_visible(self: Pin<&mut Converter>, on: bool);

        /// Converts every waiting (or failed) file in the queue.
        #[qinvokable]
        fn convert(self: Pin<&mut Converter>);

        #[qinvokable]
        fn cancel(self: Pin<&mut Converter>);

        /// URL of the selected file's document (for "Open").
        #[qinvokable]
        #[cxx_name = "outputUrl"]
        fn output_url(self: &Converter) -> QUrl;

        /// URL of the folder containing it.
        #[qinvokable]
        #[cxx_name = "outputFolderUrl"]
        fn output_folder_url(self: &Converter) -> QUrl;

        /// Opens the PDFs passed on the command line (file associations, "Open with…").
        #[qinvokable]
        #[cxx_name = "openFromArguments"]
        fn open_from_arguments(self: Pin<&mut Converter>);

        /// Saves the options for the next start.
        #[qinvokable]
        #[cxx_name = "saveSettings"]
        fn save_settings(self: &Converter);

        /// Shows the page's text runs for editing.
        #[qinvokable]
        #[cxx_name = "enableEditing"]
        fn set_edit_mode_on(self: Pin<&mut Converter>, on: bool);

        /// Changes run `index` (from `pageTextJson`): its text, and its look
        /// from `style` (JSON: bold, italic, size, color "#rrggbb").
        #[qinvokable]
        #[cxx_name = "editRun"]
        fn edit_run(self: Pin<&mut Converter>, index: i32, text: &QString, fit: bool, style: &QString);

        /// Shows what `editRun` would do, without keeping it.
        #[qinvokable]
        #[cxx_name = "previewRun"]
        fn preview_run(self: Pin<&mut Converter>, index: i32, text: &QString, fit: bool, style: &QString);

        /// Rewrites paragraph `index`, wrapping it over as many lines as it
        /// needs; with `flow` what no longer fits moves to the next column and page.
        #[qinvokable]
        #[cxx_name = "editParagraph"]
        fn edit_paragraph(self: Pin<&mut Converter>, index: i32, text: &QString, fit: bool, push_down: bool, flow: bool, extra: &QString);

        #[qinvokable]
        #[cxx_name = "previewParagraph"]
        fn preview_paragraph(self: Pin<&mut Converter>, index: i32, text: &QString, fit: bool, push_down: bool, flow: bool, extra: &QString);

        /// Gives lines (or with `paragraphs`, paragraphs) a look in one step:
        /// JSON array of `{i, style, format}`, `style` as for `editRun`,
        /// `format` as for a paragraph's.
        #[qinvokable]
        #[cxx_name = "applyLooks"]
        fn apply_looks(self: Pin<&mut Converter>, looks: &QString, paragraphs: bool);

        /// Rewrites table cell `index` (cells of all tables in `pageTextJson`, in order).
        #[qinvokable]
        #[cxx_name = "editCell"]
        fn edit_cell(self: Pin<&mut Converter>, index: i32, text: &QString, fit: bool);

        #[qinvokable]
        #[cxx_name = "previewCell"]
        fn preview_cell(self: Pin<&mut Converter>, index: i32, text: &QString, fit: bool);

        /// Back to the page as it is.
        #[qinvokable]
        #[cxx_name = "cancelPreview"]
        fn cancel_preview(self: Pin<&mut Converter>);

        /// Deletes runs (JSON array of indices).
        #[qinvokable]
        #[cxx_name = "deleteItems"]
        fn delete_items(self: Pin<&mut Converter>, indices: &QString);

        /// Moves run `index` by (dx, dy), fractions of the page.
        #[qinvokable]
        #[cxx_name = "moveText"]
        fn move_text(self: Pin<&mut Converter>, index: i32, dx: f64, dy: f64);

        /// Adds text at (x, y), fractions of the page. `style` is JSON:
        /// `family` ("" sans, "serif", "mono" or a font family), `bold`,
        /// `italic`, `underline`, `strike`, `color` "#rrggbb", and for a text
        /// box `width` (fraction of the page) and `align`.
        #[qinvokable]
        #[cxx_name = "insertText"]
        fn insert_text(self: Pin<&mut Converter>, x: f64, y: f64, text: &QString, size: f64, style: &QString);

        /// Adds text flowing through linked boxes: `frames` is JSON
        /// `[{page, x, y, w, h}]` (pages from 0, fractions of the page),
        /// `style` as for `insertText`. With `paragraph` ≥ 0 that paragraph
        /// of the page is taken off, and `text` flows from its box on.
        #[qinvokable]
        #[cxx_name = "insertStory"]
        fn insert_story(self: Pin<&mut Converter>, frames: &QString, text: &QString, size: f64, style: &QString, paragraph: i32);

        /// Moves the runs with these indices (JSON array) by (dx, dy), fractions of the page.
        #[qinvokable]
        #[cxx_name = "moveItems"]
        fn move_items(self: Pin<&mut Converter>, indices: &QString, dx: f64, dy: f64);

        /// Sets the text or value of form field / free-text annotation `index` of the page.
        #[qinvokable]
        #[cxx_name = "setAnnotation"]
        fn set_annotation(self: Pin<&mut Converter>, index: i32, text: &QString);

        /// Joins the paragraphs (or makes one paragraph of the lines) with
        /// these indices (JSON array).
        #[qinvokable]
        #[cxx_name = "joinItems"]
        fn join_items(self: Pin<&mut Converter>, indices: &QString, paragraphs: bool);

        /// Checks the spelling of the document (results in `findJson`, with suggestions).
        #[qinvokable]
        #[cxx_name = "checkSpelling"]
        fn check_spelling(self: Pin<&mut Converter>);

        /// The words of `text` (being typed) the dictionary does not know:
        /// JSON array of `[start, end]` in UTF-16 positions.
        #[qinvokable]
        #[cxx_name = "spellMarks"]
        fn spell_marks(self: Pin<&mut Converter>, text: &QString) -> QString;

        /// Words the dictionary suggests instead of `word` (JSON array).
        #[qinvokable]
        #[cxx_name = "spellSuggest"]
        fn spell_suggest(self: Pin<&mut Converter>, word: &QString) -> QString;

        /// Stops marking `word` in this session, or (`remember`) adds it
        /// to the user's dictionary.
        #[qinvokable]
        #[cxx_name = "spellAccept"]
        fn spell_accept(self: Pin<&mut Converter>, word: &QString, remember: bool);

        /// Says which characters of `text` the font of run `index` lacks (in `glyphHint`).
        #[qinvokable]
        #[cxx_name = "checkGlyphs"]
        fn check_glyphs(self: Pin<&mut Converter>, index: i32, text: &QString);

        /// Adds pieces of text (JSON array of `{x, y, text, size, style}`) in one step.
        #[qinvokable]
        #[cxx_name = "insertItems"]
        fn insert_items(self: Pin<&mut Converter>, items: &QString);

        /// Searches the document (results in `findJson`).
        #[qinvokable]
        #[cxx_name = "findText"]
        fn find_text(self: Pin<&mut Converter>, query: &QString, match_case: bool, whole_word: bool, options: &QString);

        /// Stops the search under way, keeping the matches found so far.
        #[qinvokable]
        #[cxx_name = "stopFind"]
        fn stop_find(self: Pin<&mut Converter>);

        /// Replaces the found matches with these indices (JSON array).
        #[qinvokable]
        #[cxx_name = "replaceFound"]
        fn replace_found(self: Pin<&mut Converter>, indices: &QString, replacement: &QString, style: &QString);

        /// Recognises letters drawn as outlines on the page (OCR) so they can be edited.
        #[qinvokable]
        #[cxx_name = "recognizeOutlined"]
        fn recognize_outlined(self: Pin<&mut Converter>);

        /// Takes back the last edit of the selected file.
        #[qinvokable]
        #[cxx_name = "undoEdit"]
        fn undo_edit(self: Pin<&mut Converter>);

        #[qinvokable]
        #[cxx_name = "redoEdit"]
        fn redo_edit(self: Pin<&mut Converter>);

        /// Changes the current page: "rotate-left", "rotate-right", "delete",
        /// "move-earlier", "move-later", "insert-blank".
        #[qinvokable]
        #[cxx_name = "pageOp"]
        fn page_op(self: Pin<&mut Converter>, kind: &QString);

        /// Inserts the pages of another PDF after the current page.
        #[qinvokable]
        #[cxx_name = "insertPdf"]
        fn insert_pdf(self: Pin<&mut Converter>, url: &QUrl);

        /// Writes pages (e.g. "1-3,7") of the selected file to a new PDF.
        #[qinvokable]
        #[cxx_name = "extractPages"]
        fn extract_pages(self: Pin<&mut Converter>, spec: &QString, url: &QUrl);

        /// Splits the selected file into PDFs of `every` pages in a folder.
        #[qinvokable]
        #[cxx_name = "splitPdf"]
        fn split_pdf(self: Pin<&mut Converter>, every: i32, folder: &QUrl);

        /// Joins all listed files (with their edits) into one PDF and adds it to the list.
        #[qinvokable]
        #[cxx_name = "mergeFiles"]
        fn merge_files(self: Pin<&mut Converter>, url: &QUrl);

        /// Permanently removes everything in a box (fractions of the page) and blacks it out.
        #[qinvokable]
        #[cxx_name = "redactArea"]
        fn redact_area(self: Pin<&mut Converter>, x: f64, y: f64, w: f64, h: f64);

        /// Redacts the found matches with these indices (JSON array).
        #[qinvokable]
        #[cxx_name = "redactFound"]
        fn redact_found(self: Pin<&mut Converter>, indices: &QString);

        /// Deletes picture `index` (from `pageTextJson`).
        #[qinvokable]
        #[cxx_name = "deleteImage"]
        fn delete_image(self: Pin<&mut Converter>, index: i32);

        /// Moves/resizes picture `index` into a box (fractions of the page).
        #[qinvokable]
        #[cxx_name = "placeImage"]
        fn place_image(self: Pin<&mut Converter>, index: i32, x: f64, y: f64, w: f64, h: f64);

        /// Crops, turns, mirrors or fades picture `index`: JSON `{"crop":
        /// [left, top, right, bottom]}` (shares of its size), `{"rotate": n}`
        /// (quarter turns clockwise), `{"flip": "h" | "v"}` or `{"opacity": v}`.
        #[qinvokable]
        #[cxx_name = "changeImage"]
        fn change_image(self: Pin<&mut Converter>, index: i32, change: &QString);

        /// Changes shape `index` of the page: JSON `{"delete": true}`,
        /// `{"dx", "dy"}` (fractions of the page) or `{"fill", "stroke"}`
        /// ("#rrggbb", or "none") and `{"width"}` in points.
        #[qinvokable]
        #[cxx_name = "changeShape"]
        fn change_shape(self: Pin<&mut Converter>, index: i32, change: &QString);

        /// Draws a shape ("rectangle", "ellipse", "line", "arrow") in a box
        /// (fractions of the page; a line goes from (x, y) to (x+w, y+h)).
        /// `style`: JSON `{"fill", "stroke", "width"}`.
        #[qinvokable]
        #[cxx_name = "insertShape"]
        fn insert_shape(self: Pin<&mut Converter>, kind: &QString, x: f64, y: f64, w: f64, h: f64, style: &QString);

        /// Adds a link over a box (fractions of the page) to `target`: a page
        /// number, or a web or e-mail address.
        #[qinvokable]
        #[cxx_name = "addLink"]
        fn add_link(self: Pin<&mut Converter>, x: f64, y: f64, w: f64, h: f64, target: &QString);

        /// Adds a sticky note with its corner at (x, y) (fractions of the page).
        #[qinvokable]
        #[cxx_name = "addNote"]
        fn add_note(self: Pin<&mut Converter>, x: f64, y: f64, text: &QString, color: &QString);

        /// Marks text: `kind` "highlight", "underline", "strikeout" or
        /// "squiggly"; `boxes`: JSON list of `[x, y, w, h]` (one per line).
        #[qinvokable]
        #[cxx_name = "markText"]
        fn mark_text(self: Pin<&mut Converter>, kind: &QString, boxes: &QString, text: &QString, color: &QString);

        /// Changes comment `annot`: JSON `{"text"}`, `{"reply"}`, `{"state":
        /// "Accepted"|"Rejected"|"Cancelled"|"Completed"|"None"}`, `{"color"}`
        /// or `{"delete": true}`.
        #[qinvokable]
        #[cxx_name = "changeComment"]
        fn change_comment(self: Pin<&mut Converter>, annot: i32, change: &QString);

        /// Writes a summary of the document's comments to a text file.
        #[qinvokable]
        #[cxx_name = "exportComments"]
        fn export_comments(self: Pin<&mut Converter>, url: &QUrl);

        /// Reads the accessibility of the selected file into [`accessJson`].
        #[qinvokable]
        #[cxx_name = "refreshAccess"]
        fn refresh_access(self: Pin<&mut Converter>);

        /// Changes the file's accessibility: a JSON array of `{"title"}`,
        /// `{"lang"}`, `{"elem", "role"}`, `{"elem", "alt"}` or `{"elem",
        /// "target", "after"}` (moves a tag in the reading order).
        #[qinvokable]
        #[cxx_name = "changeAccess"]
        fn change_access(self: Pin<&mut Converter>, changes: &QString);

        /// Fixes what PDF/UA-1 asks that needs no person and, if nothing is
        /// left, marks the file as PDF/UA-1 (a new version).
        #[qinvokable]
        #[cxx_name = "markPdfua"]
        fn mark_pdfua(self: Pin<&mut Converter>);

        /// Checks the selected file's digital signatures into [`signaturesJson`].
        #[qinvokable]
        #[cxx_name = "refreshSignatures"]
        fn refresh_signatures(self: Pin<&mut Converter>);

        /// Signs the selected file (a new version) with the key and
        /// certificate of a PKCS #12 file. `details`: JSON `{"reason",
        /// "location", "page", "box": [x, y, w, h]}`; with a page (from 1)
        /// it is shown there in the box (fractions from the top left).
        #[qinvokable]
        #[cxx_name = "signPdf"]
        fn sign_pdf(self: Pin<&mut Converter>, certificate: &QUrl, password: &QString, details: &QString);

        /// Adds a form field: JSON `{"kind": "text"|"check"|"radio"|"combo"|
        /// "list"|"signature", "name", "page" (from 1), "x", "y", "w", "h"
        /// (fractions of the page), "tooltip", "value", "options": [..],
        /// "export", "multiline", "required", "readOnly", "editable"}`.
        #[qinvokable]
        #[cxx_name = "addFormField"]
        fn add_form_field(self: Pin<&mut Converter>, spec: &QString);

        /// Makes the file smaller (a new version): "lossless", "medium" or "strong".
        #[qinvokable]
        #[cxx_name = "shrinkPdf"]
        fn shrink_pdf(self: Pin<&mut Converter>, level: &QString);

        /// Tags an untagged file (language: e.g. "en-US", or empty).
        #[qinvokable]
        #[cxx_name = "autoTag"]
        fn auto_tag(self: Pin<&mut Converter>, language: &QString);

        /// Makes the scanned pages of the selected file searchable: an
        /// invisible OCR text layer over the scan (language: Tesseract
        /// languages, or empty to detect them).
        #[qinvokable]
        #[cxx_name = "makeSearchable"]
        fn make_searchable(self: Pin<&mut Converter>, language: &QString);

        /// Compares another PDF (the older one) with the selected file as it
        /// is now: [`compareJson`] lists what changed.
        #[qinvokable]
        #[cxx_name = "compareWith"]
        fn compare_with(self: Pin<&mut Converter>, url: &QUrl);

        /// Compares the selected file as it was opened with how it is now.
        #[qinvokable]
        #[cxx_name = "compareWithOriginal"]
        fn compare_with_original(self: Pin<&mut Converter>);

        /// Forgets the comparison.
        #[qinvokable]
        #[cxx_name = "clearComparison"]
        fn clear_comparison(self: Pin<&mut Converter>);

        /// Writes the comparison as text.
        #[qinvokable]
        #[cxx_name = "saveComparison"]
        fn save_comparison(self: Pin<&mut Converter>, url: &QUrl);

        /// Writes a copy of the newer file with the changes marked as comments.
        #[qinvokable]
        #[cxx_name = "exportComparison"]
        fn export_comparison(self: Pin<&mut Converter>, url: &QUrl);

        /// Adds headers, footers, page and Bates numbers and a watermark to
        /// the pages. `spec`: JSON `{"header": [left, centre, right],
        /// "footer": [...], "size", "margin", "color", "pages" ("1-3, 7"; empty
        /// for all), "first", "bates": {"prefix", "suffix", "start", "digits"},
        /// "watermark": {"text", "size", "color", "opacity", "angle", "behind"}}`.
        #[qinvokable]
        #[cxx_name = "addPageMarks"]
        fn add_page_marks(self: Pin<&mut Converter>, spec: &QString);

        /// Sends link `annot` (its index among the page's annotations) to
        /// `target` (as for `addLink`), or removes it when `target` is empty.
        #[qinvokable]
        #[cxx_name = "setLink"]
        fn set_link(self: Pin<&mut Converter>, annot: i32, target: &QString);

        /// Shows another picture file in place of picture `index`.
        #[qinvokable]
        #[cxx_name = "replaceImage"]
        fn replace_image(self: Pin<&mut Converter>, index: i32, url: &QUrl);

        /// Adds a picture file in the middle of the page.
        #[qinvokable]
        #[cxx_name = "insertImage"]
        fn insert_image(self: Pin<&mut Converter>, url: &QUrl);

        /// Number of files with edits that were not saved as PDF.
        #[qinvokable]
        #[cxx_name = "unsavedFiles"]
        fn unsaved_files(self: &Converter) -> i32;

        /// Saves every edited file as `<name>-edited.pdf` in a folder.
        #[qinvokable]
        #[cxx_name = "saveAllEdited"]
        fn save_all_edited(self: Pin<&mut Converter>, folder: &QUrl);

        /// Forgets the edits of every file.
        #[qinvokable]
        #[cxx_name = "discardAllEdits"]
        fn discard_all_edits(self: Pin<&mut Converter>);

        /// Saves the selected file's edited PDF.
        #[qinvokable]
        #[cxx_name = "saveEditedPdf"]
        fn save_edited_pdf(self: Pin<&mut Converter>, url: &QUrl);

        /// Goes to the version of the selected file with `applied` edits
        /// applied (0: as it was opened), undoing or redoing in one step.
        #[qinvokable]
        #[cxx_name = "goToVersion"]
        fn go_to_version(self: Pin<&mut Converter>, applied: i32);

        /// Opens files with edits left from earlier runs (`paths`: JSON list),
        /// with their edits.
        #[qinvokable]
        #[cxx_name = "recoverFiles"]
        fn recover_files(self: Pin<&mut Converter>, paths: &QString);

        /// Forgets the edits left from earlier runs for `paths` (JSON list).
        #[qinvokable]
        #[cxx_name = "discardRecoverable"]
        fn discard_recoverable(self: Pin<&mut Converter>, paths: &QString);

        /// Looks again for files with edits left from earlier runs.
        #[qinvokable]
        #[cxx_name = "refreshRecoverable"]
        fn refresh_recoverable(self: Pin<&mut Converter>);

        #[qsignal]
        fn finished(self: Pin<&mut Converter>, success: bool, message: QString);
    }

    impl cxx_qt::Threading for Converter {}
}

/// A conversion of the jobs list: from the list of files or from a
/// watched folder.
#[derive(Clone, Debug)]
struct Job {
    id: u64,
    input: PathBuf,
    output: PathBuf,
    format: OutputFormat,
    /// It came from the watched folder.
    watched: bool,
    status: ItemStatus,
    /// When it was added or started (seconds since 1970).
    time: i64,
    seconds: f32,
    message: String,
}

impl Job {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "input": self.input.display().to_string(),
            "output": self.output.display().to_string(),
            "outputName": self.output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "format": self.format.extension(),
            "source": if self.watched { "watch" } else { "list" },
            "status": match self.status {
                ItemStatus::Waiting => "waiting",
                ItemStatus::Converting => "converting",
                ItemStatus::Done => "done",
                ItemStatus::Failed => "failed",
            },
            "time": self.time,
            "seconds": self.seconds,
            "message": self.message,
        })
    }

    fn from_json(v: &Value) -> Option<Job> {
        let st = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let status = match st("status").as_str() {
            "done" => ItemStatus::Done,
            "failed" => ItemStatus::Failed,
            // A job cut short when the app closed.
            _ => ItemStatus::Failed,
        };
        let interrupted = !matches!(st("status").as_str(), "done" | "failed");
        Some(Job {
            id: v.get("id")?.as_u64()?,
            input: PathBuf::from(st("input")),
            output: PathBuf::from(st("output")),
            format: st("format").parse().unwrap_or_default(),
            watched: st("source") == "watch",
            status,
            time: v.get("time").and_then(Value::as_i64).unwrap_or(0),
            seconds: v.get("seconds").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            message: if interrupted { "Interrupted when the app closed".into() } else { st("message") },
        })
    }
}

/// Seconds since 1970 (SOURCE_DATE_EPOCH when it is set, for screenshots).
fn now_secs() -> i64 {
    std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0))
}

fn jobs_file() -> Option<PathBuf> {
    data_dir().map(|d| d.join("jobs.json"))
}

/// The jobs of earlier runs (the latest 200).
fn load_jobs() -> Vec<Job> {
    let Some(text) = jobs_file().and_then(|p| std::fs::read_to_string(p).ok()) else { return Vec::new() };
    serde_json::from_str::<Value>(&text).ok().and_then(|v| v.as_array().map(|a| a.iter().filter_map(Job::from_json).collect())).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ItemStatus {
    Waiting,
    Converting,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
struct QueueItem {
    input: PathBuf,
    output: PathBuf,
    /// The output was chosen by hand (not derived from the output folder).
    custom_output: bool,
    status: ItemStatus,
    progress: f64,
    message: String,
    /// The edited versions of the PDF (each kept as the bytes its edit
    /// appended), for undo and redo.
    history: History,
    /// The current version was saved as a PDF.
    saved: Option<PathBuf>,
    /// Where the PDF was last saved (autosave writes there).
    saved_to: Option<PathBuf>,
}

impl QueueItem {
    /// The PDF as it is now (with the user's text edits).
    fn source(&self) -> PathBuf {
        self.history.current()
    }

    /// Number of edits that can be undone.
    fn edits(&self) -> usize {
        self.history.undo_count()
    }

    fn discard_versions(&mut self) {
        self.history.clear();
        let _ = std::fs::remove_dir_all(history_dir(&self.input));
    }

    /// Records the versions so that they come back when the file is opened again.
    fn save_session(&self) {
        let dir = history_dir(&self.input);
        if self.history.undo_count() == 0 && self.history.redo_count() == 0 {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let (size, mtime) = file_stamp(&self.input).unwrap_or((0, 0));
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        let v = json!({ "input": self.input.to_string_lossy(), "size": size, "mtime": mtime,
            "saved": self.saved.as_deref().and_then(name), "savedTo": self.saved_to.as_ref().map(|p| p.to_string_lossy()) });
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("session.json"), v.to_string());
        let _ = self.history.save();
    }
}

pub struct ConverterRust {
    input_path: QString,
    output_path: QString,
    output_folder: QString,
    page_count: i32,
    document_info: QString,
    scanned_pages: i32,
    preview_page: i32,
    preview_source: QUrl,
    show_structure: bool,
    structure_json: QString,
    queue_json: QString,
    selected: i32,
    pending: i32,
    busy: bool,
    progress: f64,
    status: QString,
    log: QString,
    last_output: QString,
    layout_mode: i32,
    output_format: i32,
    jobs_json: QString,
    watch_folder: QString,
    watching: bool,
    jobs_busy: bool,
    ocr_mode: i32,
    ocr_language: QString,
    ocr_dpi: i32,
    straighten: bool,
    picture_text: bool,
    page_range: QString,
    password: QString,
    extract_images: bool,
    vector_figures: bool,
    vector_shapes: bool,
    detect_tables: bool,
    detect_headings: bool,
    headers_footers: bool,
    word_lists: bool,
    paragraph_styles: bool,
    navigation: bool,
    comments: bool,
    embed_fonts: bool,
    keep_widths: bool,
    ocr_engine: QString,
    text_styles: QString,
    comment_author: QString,
    history_json: QString,
    auto_save: bool,
    /// Files with edits not saved as PDFs, left by earlier runs (JSON list).
    recoverable_json: QString,
    /// The last run did not end properly.
    crashed: bool,
    screenshot_path: QString,
    auto_convert: bool,
    edit_mode: bool,
    page_text_json: QString,
    edit_count: i32,
    redo_count: i32,
    edit_busy: bool,
    previewing: bool,
    ocr_busy: bool,
    find_json: QString,
    find_busy: bool,
    edit_demo: QString,
    doc_status: QString,
    glyph_hint: QString,

    queue: Vec<QueueItem>,
    cancel: Option<CancelToken>,
    /// Stops the search under way.
    find_cancel: Option<CancelToken>,
    /// Text of the previewed page (`page_text_json`): runs, then runs recognised in outlines.
    page_text: Option<pdf2word_core::edit::PageText>,
    outlined: Vec<pdf2word_core::edit::TextItem>,
    /// Form fields and free-text annotations of the previewed page.
    annots: Vec<pdf2word_core::edit::AnnotItem>,
    /// Links of the page shown.
    links: Vec<pdf2word_core::edit::LinkItem>,
    page_comments: Vec<pdf2word_core::edit::CommentItem>,
    /// The last comparison, the newer file it was made with, and the older one's name.
    comparison: Option<(pdf2word_core::edit::Comparison, PathBuf, String)>,
    compare_json: QString,
    compare_busy: bool,
    access_json: QString,
    access_busy: bool,
    signatures_json: QString,
    /// Notes of the edit shown as a preview (kept when it is applied).
    preview_notes: Vec<String>,
    /// Spell checker for text being typed, loaded on first use.
    speller: Option<pdf2word_core::edit::Speller>,
    /// Language of the shown page's text, for short pieces being typed.
    page_lang: Option<String>,
    /// Pages whose outlines are recognised (file, page).
    ocr_pages: std::collections::HashSet<(PathBuf, i32)>,
    /// Of those, the scanned pages: they stay scans once lines are edited.
    scan_pages: std::collections::HashSet<(PathBuf, i32)>,
    /// Search results and the version they were found in.
    matches: Vec<pdf2word_core::edit::Match>,
    matches_source: PathBuf,
    /// An edit shown as a preview: its request, result file and the version it applies to.
    preview_edit: Option<(String, PathBuf, PathBuf)>,
    /// A preview asked for while another edit was running.
    queued_preview: Option<(String, String, EditJob)>,
    /// Page to show after the running edit (1-based), e.g. after moving a page.
    goto_after_edit: Option<i32>,
    /// Incremented for every preview render, so that stale results are dropped.
    render_gen: u64,
    jobs: Vec<Job>,
    next_job: u64,
    watcher: Option<pdf2word_core::batch::Watcher>,
}

impl Drop for ConverterRust {
    fn drop(&mut self) {
        // Edited versions stay in their sessions (restored when the file is
        // opened again); only an unused preview is removed.
        if let Some((_, path, _)) = self.preview_edit.take() {
            let _ = std::fs::remove_file(path);
        }
        release_run_lock();
    }
}

const EMPTY_INFO: &str = "Drop PDF files here or click “Open PDF…”";

/// Where the options are kept between runs.
fn settings_file() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join("pdf2word").join("settings.json"))
}

/// Where the edited versions of a PDF are kept between runs.
fn session_dir(input: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA")).map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    }?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    input.to_string_lossy().hash(&mut h);
    Some(base.join("pdf2word").join("sessions").join(format!("{:016x}", h.finish())))
}

/// Size and modification time of a file (to tell whether it changed).
fn file_stamp(p: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((m.len(), t))
}

/// Where the versions of `input` are kept (its session folder, or a
/// temporary folder when there is no place for sessions).
fn history_dir(input: &Path) -> PathBuf {
    session_dir(input).unwrap_or_else(|| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        input.to_string_lossy().hash(&mut h);
        std::env::temp_dir().join(format!("pdf2word-history-{:016x}", h.finish()))
    })
}

/// The folder of this program's data (sessions, the run lock).
fn data_dir() -> Option<PathBuf> {
    session_dir(Path::new("")).and_then(|d| d.parent().and_then(Path::parent).map(Path::to_path_buf))
}

/// The file that says a run is going on (its process id).
fn run_lock_file() -> Option<PathBuf> {
    data_dir().map(|d| d.join("running.lock"))
}

/// Whether process `pid` is running.
fn process_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        Path::new(&format!("/proc/{pid}")).exists()
    } else if cfg!(windows) {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
    } else {
        std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success())
    }
}

/// Marks this run as going on. True when the last run ended without
/// removing its mark (it crashed or was killed).
fn take_run_lock() -> bool {
    let Some(lock) = run_lock_file() else { return false };
    let crashed = std::fs::read_to_string(&lock).ok().and_then(|t| t.trim().parse::<u32>().ok()).is_some_and(|pid| pid != std::process::id() && !process_alive(pid));
    // Another run still going on keeps its mark.
    let other = std::fs::read_to_string(&lock).ok().and_then(|t| t.trim().parse::<u32>().ok()).is_some_and(|pid| pid != std::process::id() && process_alive(pid));
    if !other {
        let _ = lock.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(&lock, std::process::id().to_string());
    }
    crashed
}

/// Removes this run's mark (when the program closes normally).
pub fn release_run_lock() {
    if let Some(lock) = run_lock_file() {
        if std::fs::read_to_string(&lock).is_ok_and(|t| t.trim() == std::process::id().to_string()) {
            let _ = std::fs::remove_file(lock);
        }
    }
}

/// Files with edits that were not saved as PDFs, kept in sessions from
/// earlier runs (not those in `open`): `[{path, name, edits, when}]`.
fn recoverable_sessions(open: &[PathBuf]) -> Value {
    let Some(dir) = data_dir().map(|d| d.join("sessions")) else { return json!([]) };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let d = entry.path();
        let Some(v) = std::fs::read_to_string(d.join("session.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        let Some(input) = v.get("input").and_then(Value::as_str).map(PathBuf::from) else { continue };
        if open.contains(&input) || !input.is_file() {
            continue;
        }
        let same = file_stamp(&input).is_some_and(|(size, mtime)| v.get("size").and_then(Value::as_u64) == Some(size) && v.get("mtime").and_then(Value::as_u64) == Some(mtime));
        let Some(h) = History::load(&input, &d).filter(|_| same) else { continue };
        let current = h.current().file_name().map(|n| n.to_string_lossy().into_owned());
        if h.undo_count() == 0 || v.get("saved").and_then(Value::as_str) == current.as_deref() {
            continue;
        }
        let when = h.steps().iter().filter(|s| s.done).map(|s| s.time).max().unwrap_or(0);
        out.push(json!({ "path": input.to_string_lossy(), "name": input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "edits": h.undo_count(), "when": when }));
    }
    out.sort_by_key(|v| std::cmp::Reverse(v.get("when").and_then(Value::as_u64).unwrap_or(0)));
    Value::Array(out)
}

/// The versions kept for `input`, when the file has not changed since.
fn load_session(input: &Path) -> History {
    let dir = history_dir(input);
    let fresh = History::new(input, &dir);
    let Some(v) = std::fs::read_to_string(dir.join("session.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return fresh };
    let same = file_stamp(input).is_some_and(|(size, mtime)| v.get("size").and_then(Value::as_u64) == Some(size) && v.get("mtime").and_then(Value::as_u64) == Some(mtime));
    if !same {
        let _ = std::fs::remove_dir_all(&dir);
        return fresh;
    }
    if let Some(h) = History::load(input, &dir) {
        return h;
    }
    // Sessions of earlier releases: whole copies of each version.
    let paths = |k: &str| -> Vec<PathBuf> {
        v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(PathBuf::from).filter(|p| p.is_file()).collect()).unwrap_or_default()
    };
    let (versions, redo) = (paths("versions"), paths("redo"));
    let mut h = fresh;
    for p in versions.iter().chain(redo.iter().rev()) {
        if h.commit(p).is_err() {
            break;
        }
    }
    for _ in 0..redo.len() {
        let _ = h.undo();
    }
    h
}

impl Default for ConverterRust {
    fn default() -> Self {
        let mut s = Self {
            input_path: QString::default(),
            output_path: QString::default(),
            output_folder: QString::default(),
            page_count: 0,
            document_info: QString::from(EMPTY_INFO),
            scanned_pages: 0,
            preview_page: 1,
            preview_source: QUrl::default(),
            show_structure: false,
            structure_json: QString::from("[]"),
            queue_json: QString::from("[]"),
            selected: -1,
            pending: 0,
            busy: false,
            progress: 0.0,
            status: QString::from("Ready"),
            log: QString::default(),
            last_output: QString::default(),
            layout_mode: 0,
            output_format: 0,
            jobs_json: QString::from("[]"),
            watch_folder: QString::default(),
            watching: false,
            jobs_busy: false,
            ocr_mode: 0,
            ocr_language: QString::from("auto"),
            ocr_dpi: 300,
            straighten: true,
            picture_text: true,
            page_range: QString::default(),
            password: QString::default(),
            extract_images: true,
            vector_figures: true,
            vector_shapes: true,
            detect_tables: true,
            detect_headings: true,
            headers_footers: true,
            word_lists: true,
            paragraph_styles: true,
            navigation: true,
            comments: true,
            embed_fonts: true,
            keep_widths: true,
            ocr_engine: QString::from(&format!("Tesseract {}", pdf2word_core::ocr_version())),
            text_styles: QString::from("[]"),
            comment_author: QString::from(&std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()),
            history_json: QString::from("[]"),
            auto_save: false,
            crashed: take_run_lock(),
            recoverable_json: QString::from(&recoverable_sessions(&[]).to_string()),
            screenshot_path: QString::from(&std::env::var("PDF2WORD_SCREENSHOT").unwrap_or_default()),
            auto_convert: std::env::var_os("PDF2WORD_AUTOCONVERT").is_some(),
            edit_mode: false,
            page_text_json: QString::from("{}"),
            edit_count: 0,
            redo_count: 0,
            edit_busy: false,
            previewing: false,
            ocr_busy: false,
            find_json: QString::from("[]"),
            find_busy: false,
            edit_demo: QString::from(&std::env::var("PDF2WORD_EDIT_DEMO").unwrap_or_default()),
            doc_status: QString::from("{}"),
            glyph_hint: QString::default(),
            queue: Vec::new(),
            cancel: None,
            find_cancel: None,
            page_text: None,
            outlined: Vec::new(),
            ocr_pages: Default::default(),
            scan_pages: Default::default(),
            matches: Vec::new(),
            matches_source: PathBuf::new(),
            preview_edit: None,
            annots: Vec::new(),
            links: Vec::new(),
            page_comments: Vec::new(),
            comparison: None,
            compare_json: QString::from("{}"),
            compare_busy: false,
            access_json: QString::from("{}"),
            access_busy: false,
            signatures_json: QString::from("[]"),
            preview_notes: Vec::new(),
            speller: None,
            page_lang: None,
            queued_preview: None,
            goto_after_edit: None,
            render_gen: 0,
            jobs: Vec::new(),
            next_job: 1,
            watcher: None,
        };
        if let Some(v) = settings_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            s.apply_settings(&v);
        }
        s.jobs = load_jobs();
        s.next_job = s.jobs.iter().map(|j| j.id + 1).max().unwrap_or(1);
        s.jobs_json = QString::from(&Value::Array(s.jobs.iter().map(Job::json).collect()).to_string());
        // PDF2WORD_AUTOCONVERT=epub (or another format) converts to that format.
        if let Some(f) = std::env::var("PDF2WORD_AUTOCONVERT").ok().and_then(|f| f.parse::<OutputFormat>().ok()) {
            s.output_format = format_index(f);
        }
        s
    }
}

impl ConverterRust {
    fn settings_json(&self) -> Value {
        json!({
            "layoutMode": self.layout_mode,
            "outputFormat": self.output_format,
            "ocrMode": self.ocr_mode,
            "ocrLanguage": self.ocr_language.to_string(),
            "ocrDpi": self.ocr_dpi,
            "straighten": self.straighten,
            "pictureText": self.picture_text,
            "extractImages": self.extract_images,
            "vectorFigures": self.vector_figures,
            "vectorShapes": self.vector_shapes,
            "detectTables": self.detect_tables,
            "detectHeadings": self.detect_headings,
            "headersFooters": self.headers_footers,
            "wordLists": self.word_lists,
            "paragraphStyles": self.paragraph_styles,
            "navigation": self.navigation,
            "comments": self.comments,
            "embedFonts": self.embed_fonts,
            "keepWidths": self.keep_widths,
            "outputFolder": self.output_folder.to_string(),
            "showStructure": self.show_structure,
            "commentAuthor": self.comment_author.to_string(),
            "autoSave": self.auto_save,
            "textStyles": serde_json::from_str::<Value>(&self.text_styles.to_string()).unwrap_or(json!([])),
        })
    }

    fn apply_settings(&mut self, v: &Value) {
        let b = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
        let i = |k: &str, d: i32| v.get(k).and_then(Value::as_i64).map(|x| x as i32).unwrap_or(d);
        let st = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        if let Some(a) = st("commentAuthor").filter(|a| !a.trim().is_empty()) {
            self.comment_author = QString::from(&a);
        }
        if let Some(styles) = v.get("textStyles").filter(|s| s.is_array()) {
            self.text_styles = QString::from(&styles.to_string());
        }
        self.layout_mode = i("layoutMode", self.layout_mode).clamp(0, 2);
        self.output_format = i("outputFormat", self.output_format).clamp(0, OutputFormat::ALL.len() as i32 - 1);
        self.ocr_mode = i("ocrMode", self.ocr_mode).clamp(0, 2);
        if let Some(l) = st("ocrLanguage").filter(|l| !l.trim().is_empty()) {
            self.ocr_language = QString::from(&l);
        }
        self.ocr_dpi = i("ocrDpi", self.ocr_dpi).clamp(100, 600);
        self.straighten = b("straighten", self.straighten);
        self.picture_text = b("pictureText", self.picture_text);
        self.extract_images = b("extractImages", self.extract_images);
        self.vector_figures = b("vectorFigures", self.vector_figures);
        self.vector_shapes = b("vectorShapes", self.vector_shapes);
        self.detect_tables = b("detectTables", self.detect_tables);
        self.detect_headings = b("detectHeadings", self.detect_headings);
        self.headers_footers = b("headersFooters", self.headers_footers);
        self.word_lists = b("wordLists", self.word_lists);
        self.paragraph_styles = b("paragraphStyles", self.paragraph_styles);
        self.navigation = b("navigation", self.navigation);
        self.comments = b("comments", self.comments);
        self.embed_fonts = b("embedFonts", self.embed_fonts);
        self.keep_widths = b("keepWidths", self.keep_widths);
        self.show_structure = b("showStructure", self.show_structure);
        self.auto_save = b("autoSave", self.auto_save);
        if let Some(f) = st("outputFolder").filter(|f| Path::new(f).is_dir()) {
            self.output_folder = QString::from(&f);
        }
    }
}

static PREVIEW_COUNTER: AtomicU64 = AtomicU64::new(0);

/// An edit of a PDF: (source, password, output) → (changes made, notes for the user).
type EditJob = Box<dyn FnOnce(&Path, Option<&str>, &Path) -> anyhow::Result<(usize, Vec<String>)> + Send>;

/// Shows matches in the find dialog (`findJson`) and keeps them for replacing.
fn show_matches(mut obj: Pin<&mut qobject::Converter>, matches: Vec<pdf2word_core::edit::Match>, source: PathBuf) {
    let v: Vec<Value> = matches
        .iter()
        .enumerate()
        .map(|(i, m)| json!({ "i": i, "page": m.page + 1, "before": m.before, "found": m.found, "after": m.after }))
        .collect();
    obj.as_mut().rust_mut().matches = matches;
    obj.as_mut().rust_mut().matches_source = source;
    obj.as_mut().set_find_json(QString::from(&Value::Array(v).to_string()));
}

fn opt_string(s: &QString) -> Option<String> {
    let s = s.to_string();
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Accessibility for QML.
/// The signatures for QML: one object each.
fn signatures_json(list: &[pdf2word_core::edit::SignatureCheck]) -> Value {
    Value::Array(
        list.iter()
            .map(|c| {
                let cert = c.certificate.clone().unwrap_or_default();
                json!({
                    "field": c.field,
                    "page": c.page.map(|p| p as i64 + 1).unwrap_or(0),
                    "signer": c.signer,
                    "time": c.time,
                    "reason": c.reason,
                    "location": c.location,
                    "valid": c.valid(),
                    "wholeFile": c.covers_whole,
                    "laterUpdates": c.later_updates,
                    "problem": c.problem.clone().unwrap_or_default(),
                    "summary": c.summary(),
                    "issuer": cert.issuer,
                    "organization": cert.organization,
                    "validFrom": cert.not_before,
                    "validTo": cert.not_after,
                    "selfSigned": cert.self_signed,
                    "hash": c.hash,
                    "kind": c.sub_filter,
                })
            })
            .collect(),
    )
}

fn access_json(info: &pdf2word_core::edit::AccessInfo, ua: Option<&pdf2word_core::edit::UaReport>) -> Value {
    use pdf2word_core::edit::Severity;
    let elements: Vec<Value> = info
        .elements
        .iter()
        .map(|e| {
            let boxes: Vec<Value> = e.boxes.iter().map(|(p, r)| serde_json::json!([p + 1, r[0], r[1], r[2], r[3]])).collect();
            serde_json::json!({
                "id": e.id, "parent": e.parent, "depth": e.depth, "tag": e.tag, "role": e.role, "alt": e.alt,
                "text": e.text.chars().take(200).collect::<String>(), "block": e.block, "boxes": boxes,
            })
        })
        .collect();
    let issues: Vec<Value> = info
        .issues
        .iter()
        .map(|i| serde_json::json!({ "error": i.severity == Severity::Error, "message": i.message, "page": i.page.map_or(0, |p| p + 1), "elem": i.elem }))
        .collect();
    let ua = ua.map(|r| {
        let issues: Vec<Value> = r
            .issues
            .iter()
            .map(|i| serde_json::json!({ "error": i.severity == Severity::Error, "message": i.message, "page": i.page.map_or(0, |p| p + 1), "elem": i.elem, "fixable": i.fixable }))
            .collect();
        serde_json::json!({ "passes": r.passes(), "claimed": r.claimed, "errors": r.errors(), "forPeople": r.left_for_people(), "issues": issues })
    });
    serde_json::json!({
        "tagged": info.tagged, "title": info.title, "displayTitle": info.display_title, "lang": info.lang, "pages": info.pages,
        "errors": info.errors(), "issues": issues, "elements": elements, "roles": pdf2word_core::edit::ROLES, "ua": ua,
    })
}

/// The comparison for QML.
fn comparison_json(cmp: &pdf2word_core::edit::Comparison, old: &str) -> Value {
    use pdf2word_core::edit::ChangeKind;
    let boxes = |b: &[[f32; 4]]| Value::Array(b.iter().map(|r| serde_json::json!([r[0], r[1], r[2], r[3]])).collect());
    let pages: Vec<Value> = cmp
        .pages
        .iter()
        .map(|p| {
            let changes: Vec<Value> = p
                .changes
                .iter()
                .map(|c| {
                    let kind = match c.kind {
                        ChangeKind::Inserted => "added",
                        ChangeKind::Deleted => "removed",
                        ChangeKind::Replaced => "changed",
                        ChangeKind::Moved => "moved",
                        ChangeKind::Graphics => "graphics",
                        ChangeKind::PageAdded => "page added",
                        ChangeKind::PageRemoved => "page removed",
                    };
                    let short = |t: &str| t.chars().take(300).collect::<String>();
                    serde_json::json!({ "kind": kind, "old": short(&c.old_text), "new": short(&c.new_text), "boxes": boxes(&c.new_boxes), "oldBoxes": boxes(&c.old_boxes) })
                })
                .collect();
            serde_json::json!({ "old": p.old_page.map_or(0, |n| n + 1), "new": p.new_page.map_or(0, |n| n + 1), "changes": changes })
        })
        .collect();
    serde_json::json!({ "old": old, "count": cmp.change_count(), "oldPages": cmp.old_pages, "newPages": cmp.new_pages, "pages": pages })
}

fn url_to_path(url: &QUrl) -> Option<PathBuf> {
    url.to_local_file().map(|s| PathBuf::from(s.to_string())).filter(|p| !p.as_os_str().is_empty())
}

fn path_to_url(path: &Path) -> QUrl {
    QUrl::from_local_file(&QString::from(&path.to_string_lossy().into_owned()))
}

fn qs(p: &Path) -> QString {
    QString::from(&p.to_string_lossy().into_owned())
}

/// "#rrggbb" → RGB.
fn parse_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// A style change from the editor's JSON (`bold`, `italic`, `underline`,
/// `strike`, `size`, `color` "#rrggbb", `family`, `script` "super"/"sub"/
/// "normal", `spacing` em, `scale`, `features` OpenType features like
/// "onum -liga", `smallCaps`).
fn parse_change(st: &Value) -> pdf2word_core::edit::StyleChange {
    use pdf2word_core::edit::Script;
    let f = |k: &str| st.get(k).and_then(Value::as_f64).map(|v| v as f32);
    pdf2word_core::edit::StyleChange {
        bold: st.get("bold").and_then(Value::as_bool),
        italic: st.get("italic").and_then(Value::as_bool),
        underline: st.get("underline").and_then(Value::as_bool),
        strike: st.get("strike").and_then(Value::as_bool),
        size: f("size").filter(|v| *v > 0.0),
        color: st.get("color").and_then(Value::as_str).and_then(parse_color),
        family: st.get("family").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
        script: st.get("script").and_then(Value::as_str).map(|s| match s {
            "super" => Script::Super,
            "sub" => Script::Sub,
            _ => Script::Normal,
        }),
        letter_spacing: f("spacing"),
        scale: f("scale").filter(|v| *v > 0.0),
        features: st.get("features").and_then(Value::as_str).map(str::to_string),
        small_caps: st.get("smallCaps").and_then(Value::as_bool),
        size_scale: None,
    }
}

/// A link target typed by the user: a page number ("12", "p. 12", "#12"),
/// an e-mail address, or a web address (https:// is added when missing).
fn parse_link_target(s: &str, pages: i32) -> Option<pdf2word_core::edit::LinkTarget> {
    use pdf2word_core::edit::LinkTarget;
    let t = s.trim();
    let digits = t.trim_start_matches(|c: char| !c.is_ascii_digit());
    let lower = t.to_ascii_lowercase();
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) && (t == digits || lower.starts_with('#') || lower.starts_with('p')) {
        let n: usize = digits.parse().ok()?;
        return (n >= 1 && n as i32 <= pages.max(1)).then_some(LinkTarget::Page { page: n - 1, y: None });
    }
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    if t.contains("://") || lower.starts_with("mailto:") || lower.starts_with("tel:") {
        return Some(LinkTarget::Uri(t.to_string()));
    }
    if t.contains('@') {
        return Some(LinkTarget::Uri(format!("mailto:{t}")));
    }
    t.contains('.').then(|| LinkTarget::Uri(format!("https://{t}")))
}

fn parse_align(s: &str) -> Option<pdf2word_core::edit::Align> {
    use pdf2word_core::edit::Align;
    match s {
        "left" => Some(Align::Left),
        "right" => Some(Align::Right),
        "center" => Some(Align::Center),
        "justify" => Some(Align::Justify),
        _ => None,
    }
}

/// Paragraph formatting from the editor's JSON (lengths in points, edges
/// as fractions of the page).
fn parse_format(v: &Value) -> pdf2word_core::edit::ParagraphFormat {
    let f = |k: &str| v.get(k).and_then(Value::as_f64).map(|v| v as f32);
    pdf2word_core::edit::ParagraphFormat {
        align: v.get("align").and_then(Value::as_str).and_then(parse_align),
        line_spacing: f("lineSpacing").filter(|v| *v > 0.0),
        left: f("left"),
        right: f("right"),
        top: f("top"),
        first_indent: f("firstIndent"),
        space_before: f("spaceBefore"),
        space_after: f("spaceAfter"),
        list: v.get("list").and_then(Value::as_str).map(str::to_string),
        hyphenate: v.get("hyphenate").and_then(Value::as_bool),
    }
}

/// Checks an applied edit in the background: if it changed more of its
/// pages than the edited text, the status line and the log say so.
fn spawn_quality_check(
    qt: cxx_qt::CxxQtThread<qobject::Converter>,
    before: &Path,
    after: &Path,
    password: Option<String>,
    edits: Vec<pdf2word_core::edit::TextEdit>,
) {
    // Snapshots: the versions are moved into the history while this runs.
    let n = PREVIEW_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir();
    let (b, a) = (
        dir.join(format!("pdf2word-check-{}-{n}-a.pdf", std::process::id())),
        dir.join(format!("pdf2word-check-{}-{n}-b.pdf", std::process::id())),
    );
    let snapshot = |from: &Path, to: &Path| {
        std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(|_| ()))
    };
    if snapshot(before, &b).is_err() || snapshot(after, &a).is_err() {
        let _ = std::fs::remove_file(&b);
        let _ = std::fs::remove_file(&a);
        return;
    }
    std::thread::spawn(move || {
        let notes = quality_notes(&b, &a, password.as_deref(), &edits);
        let _ = std::fs::remove_file(&b);
        let _ = std::fs::remove_file(&a);
        if notes.is_empty() {
            return;
        }
        let _ = qt.queue(move |mut obj| {
            for note in &notes {
                obj.as_mut().append_log(&format!("⚠ {note}"));
            }
            let status = obj.status().to_string();
            obj.as_mut()
                .set_status(QString::from(&format!("{status} — {}", notes.join(" · "))));
        });
    });
}

/// Warnings when an edit changed more of its pages than the edited text.
fn quality_notes(before: &Path, after: &Path, password: Option<&str>, edits: &[pdf2word_core::edit::TextEdit]) -> Vec<String> {
    let Ok(q) = pdf2word_core::edit::check_edits(before, after, password, edits, None) else { return Vec::new() };
    let mut notes = Vec::new();
    for p in q.pages.iter().filter(|p| p.score < 99.0) {
        if !p.text_moved.is_empty() {
            notes.push(format!("Page {}: check the result — other text moved or changed: {}", p.page + 1, p.text_moved.join(" | ")));
        } else if !p.unexpected.is_empty() {
            notes.push(format!("Page {}: check the result — the page also changed outside the edited text", p.page + 1));
        }
    }
    notes
}

/// Search options from the find dialog's JSON: `regex`, and a style
/// filter `bold`, `italic`, `font`, `minSize`, `maxSize`, `color`.
fn parse_find(v: &Value) -> (bool, pdf2word_core::edit::StyleFilter) {
    let f = |k: &str| v.get(k).and_then(Value::as_f64).filter(|x| *x > 0.0).map(|x| x as f32);
    let filter = pdf2word_core::edit::StyleFilter {
        font: v.get("font").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string()),
        bold: v.get("bold").and_then(Value::as_bool),
        italic: v.get("italic").and_then(Value::as_bool),
        min_size: f("minSize"),
        max_size: f("maxSize"),
        color: v.get("color").and_then(Value::as_str).and_then(parse_color),
    };
    (v.get("regex").and_then(Value::as_bool).unwrap_or(false), filter)
}

/// New text from `{x, y, text, size, style}` (see `insert_text`).
fn new_text_edit(page: usize, it: &Value) -> Option<pdf2word_core::edit::TextEdit> {
    let text = it.get("text")?.as_str()?.to_string();
    if text.trim().is_empty() {
        return None;
    }
    let st = it.get("style").cloned().unwrap_or(Value::Null);
    let flag = |k: &str| st.get(k).and_then(Value::as_bool).unwrap_or(false);
    Some(pdf2word_core::edit::TextEdit::Insert {
        page,
        x: it.get("x")?.as_f64()?.clamp(0.0, 1.0) as f32,
        y: it.get("y")?.as_f64()?.clamp(0.0, 1.0) as f32,
        text,
        size: it.get("size").and_then(Value::as_f64).unwrap_or(11.0).clamp(2.0, 400.0) as f32,
        color: st.get("color").and_then(Value::as_str).and_then(parse_color).unwrap_or([0, 0, 0]),
        style: pdf2word_core::edit::NewTextStyle {
            family: st.get("family").and_then(Value::as_str).unwrap_or("").to_string(),
            bold: flag("bold"),
            italic: flag("italic"),
            underline: flag("underline"),
            strike: flag("strike"),
            width: st.get("width").and_then(Value::as_f64).filter(|w| *w > 0.0).map(|w| w as f32),
            align: st.get("align").and_then(Value::as_str).and_then(parse_align),
            tabs: st.get("tabs").and_then(Value::as_str).map(pdf2word_core::edit::TabStop::parse_list).unwrap_or_default(),
            features: st.get("features").and_then(Value::as_str).unwrap_or("").to_string(),
            small_caps: flag("smallCaps"),
        },
    })
}

/// Styled ranges of the new text (`[{start, end, …style}]`, character offsets).
fn parse_spans(v: &Value) -> Vec<pdf2word_core::edit::StyledSpan> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let start = s.get("start")?.as_u64()? as usize;
                    let end = s.get("end")?.as_u64()? as usize;
                    let change = parse_change(s);
                    (end > start && !change.is_empty()).then_some(pdf2word_core::edit::StyledSpan { start, end, change })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn output_for(input: &Path, folder: Option<&Path>, format: OutputFormat) -> PathBuf {
    match (folder, input.file_stem()) {
        (Some(f), Some(stem)) => f.join(stem).with_extension(format.extension()),
        _ => input.with_extension(format.extension()),
    }
}

/// The format at an index of the format menu (Word for any other).
fn format_at(index: i32) -> OutputFormat {
    usize::try_from(index).ok().and_then(|i| OutputFormat::ALL.get(i).copied()).unwrap_or_default()
}

fn format_index(f: OutputFormat) -> i32 {
    OutputFormat::ALL.iter().position(|x| *x == f).unwrap_or(0) as i32
}

/// The lines recognised on `page` (from 1): a scanned page's, or the text
/// drawn as outlines on another.
fn recognise(source: &std::path::Path, password: Option<&str>, page: i32, language: &str, scanned: bool) -> anyhow::Result<Vec<pdf2word_core::edit::TextItem>> {
    let page = (page - 1).max(0) as usize;
    if scanned {
        pdf2word_core::edit::scanned_text(source, password, page, language, None)
    } else {
        pdf2word_core::edit::outlined_text(source, password, page, language, None)
    }
}

/// The page's structure as JSON for the overlay.
fn structure_json(input: &Path, password: Option<&str>, page: i32) -> Option<String> {
    let boxes = pdf2word_core::page_structure(input, password, (page - 1).max(0) as usize, None).ok()?;
    let v: Vec<Value> = boxes.iter().map(|b| json!({ "kind": b.kind, "x": b.x, "y": b.y, "w": b.w, "h": b.h, "label": b.label })).collect();
    Some(Value::Array(v).to_string())
}

impl qobject::Converter {
    fn append_log(mut self: Pin<&mut Self>, line: &str) {
        let mut log = self.log().to_string();
        if !log.is_empty() {
            log.push('\n');
        }
        log.push_str(line);
        // Keep the log bounded.
        if log.len() > 64 * 1024 {
            let cut = log.len() - 48 * 1024;
            let cut = log[cut..].find('\n').map_or(cut, |i| cut + i + 1);
            log = log[cut..].to_string();
        }
        self.as_mut().set_log(QString::from(&log));
    }

    fn folder(&self) -> Option<PathBuf> {
        opt_string(self.output_folder()).map(PathBuf::from).filter(|p| p.is_dir())
    }

    /// Publishes the queue to QML.
    fn sync_queue(mut self: Pin<&mut Self>) {
        let items: Vec<Value> = self
            .rust()
            .queue
            .iter()
            .map(|q| {
                json!({
                    "name": q.input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    "path": q.input.to_string_lossy(),
                    "output": q.output.to_string_lossy(),
                    "status": match q.status {
                        ItemStatus::Waiting => "waiting",
                        ItemStatus::Converting => "converting",
                        ItemStatus::Done => "done",
                        ItemStatus::Failed => "failed",
                    },
                    "progress": q.progress,
                    "message": q.message,
                    "edits": q.edits(),
                })
            })
            .collect();
        let pending = self.rust().queue.iter().filter(|q| matches!(q.status, ItemStatus::Waiting | ItemStatus::Failed)).count() as i32;
        self.as_mut().set_queue_json(QString::from(&Value::Array(items).to_string()));
        self.as_mut().set_pending(pending);
        let sel = *self.selected();
        if let Some(q) = usize::try_from(sel).ok().and_then(|i| self.rust().queue.get(i).cloned()) {
            self.as_mut().set_output_path(qs(&q.output));
            self.as_mut().set_last_output(if q.status == ItemStatus::Done { qs(&q.output) } else { QString::default() });
            self.as_mut().set_edit_count(q.edits() as i32);
            self.as_mut().set_redo_count(q.history.redo_count() as i32);
            let steps: Vec<Value> = q.history.steps().iter().map(|st| json!({ "label": if st.label.is_empty() { "Edit" } else { st.label.as_str() }, "time": st.time, "done": st.done })).collect();
            self.as_mut().set_history_json(QString::from(&Value::Array(steps).to_string()));
        } else {
            self.as_mut().set_edit_count(0);
            self.as_mut().set_redo_count(0);
            self.as_mut().set_history_json(QString::from("[]"));
        }
    }

    /// Nothing selected (empty queue).
    fn reset_selection(mut self: Pin<&mut Self>) {
        self.as_mut().set_selected(-1);
        self.as_mut().set_input_path(QString::default());
        self.as_mut().set_output_path(QString::default());
        self.as_mut().set_last_output(QString::default());
        self.as_mut().set_page_count(0);
        self.as_mut().set_preview_source(QUrl::default());
        self.as_mut().set_structure_json(QString::from("[]"));
        self.as_mut().clear_page_text();
        self.as_mut().set_document_info(QString::from(EMPTY_INFO));
        self.sync_queue();
    }

    fn add_path(mut self: Pin<&mut Self>, path: PathBuf) -> usize {
        if let Some(i) = self.rust().queue.iter().position(|q| q.input == path) {
            return i;
        }
        let output = output_for(&path, self.folder().as_deref(), format_at(*self.output_format()));
        let history = load_session(&path);
        let restored = history.undo_count();
        // Where it was saved, and whether the version restored is the one saved.
        let session = std::fs::read_to_string(history_dir(&path).join("session.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        let current = history.current();
        let saved = session.get("saved").and_then(Value::as_str).filter(|n| current.file_name().is_some_and(|c| c.to_string_lossy() == *n)).map(|_| current.clone());
        let saved_to = session.get("savedTo").and_then(Value::as_str).map(PathBuf::from);
        if restored > 0 {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.as_mut().set_status(QString::from(&format!("{name}: {restored} edit{} from last time restored", if restored == 1 { "" } else { "s" })));
        }
        self.as_mut().rust_mut().queue.push(QueueItem {
            input: path,
            output,
            custom_output: false,
            status: ItemStatus::Waiting,
            progress: 0.0,
            message: String::new(),
            history,
            saved,
            saved_to,
        });
        self.rust().queue.len() - 1
    }

    pub fn open_pdf(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(path) = url_to_path(url) else {
            self.as_mut().set_status(QString::from("Only local files can be opened"));
            return;
        };
        let i = self.as_mut().add_path(path);
        self.as_mut().sync_queue();
        self.select_item(i as i32);
    }

    pub fn add_urls(mut self: Pin<&mut Self>, urls: &QList<QUrl>) {
        let mut first = None;
        let mut count = 0;
        for url in urls.iter() {
            if let Some(p) = url_to_path(url).filter(|p| p.is_file()) {
                let i = self.as_mut().add_path(p);
                first.get_or_insert(i);
                count += 1;
            }
        }
        self.as_mut().sync_queue();
        if let Some(i) = first {
            if *self.selected() < 0 || count == 1 {
                self.select_item(i as i32);
            }
        }
    }

    pub fn select_item(mut self: Pin<&mut Self>, index: i32) {
        let Some(item) = usize::try_from(index).ok().and_then(|i| self.rust().queue.get(i).cloned()) else {
            return;
        };
        let same = *self.selected() == index && self.input_path().to_string() == item.input.to_string_lossy();
        self.as_mut().set_selected(index);
        self.as_mut().sync_queue();
        if same && *self.page_count() > 0 {
            return;
        }
        self.as_mut().set_input_path(qs(&item.input));
        self.as_mut().clear_comparison();
        self.as_mut().set_access_json(QString::from("{}"));
        self.as_mut().set_signatures_json(QString::from("[]"));
        self.as_mut().set_page_count(0);
        self.as_mut().set_structure_json(QString::from("[]"));
        self.as_mut().clear_page_text();
        self.as_mut().set_document_info(QString::from("Reading document…"));

        let path = item.input.clone();
        let source = item.source();
        let password = opt_string(self.password());
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let result = pdf2word_core::inspect(&source, password.as_deref(), None);
            let _ = qt_thread.queue(move |mut obj| {
                // Ignore answers for a file that is no longer selected.
                if obj.input_path().to_string() != path.to_string_lossy() {
                    return;
                }
                match result {
                    Ok(info) => {
                        let mut text = format!("{} page{}", info.pages, if info.pages == 1 { "" } else { "s" });
                        if let Some(t) = info.title.filter(|t| !t.is_empty()) {
                            text = format!("{t} — {text}");
                        }
                        if info.scanned_pages_sampled > 0 {
                            text.push_str(&format!(" · scanned pages detected ({} of first {}) — OCR will be used", info.scanned_pages_sampled, info.sampled));
                        }
                        obj.as_mut().set_page_count(info.pages as i32);
                        obj.as_mut().set_scanned_pages(info.scanned_pages_sampled as i32);
                        obj.as_mut().set_document_info(QString::from(&text));
                        obj.as_mut().show_page(1);
                    }
                    Err(e) => {
                        obj.as_mut().set_document_info(QString::from(&format!("Cannot open: {e:#}")));
                        obj.as_mut().set_preview_source(QUrl::default());
                    }
                }
            });
        });
    }

    pub fn remove_item(mut self: Pin<&mut Self>, index: i32) {
        let Ok(i) = usize::try_from(index) else { return };
        if self.rust().queue.get(i).is_none_or(|q| q.status == ItemStatus::Converting) {
            return;
        }
        self.as_mut().rust_mut().queue.remove(i).discard_versions();
        let len = self.rust().queue.len() as i32;
        let sel = *self.selected();
        if len == 0 {
            self.reset_selection();
        } else if sel >= index {
            let next = if sel == index { sel.min(len - 1) } else { sel - 1 };
            self.as_mut().set_selected(-1);
            self.as_mut().sync_queue();
            self.select_item(next);
        } else {
            self.sync_queue();
        }
    }

    pub fn clear_queue(mut self: Pin<&mut Self>) {
        let mut all = std::mem::take(&mut self.as_mut().rust_mut().queue);
        let (keep, mut gone): (Vec<QueueItem>, Vec<QueueItem>) = all.drain(..).partition(|q| q.status == ItemStatus::Converting);
        for q in &mut gone {
            q.discard_versions();
        }
        let empty = keep.is_empty();
        self.as_mut().rust_mut().queue = keep;
        if empty {
            self.reset_selection();
        } else {
            self.as_mut().set_selected(-1);
            self.as_mut().sync_queue();
            self.select_item(0);
        }
    }

    pub fn open_from_arguments(mut self: Pin<&mut Self>) {
        let paths: Vec<PathBuf> = std::env::args_os()
            .skip(1)
            .filter(|a| !a.to_string_lossy().starts_with('-'))
            .map(|a| std::fs::canonicalize(&a).unwrap_or_else(|_| PathBuf::from(&a)))
            .filter(|p| p.is_file())
            .collect();
        let mut first = None;
        for p in paths {
            let i = self.as_mut().add_path(p);
            first.get_or_insert(i);
        }
        self.as_mut().sync_queue();
        if let Some(i) = first {
            self.select_item(i as i32);
        }
    }

    fn set_selected_output(mut self: Pin<&mut Self>, mut p: PathBuf) {
        let ext = format_at(*self.output_format()).extension();
        if p.extension().is_none_or(|e| !e.eq_ignore_ascii_case(ext)) {
            p.set_extension(ext);
        }
        if let Ok(i) = usize::try_from(*self.selected()) {
            let mut rust = self.as_mut().rust_mut();
            if let Some(item) = rust.queue.get_mut(i) {
                item.output = p.clone();
                item.custom_output = true;
            }
        }
        self.as_mut().set_output_path(qs(&p));
        self.sync_queue();
    }

    pub fn set_output_url(self: Pin<&mut Self>, url: &QUrl) {
        if let Some(p) = url_to_path(url) {
            self.set_selected_output(p);
        }
    }

    pub fn set_output_text(self: Pin<&mut Self>, text: &QString) {
        if let Some(t) = opt_string(text) {
            self.set_selected_output(PathBuf::from(t));
        }
    }

    pub fn set_output_folder_url(mut self: Pin<&mut Self>, url: &QUrl) {
        let folder = url_to_path(url).filter(|p| p.is_dir());
        self.as_mut().set_output_folder(folder.as_deref().map(qs).unwrap_or_default());
        let format = format_at(*self.output_format());
        for item in self.as_mut().rust_mut().queue.iter_mut() {
            if !item.custom_output && item.status != ItemStatus::Converting {
                item.output = output_for(&item.input, folder.as_deref(), format);
            }
        }
        self.as_mut().rewatch();
        self.sync_queue();
    }

    /// Publishes the jobs list to QML (newest first there) and keeps it for the next start.
    fn sync_jobs(mut self: Pin<&mut Self>) {
        let jobs = &mut self.as_mut().rust_mut().jobs;
        if jobs.len() > 200 {
            // The oldest finished ones go first.
            let extra = jobs.len() - 200;
            let mut removed = 0;
            jobs.retain(|j| {
                let drop = removed < extra && matches!(j.status, ItemStatus::Done | ItemStatus::Failed);
                removed += usize::from(drop);
                !drop
            });
        }
        let list = Value::Array(self.rust().jobs.iter().map(Job::json).collect());
        if let Some(path) = jobs_file() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, list.to_string());
        }
        self.as_mut().set_jobs_json(QString::from(&list.to_string()));
    }

    /// A new watcher for the folder watched, after the format or the output folder changed.
    fn rewatch(mut self: Pin<&mut Self>) {
        if self.rust().watcher.is_none() {
            return;
        }
        let dir = PathBuf::from(self.watch_folder().to_string());
        let out = self.folder();
        let format = format_at(*self.output_format());
        self.as_mut().rust_mut().watcher = Some(pdf2word_core::batch::Watcher::new(&dir, out.as_deref(), format));
    }

    pub fn set_watch_folder_url(mut self: Pin<&mut Self>, url: &QUrl) {
        match url_to_path(url).filter(|p| p.is_dir()) {
            Some(dir) => {
                let out = self.folder();
                let format = format_at(*self.output_format());
                self.as_mut().rust_mut().watcher = Some(pdf2word_core::batch::Watcher::new(&dir, out.as_deref(), format));
                self.as_mut().set_watch_folder(qs(&dir));
                self.as_mut().set_watching(true);
                self.as_mut().append_log(&format!("Watching {} for PDFs", dir.display()));
                self.poll_watch();
            }
            None => {
                self.as_mut().rust_mut().watcher = None;
                self.as_mut().set_watching(false);
                self.as_mut().set_watch_folder(QString::default());
            }
        }
    }

    pub fn poll_watch(mut self: Pin<&mut Self>) {
        let ready = match self.as_mut().rust_mut().watcher.as_mut() {
            Some(w) => w.poll().map(|files| files.into_iter().map(|f| (w.output_for(&f), f)).collect::<Vec<_>>()),
            None => return,
        };
        let files = match ready {
            Ok(f) => f,
            Err(e) => {
                self.as_mut().set_status(QString::from(&format!("Watching stopped: {e:#}")));
                self.as_mut().rust_mut().watcher = None;
                self.as_mut().set_watching(false);
                return;
            }
        };
        if files.is_empty() {
            return;
        }
        let format = format_at(*self.output_format());
        for (output, input) in files {
            let mut rust = self.as_mut().rust_mut();
            if rust.jobs.iter().any(|j| j.input == input && matches!(j.status, ItemStatus::Waiting | ItemStatus::Converting)) {
                continue;
            }
            let id = rust.next_job;
            rust.next_job += 1;
            rust.jobs.push(Job { id, input, output, format, watched: true, status: ItemStatus::Waiting, time: now_secs(), seconds: 0.0, message: String::new() });
        }
        self.as_mut().sync_jobs();
        self.run_next_job();
    }

    /// Starts the next waiting job, unless one is running or the list of
    /// files is being converted.
    fn run_next_job(mut self: Pin<&mut Self>) {
        if *self.jobs_busy() || *self.busy() {
            return;
        }
        let Some(k) = self.rust().jobs.iter().position(|j| j.status == ItemStatus::Waiting) else { return };
        let mut opts = self.options();
        opts.pages = None;
        let job = {
            let mut rust = self.as_mut().rust_mut();
            let job = &mut rust.jobs[k];
            job.status = ItemStatus::Converting;
            job.time = now_secs();
            job.message.clear();
            job.clone()
        };
        opts.format = Some(job.format);
        self.as_mut().set_jobs_busy(true);
        self.as_mut().append_log(&format!("▶ {} → {}", job.input.display(), job.output.display()));
        self.as_mut().sync_jobs();
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            if let Some(dir) = job.output.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let start = std::time::Instant::now();
            let result = pdf2word_core::convert(&job.input, &job.output, &opts, None, &mut |_| {});
            let seconds = start.elapsed().as_secs_f32();
            let (status, message) = match result {
                Ok(r) => {
                    let ocr = if r.ocr_pages.is_empty() { String::new() } else { format!(", OCR on {}", r.ocr_pages.len()) };
                    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
                    (ItemStatus::Done, format!("{}, {}{ocr}", plural(r.pages, "page"), plural(r.tables, "table")))
                }
                Err(e) => (ItemStatus::Failed, format!("{e:#}")),
            };
            let _ = qt_thread.queue(move |mut obj| {
                let mark = if status == ItemStatus::Done { "✔" } else { "✖" };
                obj.as_mut().append_log(&format!("{mark} {}: {message}", job.input.display()));
                {
                    let mut rust = obj.as_mut().rust_mut();
                    if let Some(j) = rust.jobs.iter_mut().find(|j| j.id == job.id) {
                        j.status = status;
                        j.seconds = seconds;
                        j.message = message;
                    }
                    if job.watched {
                        if let Some(w) = rust.watcher.as_mut() {
                            w.done(&job.input);
                        }
                    }
                }
                obj.as_mut().set_jobs_busy(false);
                obj.as_mut().sync_jobs();
                obj.run_next_job();
            });
        });
    }

    pub fn retry_job(mut self: Pin<&mut Self>, id: i32) {
        if let Some(j) = self.as_mut().rust_mut().jobs.iter_mut().find(|j| j.id as i32 == id && matches!(j.status, ItemStatus::Done | ItemStatus::Failed)) {
            j.status = ItemStatus::Waiting;
            j.message.clear();
        }
        self.as_mut().sync_jobs();
        self.run_next_job();
    }

    pub fn remove_job(mut self: Pin<&mut Self>, id: i32) {
        self.as_mut().rust_mut().jobs.retain(|j| j.id as i32 != id || j.status == ItemStatus::Converting);
        self.sync_jobs();
    }

    pub fn clear_jobs(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().jobs.retain(|j| matches!(j.status, ItemStatus::Waiting | ItemStatus::Converting));
        self.sync_jobs();
    }

    pub fn set_format(mut self: Pin<&mut Self>, index: i32) {
        let format = format_at(index);
        self.as_mut().set_output_format(format_index(format));
        self.as_mut().rewatch();
        // Files not yet converted (or to convert again) take the new extension.
        for item in self.as_mut().rust_mut().queue.iter_mut() {
            if item.status != ItemStatus::Converting {
                item.output.set_extension(format.extension());
                if item.status == ItemStatus::Done {
                    item.status = ItemStatus::Waiting;
                }
            }
        }
        self.save_settings();
        self.sync_queue();
    }

    pub fn show_page(mut self: Pin<&mut Self>, page: i32) {
        let count = *self.page_count();
        if count <= 0 {
            return;
        }
        let page = page.clamp(1, count);
        self.as_mut().set_preview_page(page);
        self.as_mut().set_structure_json(QString::from("[]"));
        self.as_mut().clear_page_text();
        self.as_mut().rust_mut().render_gen += 1;
        let gen = self.rust().render_gen;
        let input = PathBuf::from(self.input_path().to_string());
        let source = self.selected_source().unwrap_or_else(|| input.clone());
        let password = opt_string(self.password());
        let structure = *self.show_structure();
        let editing = *self.edit_mode();
        let ocr = self.rust().ocr_pages.contains(&(input.clone(), page));
        let was_scan = self.rust().scan_pages.contains(&(input.clone(), page));
        let ocr_language = opt_string(self.ocr_language()).unwrap_or_else(|| "auto".into());
        self.as_mut().drop_pending();
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let n = PREVIEW_COUNTER.fetch_add(1, Ordering::SeqCst);
            let out = std::env::temp_dir().join(format!("pdf2word-preview-{}-{n}.png", std::process::id()));
            let result = pdf2word_core::render_page_png(&source, password.as_deref(), (page - 1) as usize, 1200, &out, None);
            let boxes = if structure { structure_json(&source, password.as_deref(), page) } else { None };
            let items = if editing { pdf2word_core::edit::page_text(&source, password.as_deref(), (page - 1) as usize, None).ok() } else { None };
            let scanned = was_scan || items.as_ref().is_some_and(|pt| pt.scanned);
            let outlined = if editing && ocr { recognise(&source, password.as_deref(), page, &ocr_language, scanned).ok() } else { None };
            let annots = if editing { pdf2word_core::edit::annotation_texts(&source, password.as_deref(), Some((page - 1) as usize)).unwrap_or_default() } else { Vec::new() };
            let links = if editing { pdf2word_core::edit::page_links(&source, password.as_deref(), (page - 1) as usize).unwrap_or_default() } else { Vec::new() };
            let comments = if editing { pdf2word_core::edit::page_comments(&source, password.as_deref(), Some((page - 1) as usize)).unwrap_or_default() } else { Vec::new() };
            let status = if editing { pdf2word_core::edit::document_status(&source, password.as_deref()).ok() } else { None };
            let _ = qt_thread.queue(move |mut obj| {
                // Ignore stale renders.
                if obj.rust().render_gen != gen || *obj.preview_page() != page || obj.input_path().to_string() != input.to_string_lossy() {
                    let _ = std::fs::remove_file(&out);
                    return;
                }
                if let Some(st) = status {
                    let v = json!({ "tagged": st.tagged, "pdfa": st.pdfa, "signatures": st.signatures });
                    obj.as_mut().set_doc_status(QString::from(&v.to_string()));
                }
                if let Some(pt) = items.filter(|_| *obj.edit_mode()) {
                    obj.as_mut().rust_mut().outlined = outlined.unwrap_or_default();
                    obj.as_mut().rust_mut().annots = annots;
                    obj.as_mut().rust_mut().links = links;
                    obj.as_mut().rust_mut().page_comments = comments;
                    obj.as_mut().set_page_text_value(pt);
                }
                match result {
                    Ok(()) => {
                        if let Some(old) = url_to_path(obj.preview_source()) {
                            let _ = std::fs::remove_file(old);
                        }
                        obj.as_mut().set_preview_source(path_to_url(&out));
                    }
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Preview failed: {e:#}"))),
                }
                if let Some(b) = boxes.filter(|_| *obj.show_structure()) {
                    obj.as_mut().set_structure_json(QString::from(&b));
                }
            });
        });
    }

    pub fn set_structure_visible(mut self: Pin<&mut Self>, on: bool) {
        self.as_mut().set_show_structure(on);
        if !on {
            self.as_mut().set_structure_json(QString::from("[]"));
            return;
        }
        let page = *self.preview_page();
        let input = PathBuf::from(self.input_path().to_string());
        if !input.is_file() {
            return;
        }
        let source = self.selected_source().unwrap_or_else(|| input.clone());
        let password = opt_string(self.password());
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let boxes = structure_json(&source, password.as_deref(), page);
            let _ = qt_thread.queue(move |mut obj| {
                if *obj.preview_page() == page && *obj.show_structure() && obj.input_path().to_string() == input.to_string_lossy() {
                    if let Some(b) = boxes {
                        obj.as_mut().set_structure_json(QString::from(&b));
                    }
                }
            });
        });
    }

    fn options(&self) -> ConvertOptions {
        let mut o = ConvertOptions {
            layout_mode: match *self.layout_mode() {
                1 => LayoutMode::Continuous,
                2 => LayoutMode::Exact,
                _ => LayoutMode::Flow,
            },
            ocr_mode: match *self.ocr_mode() {
                1 => OcrMode::Always,
                2 => OcrMode::Never,
                _ => OcrMode::Auto,
            },
            ocr_dpi: (*self.ocr_dpi()).clamp(100, 600) as f32,
            pages: opt_string(self.page_range()),
            password: opt_string(self.password()),
            detect_headings: *self.detect_headings(),
            embed_fonts: *self.embed_fonts(),
            compensate_widths: *self.keep_widths(),
            headers_footers: *self.headers_footers(),
            word_lists: *self.word_lists(),
            footnotes: *self.word_lists(),
            paragraph_styles: *self.paragraph_styles(),
            navigation: *self.navigation(),
            annotations: *self.comments(),
            straighten_scans: *self.straighten(),
            picture_text: *self.picture_text(),
            format: Some(format_at(*self.output_format())),
            ..Default::default()
        };
        o.ocr.language = opt_string(self.ocr_language()).unwrap_or_else(|| "auto".into());
        o.extract.extract_images = *self.extract_images();
        o.extract.rasterize_vector_graphics = *self.vector_figures() && *self.extract_images();
        o.extract.vector_shapes = *self.vector_shapes();
        o.layout.detect_tables = *self.detect_tables();
        o
    }

    pub fn convert(mut self: Pin<&mut Self>) {
        if *self.busy() {
            return;
        }
        let jobs: Vec<(usize, PathBuf, PathBuf)> = self
            .rust()
            .queue
            .iter()
            .enumerate()
            .filter(|(_, q)| matches!(q.status, ItemStatus::Waiting | ItemStatus::Failed))
            .map(|(i, q)| (i, q.source(), q.output.clone()))
            .collect();
        if jobs.is_empty() {
            self.as_mut().set_status(QString::from("Add a PDF file first"));
            return;
        }
        self.save_settings();
        let opts = self.options();
        let opts_format = opts.format.unwrap_or_default();
        // Each file is a job of the jobs list too.
        let first_job = {
            let mut rust = self.as_mut().rust_mut();
            let first = rust.next_job;
            rust.next_job += jobs.len() as u64;
            for (k, (_, input, output)) in jobs.iter().enumerate() {
                rust.jobs.push(Job { id: first + k as u64, input: input.clone(), output: output.clone(), format: opts_format, watched: false, status: ItemStatus::Waiting, time: now_secs(), seconds: 0.0, message: String::new() });
            }
            first
        };
        self.as_mut().sync_jobs();
        // A page range only makes sense for a single file.
        let single = jobs.len() == 1;
        let token = CancelToken::new();
        self.as_mut().rust_mut().cancel = Some(token.clone());
        self.as_mut().set_busy(true);
        self.as_mut().set_progress(0.0);
        self.as_mut().set_status(QString::from("Converting…"));

        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let total = jobs.len();
            let (mut ok, mut failed) = (0usize, 0usize);
            // The fonts copied into the Word files, for the summary.
            let mut fonts: Vec<String> = Vec::new();
            let mut heads: Vec<String> = Vec::new();
            let started = std::time::Instant::now();
            for (k, (index, input, output)) in jobs.into_iter().enumerate() {
                if token.is_cancelled() {
                    break;
                }
                let mut opts = opts.clone();
                if !single {
                    opts.pages = None;
                }
                let line = format!("▶ {} → {}", input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), output.display());
                let job_id = first_job + k as u64;
                let _ = qt_thread.queue(move |mut obj| {
                    obj.as_mut().append_log(&line);
                    if let Some(item) = obj.as_mut().rust_mut().queue.get_mut(index) {
                        item.status = ItemStatus::Converting;
                        item.progress = 0.0;
                        item.message.clear();
                    }
                    if let Some(j) = obj.as_mut().rust_mut().jobs.iter_mut().find(|j| j.id == job_id) {
                        j.status = ItemStatus::Converting;
                        j.time = now_secs();
                    }
                    obj.as_mut().sync_jobs();
                    obj.as_mut().sync_queue();
                });
                if let Some(dir) = output.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let progress_thread = qt_thread.clone();
                let file_start = std::time::Instant::now();
                let result = pdf2word_core::convert(&input, &output, &opts, Some(&token), &mut |p| {
                    let _ = progress_thread.queue(move |mut obj| {
                        let set_item = |obj: &mut Pin<&mut qobject::Converter>, f: f64| {
                            if let Some(item) = obj.as_mut().rust_mut().queue.get_mut(index) {
                                item.progress = f;
                            }
                            obj.as_mut().set_progress((k as f64 + f) / total as f64);
                        };
                        match p {
                            Progress::Opened { pages } => obj.as_mut().append_log(&format!("  opened: {pages} page(s)")),
                            Progress::PageStarted { page, done, total: pages } => {
                                set_item(&mut obj, done as f64 / pages.max(1) as f64 * 0.5);
                                let prefix = if total > 1 { format!("File {}/{total}: ", k + 1) } else { String::new() };
                                obj.as_mut().set_status(QString::from(&format!("{prefix}analysing page {page} ({}/{pages})", done + 1)));
                            }
                            Progress::PageOcr { page } => obj.as_mut().append_log(&format!("  page {page}: OCR")),
                            Progress::PageDone { done, total: pages, .. } => {
                                set_item(&mut obj, done as f64 / pages.max(1) as f64 * 0.95);
                                obj.as_mut().sync_queue();
                            }
                            Progress::Writing => obj.as_mut().set_status(QString::from("Writing…")),
                            Progress::Warning(w) => obj.as_mut().append_log(&format!("  ⚠ {w}")),
                            Progress::Finished { .. } => {}
                        }
                    });
                });
                let secs = file_start.elapsed().as_secs_f32();
                let (status, message) = match &result {
                    Ok(r) => {
                        ok += 1;
                        let ocr = if r.ocr_pages.is_empty() { String::new() } else { format!(", OCR on {} page(s)", r.ocr_pages.len()) };
                        for f in &r.embedded_fonts {
                            if !fonts.contains(f) {
                                fonts.push(f.clone());
                            }
                        }
                        let embedded = if r.embedded_fonts.is_empty() { String::new() } else { format!(", embedded fonts: {}", r.embedded_fonts.join(", ")) };
                        let running = r.running_heads.as_ref().map(|h| format!(", {h}")).unwrap_or_default();
                        if let Some(h) = &r.running_heads {
                            heads.push(h.clone());
                        }
                        (ItemStatus::Done, format!("{} page(s), {} paragraphs, {} tables, {} images{ocr}{embedded}{running} in {secs:.1}s", r.pages, r.paragraphs, r.tables, r.images))
                    }
                    Err(e) => {
                        failed += 1;
                        (ItemStatus::Failed, format!("{e:#}"))
                    }
                };
                let _ = qt_thread.queue(move |mut obj| {
                    let mark = if status == ItemStatus::Done { "✔" } else { "✖" };
                    obj.as_mut().append_log(&format!("{mark} {message}"));
                    if let Some(j) = obj.as_mut().rust_mut().jobs.iter_mut().find(|j| j.id == job_id) {
                        j.status = status;
                        j.seconds = secs;
                        j.message = message.clone();
                    }
                    if let Some(item) = obj.as_mut().rust_mut().queue.get_mut(index) {
                        item.status = status;
                        item.progress = if status == ItemStatus::Done { 1.0 } else { 0.0 };
                        item.message = message;
                    }
                    obj.as_mut().sync_jobs();
                    obj.as_mut().sync_queue();
                });
            }
            let cancelled = token.is_cancelled();
            let secs = started.elapsed().as_secs_f32();
            let _ = qt_thread.queue(move |mut obj| {
                obj.as_mut().rust_mut().cancel = None;
                // Files interrupted by a cancel go back to waiting.
                for item in obj.as_mut().rust_mut().queue.iter_mut() {
                    if item.status == ItemStatus::Converting {
                        item.status = ItemStatus::Waiting;
                        item.progress = 0.0;
                    }
                }
                for j in obj.as_mut().rust_mut().jobs.iter_mut() {
                    if j.id >= first_job && j.id < first_job + total as u64 && matches!(j.status, ItemStatus::Waiting | ItemStatus::Converting) {
                        j.status = ItemStatus::Failed;
                        j.message = "Cancelled".into();
                    }
                }
                obj.as_mut().sync_jobs();
                obj.as_mut().set_busy(false);
                obj.as_mut().sync_queue();
                let msg = if cancelled {
                    "Cancelled".to_string()
                } else if failed == 0 {
                    let embedded = match fonts.len() {
                        0 => String::new(),
                        1..=6 => format!("; fonts embedded: {}", fonts.join(", ")),
                        n => format!("; fonts embedded: {} and {} more", fonts[..5].join(", "), n - 5),
                    };
                    let running = match heads.len() {
                        0 => String::new(),
                        1 if ok == 1 => format!("; {}", heads[0]),
                        n => format!("; running heads kept in {n} of them"),
                    };
                    let (one, many) = match opts_format {
                        OutputFormat::Docx => ("Word document", "Word documents"),
                        OutputFormat::Odt => ("OpenDocument file", "OpenDocument files"),
                        OutputFormat::Html => ("web page", "web pages"),
                        OutputFormat::Markdown => ("Markdown file", "Markdown files"),
                        OutputFormat::Epub => ("e-book", "e-books"),
                        OutputFormat::Xlsx => ("workbook", "workbooks"),
                    };
                    format!("{ok} {} created in {secs:.1}s{embedded}{running}", if ok == 1 { one } else { many })
                } else {
                    format!("{ok} converted, {failed} failed")
                };
                let success = failed == 0 && !cancelled;
                obj.as_mut().set_progress(if success { 1.0 } else { 0.0 });
                obj.as_mut().set_status(QString::from(&msg));
                obj.as_mut().finished(success, QString::from(&msg));
                // Files from the watched folder waited for this.
                obj.run_next_job();
            });
        });
    }

    pub fn cancel(mut self: Pin<&mut Self>) {
        if let Some(t) = &self.as_mut().rust_mut().cancel {
            t.cancel();
        }
        self.as_mut().set_status(QString::from("Cancelling…"));
    }

    pub fn output_url(&self) -> QUrl {
        match opt_string(self.last_output()) {
            Some(p) => path_to_url(Path::new(&p)),
            None => QUrl::default(),
        }
    }

    pub fn output_folder_url(&self) -> QUrl {
        match opt_string(self.last_output()) {
            Some(p) => Path::new(&p).parent().map(path_to_url).unwrap_or_default(),
            None => QUrl::default(),
        }
    }

    /// The selected file's current PDF (with edits).
    fn selected_source(&self) -> Option<PathBuf> {
        usize::try_from(*self.selected()).ok().and_then(|i| self.rust().queue.get(i)).map(QueueItem::source)
    }

    fn clear_page_text(mut self: Pin<&mut Self>) {
        self.as_mut().set_page_text_json(QString::from("{}"));
        self.as_mut().rust_mut().page_text = None;
        self.as_mut().rust_mut().outlined.clear();
        self.as_mut().rust_mut().annots.clear();
        self.as_mut().rust_mut().page_comments.clear();
    }

    /// All runs of the page: its text, then the runs recognised in outlines
    /// or in a scan. Once a scan is recognised its invisible OCR layer and
    /// the text written over its lines are left out: the recognised lines
    /// stand for them.
    fn runs(&self) -> Vec<pdf2word_core::edit::TextItem> {
        let lines: Vec<[f32; 4]> = self.rust().outlined.iter().filter(|t| t.scan.is_some()).map(|t| [t.x, t.y, t.x + t.w, t.y + t.h]).collect();
        // Text inside a recognised line of a scan: what an earlier edit wrote
        // there, which the line stands for now.
        let covered = |t: &pdf2word_core::edit::TextItem| {
            let (cx, cy) = (t.x + t.w / 2.0, t.y + t.h / 2.0);
            lines.iter().any(|b| cx >= b[0] && cx <= b[2] && cy >= b[1] && cy <= b[3])
        };
        let scan = !lines.is_empty();
        let mut v: Vec<_> = self.rust().page_text.as_ref().map(|p| p.items.iter().filter(|t| !(scan && (t.invisible || covered(t)))).cloned().collect()).unwrap_or_default();
        v.extend(self.rust().outlined.iter().cloned());
        v
    }

    fn set_page_text_value(mut self: Pin<&mut Self>, pt: pdf2word_core::edit::PageText) {
        self.as_mut().rust_mut().page_text = Some(pt);
        self.as_mut().publish_page_text();
    }

    fn publish_page_text(mut self: Pin<&mut Self>) {
        let Some(pt) = self.rust().page_text.clone() else { return };
        let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        let items: Vec<Value> = self
            .runs()
            .iter()
            .enumerate()
            .map(|(i, t)| {
                json!({
                    "i": i, "text": t.text, "x": t.x, "y": t.y, "w": t.w, "h": t.h,
                    "font": t.font, "size": (t.size as f64 * 10.0).round() / 10.0, "bold": t.bold, "italic": t.italic,
                    "color": hex(t.color), "invisible": t.invisible, "rtl": t.rtl, "vertical": t.vertical, "outlined": t.outlined, "scan": t.scan.is_some(),
                    "paragraph": if t.outlined { -1 } else { t.paragraph as i64 },
                    "serif": t.font.to_ascii_lowercase().contains("serif") && !t.font.to_ascii_lowercase().contains("sans")
                        || ["times", "roman", "cmr", "georgia", "garamond", "cambria"].iter().any(|k| t.font.to_ascii_lowercase().contains(k)),
                })
            })
            .collect();
        let paras: Vec<Value> = pt
            .paragraphs
            .iter()
            .enumerate()
            .map(|(i, p)| json!({ "i": i, "items": p.items, "text": p.text, "x": p.x, "y": p.y, "w": p.w, "h": p.h, "lines": p.lines,
                "align": format!("{:?}", p.align).to_lowercase(), "role": p.role }))
            .collect();
        let images: Vec<Value> = pt.images.iter().enumerate().map(|(i, im)| json!({ "i": i, "x": im.x, "y": im.y, "w": im.w, "h": im.h })).collect();
        let shapes: Vec<Value> = pt
            .shapes
            .iter()
            .enumerate()
            .map(|(i, s)| json!({ "i": i, "x": s.x, "y": s.y, "w": s.w, "h": s.h, "fill": s.fill.map(hex), "stroke": s.stroke.map(hex), "width": s.line_width }))
            .collect();
        let mut cells: Vec<Value> = Vec::new();
        let mut tables: Vec<Value> = Vec::new();
        for (ti, t) in pt.tables.iter().enumerate() {
            tables.push(json!({ "x": t.x, "y": t.y, "w": t.w, "h": t.h, "rows": t.rows, "cols": t.cols }));
            for c in &t.cells {
                cells.push(json!({ "i": cells.len(), "table": ti, "row": c.row, "col": c.col, "x": c.x, "y": c.y, "w": c.w, "h": c.h,
                    "text": c.text, "lines": c.text.lines().count().max(1), "align": "left" }));
            }
        }
        let annots: Vec<Value> = self
            .rust()
            .annots
            .iter()
            .enumerate()
            .map(|(i, a)| {
                json!({ "i": i, "kind": format!("{:?}", a.kind), "name": a.name, "value": a.value, "options": a.options, "on": a.on_state,
                    "x": a.x, "y": a.y, "w": a.w, "h": a.h, "multiline": a.multiline, "readOnly": a.read_only, "maxLen": a.max_len })
            })
            .collect();
        let links: Vec<Value> = self
            .rust()
            .links
            .iter()
            .map(|l| {
                use pdf2word_core::edit::LinkTarget;
                let (kind, label) = match &l.target {
                    LinkTarget::Uri(u) => ("uri", u.clone()),
                    LinkTarget::Page { page, .. } => ("page", format!("Page {}", page + 1)),
                    LinkTarget::Other(s) => ("other", if s.is_empty() { "Another kind of link".to_string() } else { format!("{s} link") }),
                };
                json!({ "annot": l.annot, "x": l.x, "y": l.y, "w": l.w, "h": l.h, "kind": kind, "label": label })
            })
            .collect();
        let comments: Vec<Value> = self
            .rust()
            .page_comments
            .iter()
            .map(|c| {
                use pdf2word_core::edit::ReviewState;
                let state = match &c.state {
                    Some((st, by)) if *st != ReviewState::None => json!({ "state": format!("{st:?}"), "by": by }),
                    _ => Value::Null,
                };
                let color = c.color.map(|k| format!("#{:02x}{:02x}{:02x}", k[0], k[1], k[2]));
                json!({ "annot": c.annot, "kind": format!("{:?}", c.kind), "author": c.author, "text": c.text, "date": c.modified,
                    "x": c.x, "y": c.y, "w": c.w, "h": c.h, "color": color, "replyTo": c.reply_to, "state": state })
            })
            .collect();
        let v = json!({ "w": pt.width, "h": pt.height, "outlined": pt.outlined_shapes, "scanned": pt.scanned, "links": links, "comments": comments, "recognised": !self.rust().outlined.is_empty(), "items": items,
            "paragraphs": paras, "images": images, "shapes": shapes, "tables": tables, "cells": cells, "annots": annots });
        // The page's language, for checking short pieces being typed.
        let sample: String = self.runs().iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ");
        self.as_mut().rust_mut().page_lang = (sample.chars().count() >= 40).then(|| pdf2word_core::edit::Speller::language_of(&sample, None));
        self.as_mut().set_page_text_json(QString::from(&v.to_string()));
    }

    pub fn set_edit_mode_on(mut self: Pin<&mut Self>, on: bool) {
        self.as_mut().set_edit_mode(on);
        self.as_mut().drop_pending();
        if !on {
            self.clear_page_text();
            return;
        }
        let page = *self.preview_page();
        self.show_page(page);
    }

    /// Forgets a preview (and shows the page as it is when it was shown).
    fn drop_pending(mut self: Pin<&mut Self>) {
        if let Some((_, path, _)) = self.as_mut().rust_mut().preview_edit.take() {
            let _ = std::fs::remove_file(path);
        }
        self.as_mut().rust_mut().queued_preview = None;
        if *self.previewing() {
            self.as_mut().set_previewing(false);
        }
    }

    /// Runs an edit of the selected file in the background. With a `preview`
    /// key the result is only shown; otherwise it becomes the file's new version.
    fn run_edit(mut self: Pin<&mut Self>, what: String, job: EditJob, preview: Option<String>) {
        if *self.busy() {
            return;
        }
        if *self.edit_busy() {
            if let Some(key) = preview {
                self.as_mut().rust_mut().queued_preview = Some((key, what, job));
            }
            return;
        }
        let Some(source) = self.selected_source() else { return };
        let input = PathBuf::from(self.input_path().to_string());
        let password = opt_string(self.password());
        let page = *self.preview_page();
        self.as_mut().set_edit_busy(true);
        if preview.is_none() {
            self.as_mut().set_status(QString::from(&format!("{what}…")));
        }
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let n = PREVIEW_COUNTER.fetch_add(1, Ordering::SeqCst);
            let out = std::env::temp_dir().join(format!("pdf2word-edit-{}-{n}.pdf", std::process::id()));
            let result = job(&source, password.as_deref(), &out);
            let png = match (&result, &preview) {
                (Ok(_), Some(_)) => {
                    let png = std::env::temp_dir().join(format!("pdf2word-preview-{}-{n}.png", std::process::id()));
                    pdf2word_core::render_page_png(&out, password.as_deref(), (page - 1).max(0) as usize, 1200, &png, None).ok().map(|_| png)
                }
                _ => None,
            };
            let _ = qt_thread.queue(move |mut obj| {
                obj.as_mut().set_edit_busy(false);
                let index = obj.rust().queue.iter().position(|q| q.input == input);
                let current = obj.selected_source();
                match (result, preview) {
                    (Ok((_, notes)), Some(key)) => {
                        // Still the same page of the same version?
                        if current.as_deref() == Some(source.as_path()) && *obj.preview_page() == page && *obj.edit_mode() {
                            obj.as_mut().rust_mut().preview_notes = notes;
                            if let Some((_, old, _)) = obj.as_mut().rust_mut().preview_edit.replace((key, out, source)) {
                                let _ = std::fs::remove_file(old);
                            }
                            if let Some(png) = png {
                                if let Some(old) = url_to_path(obj.preview_source()) {
                                    let _ = std::fs::remove_file(old);
                                }
                                obj.as_mut().set_preview_source(path_to_url(&png));
                                obj.as_mut().set_previewing(true);
                            }
                        } else {
                            let _ = std::fs::remove_file(&out);
                        }
                    }
                    (Ok((changes, notes)), None) if changes > 0 && index.is_some() => {
                        let index = index.unwrap();
                        obj.as_mut().commit_version(index, out, &what, &notes);
                    }
                    (Ok(_), None) => {
                        let _ = std::fs::remove_file(&out);
                        obj.as_mut().set_status(QString::from(&format!("{what}: nothing changed")));
                    }
                    (Err(e), preview) => {
                        let _ = std::fs::remove_file(&out);
                        obj.as_mut().set_status(QString::from(&format!("{what} failed: {e:#}")));
                        if preview.is_none() {
                            obj.as_mut().append_log(&format!("✖ {what} failed: {e:#}"));
                        }
                    }
                }
                if let Some((key, what, job)) = obj.as_mut().rust_mut().queued_preview.take() {
                    obj.as_mut().run_edit(what, job, Some(key));
                }
            });
        });
    }

    /// Makes `out` the new version of queue item `index`.
    fn commit_version(mut self: Pin<&mut Self>, index: usize, out: PathBuf, what: &str, notes: &[String]) {
        let mut failed = None;
        if let Some(item) = self.as_mut().rust_mut().queue.get_mut(index) {
            // Into the file's session folder, where it outlives this run:
            // only the bytes the edit appended are kept for undo.
            if let Err(e) = item.history.commit_labelled(&out, what) {
                failed = Some(format!("{e:#}"));
                let _ = std::fs::remove_file(&out);
            }
            item.save_session();
            if item.status == ItemStatus::Done {
                item.status = ItemStatus::Waiting;
                item.progress = 0.0;
            }
        }
        for n in notes {
            self.as_mut().append_log(&format!("  ⚠ {n}"));
        }
        if failed.is_none() {
            self.as_mut().auto_save_item(index);
        }
        let msg = match (&failed, notes.first()) {
            (Some(e), _) => format!("{what} could not be kept: {e}"),
            (None, Some(n)) => format!("{what}: done — {n}"),
            (None, None) => format!("{what}: done"),
        };
        if failed.is_some() {
            self.as_mut().append_log(&format!("✖ {msg}"));
        }
        self.as_mut().set_status(QString::from(&msg));
        self.as_mut().set_previewing(false);
        self.as_mut().sync_queue();
        let goto = self.as_mut().rust_mut().goto_after_edit.take();
        if *self.selected() == index as i32 {
            self.as_mut().refresh_page_count();
            let page = goto.unwrap_or(*self.preview_page());
            self.show_page(page);
        }
    }

    /// Reads the page count of the selected file's current version again.
    fn refresh_page_count(mut self: Pin<&mut Self>) {
        let Some(source) = self.selected_source() else { return };
        let password = opt_string(self.password());
        if let Ok(pdfium) = pdf2word_core::load_pdfium(None) {
            if let Ok(doc) = pdfium.load_pdf_from_file(&source, password.as_deref()) {
                let n = doc.pages().len();
                drop(doc);
                self.as_mut().set_page_count(n);
                let info = self.document_info().to_string();
                if let Some(rest) = info.split_once(" page").map(|(a, b)| (a.rsplit_once(' ').map(|x| x.0).unwrap_or(""), b)) {
                    let prefix = if rest.0.is_empty() { String::new() } else { format!("{} ", rest.0) };
                    let plural = if n == 1 { "" } else { "s" };
                    let tail = rest.1.trim_start_matches('s');
                    self.as_mut().set_document_info(QString::from(&format!("{prefix}{n} page{plural}{tail}")));
                }
            }
        }
    }

    /// Applies `edits` (or shows them, with a preview key).
    fn apply(mut self: Pin<&mut Self>, what: &str, edits: Vec<pdf2word_core::edit::TextEdit>, preview: bool) {
        if edits.is_empty() {
            if preview {
                self.cancel_preview();
            }
            return;
        }
        let key = format!("{edits:?}");
        let source = self.selected_source();
        if !preview {
            // The preview of exactly this edit is ready: keep it.
            let ready = match (&self.rust().preview_edit, &source) {
                (Some((k, path, base)), Some(src)) if *k == key && base == src && path.is_file() => Some(path.clone()),
                _ => None,
            };
            if let Some(path) = ready {
                self.as_mut().rust_mut().preview_edit = None;
                let input = PathBuf::from(self.input_path().to_string());
                let notes = std::mem::take(&mut self.as_mut().rust_mut().preview_notes);
                if let Some(src) = &source {
                    spawn_quality_check(
                        self.qt_thread(),
                        src,
                        &path,
                        opt_string(self.password()),
                        edits,
                    );
                }
                if let Some(index) = self.rust().queue.iter().position(|q| q.input == input) {
                    self.commit_version(index, path, what, &notes);
                }
                return;
            }
            self.as_mut().drop_pending();
        }
        let check = (!preview).then(|| self.qt_thread());
        self.run_edit(
            what.to_string(),
            Box::new(move |src, pw, out| {
                let r = pdf2word_core::edit::apply_edits(src, pw, &edits, out, None)?;
                // Applied edits are checked afterwards, without holding them up.
                if let Some(qt) = check {
                    spawn_quality_check(qt, src, out, pw.map(str::to_string), edits);
                }
                Ok((1, r.notes))
            }),
            preview.then_some(key),
        );
    }

    fn page_index(&self) -> usize {
        (*self.preview_page() - 1).max(0) as usize
    }

    /// The edit for run `index` with new text and style.
    fn run_edits(&self, index: i32, text: &QString, fit: bool, style: &QString) -> Vec<pdf2word_core::edit::TextEdit> {
        use pdf2word_core::edit::{NewTextStyle, StyleChange, TextEdit};
        let Some(item) = usize::try_from(index).ok().and_then(|i| self.runs().get(i).cloned()) else { return Vec::new() };
        let text = text.to_string();
        let st: Value = serde_json::from_str(&style.to_string()).unwrap_or(Value::Null);
        let page = self.page_index();
        let mut change = parse_change(&st);
        change.bold = change.bold.filter(|b| *b != item.bold);
        change.italic = change.italic.filter(|b| *b != item.italic);
        change.size = change.size.filter(|v| (*v - item.size).abs() > 0.05);
        change.color = change.color.filter(|c| *c != item.color);
        if item.outlined {
            let family = if item.font.contains("(serif)") {
                "serif"
            } else if item.font.contains("monospace") {
                "mono"
            } else {
                ""
            };
            // A scan's lines name the installed font that looks like them.
            let family = if item.scan.is_some() { item.font.as_str() } else { family };
            let style = NewTextStyle { family: family.into(), bold: change.bold.unwrap_or(item.bold), italic: change.italic.unwrap_or(item.italic), ..Default::default() };
            if let Some(at) = item.scan.clone() {
                // A line of a scan: only the words that change are rewritten
                // in the picture. A new style rewrites the whole line.
                let restyled = change != pdf2word_core::edit::StyleChange::default();
                let at = if restyled { pdf2word_core::edit::ScanBox { words: Vec::new(), ..at } } else { at };
                if text == item.text && !restyled {
                    return Vec::new();
                }
                return vec![TextEdit::ScanText { page, at, text, size: change.size.unwrap_or(item.size), color: change.color.unwrap_or(item.color), style, fit }];
            }
            return vec![TextEdit::Outlined {
                page,
                x: item.x,
                y: item.y,
                w: item.w,
                h: item.h,
                baseline: item.baseline,
                text,
                size: change.size.unwrap_or(item.size),
                color: change.color.unwrap_or(item.color),
                style,
                fit,
            }];
        }
        if change != StyleChange::default() {
            let text = (text != item.text).then_some(text);
            return vec![TextEdit::Restyle { page, objects: item.objects, text, change, fit }];
        }
        if text == item.text {
            return Vec::new();
        }
        vec![TextEdit::Replace { page, objects: item.objects, text, fit }]
    }

    pub fn edit_run(self: Pin<&mut Self>, index: i32, text: &QString, fit: bool, style: &QString) {
        let edits = self.run_edits(index, text, fit, style);
        self.apply("Changing text", edits, false);
    }

    pub fn preview_run(self: Pin<&mut Self>, index: i32, text: &QString, fit: bool, style: &QString) {
        let edits = self.run_edits(index, text, fit, style);
        self.apply("Preview", edits, true);
    }

    /// The edit of paragraph `index`; `extra` is JSON with `format` (see
    /// [`parse_format`]) and `spans` (see [`parse_spans`]).
    fn paragraph_edits(&self, index: i32, text: &QString, fit: bool, push_down: bool, flow: bool, extra: &QString) -> Vec<pdf2word_core::edit::TextEdit> {
        let Some(pt) = self.rust().page_text.as_ref() else { return Vec::new() };
        let Some(p) = usize::try_from(index).ok().and_then(|i| pt.paragraphs.get(i)) else { return Vec::new() };
        let text = text.to_string();
        let extra: Value = serde_json::from_str(&extra.to_string()).unwrap_or(Value::Null);
        let mut format = extra.get("format").map(parse_format).unwrap_or_default();
        let mut spans = extra.get("spans").map(parse_spans).unwrap_or_default();
        // A paragraph of vertical writing has one look and its own layout:
        // only its text changes here (its size and colour change by column).
        if p.items.iter().filter_map(|i| pt.items.get(*i)).any(|i| i.vertical) {
            format = Default::default();
            spans.clear();
        }
        if text == p.text && spans.is_empty() && format == Default::default() {
            return Vec::new();
        }
        let objects = p.items.iter().filter_map(|i| pt.items.get(*i)).flat_map(|i| i.objects.clone()).collect();
        vec![pdf2word_core::edit::TextEdit::Paragraph { page: self.page_index(), objects, text, fit, push_down, flow, spans, format }]
    }

    pub fn edit_paragraph(self: Pin<&mut Self>, index: i32, text: &QString, fit: bool, push_down: bool, flow: bool, extra: &QString) {
        let edits = self.paragraph_edits(index, text, fit, push_down, flow, extra);
        self.apply("Changing the paragraph", edits, false);
    }

    pub fn preview_paragraph(self: Pin<&mut Self>, index: i32, text: &QString, fit: bool, push_down: bool, flow: bool, extra: &QString) {
        let edits = self.paragraph_edits(index, text, fit, push_down, flow, extra);
        self.apply("Preview", edits, true);
    }

    pub fn apply_looks(mut self: Pin<&mut Self>, looks: &QString, paragraphs: bool) {
        let looks: Value = serde_json::from_str(&looks.to_string()).unwrap_or(Value::Null);
        let mut edits = Vec::new();
        for l in looks.as_array().into_iter().flatten() {
            let Some(i) = l.get("i").and_then(Value::as_i64).and_then(|i| i32::try_from(i).ok()) else { continue };
            let style = l.get("style").cloned().unwrap_or_else(|| json!({}));
            if paragraphs {
                let Some(text) = self.rust().page_text.as_ref().and_then(|pt| pt.paragraphs.get(i as usize)).map(|p| p.text.clone()) else { continue };
                let mut span = style.clone();
                if let Some(o) = span.as_object_mut() {
                    o.insert("start".into(), json!(0));
                    o.insert("end".into(), json!(text.chars().count()));
                }
                let extra = json!({ "format": l.get("format").cloned().unwrap_or_else(|| json!({})), "spans": [span] });
                edits.extend(self.paragraph_edits(i, &QString::from(&text), false, true, false, &QString::from(&extra.to_string())));
            } else {
                let Some(text) = self.runs().get(i as usize).map(|t| t.text.clone()) else { continue };
                edits.extend(self.run_edits(i, &QString::from(&text), false, &QString::from(&style.to_string())));
            }
        }
        if edits.is_empty() {
            self.as_mut().set_status(QString::from("The text already looks like that."));
            return;
        }
        self.apply("Applying the look", edits, false);
    }

    fn cell_edits(&self, index: i32, text: &QString, fit: bool) -> Vec<pdf2word_core::edit::TextEdit> {
        let Some(pt) = self.rust().page_text.as_ref() else { return Vec::new() };
        let Some(c) = usize::try_from(index).ok().and_then(|i| pt.tables.iter().flat_map(|t| t.cells.iter()).nth(i)) else { return Vec::new() };
        let text = text.to_string();
        if text == c.text {
            return Vec::new();
        }
        let objects = c.items.iter().filter_map(|i| pt.items.get(*i)).flat_map(|i| i.objects.clone()).collect();
        vec![pdf2word_core::edit::TextEdit::Cell { page: self.page_index(), x: c.x, y: c.y, w: c.w, h: c.h, objects, text, fit }]
    }

    pub fn edit_cell(self: Pin<&mut Self>, index: i32, text: &QString, fit: bool) {
        let edits = self.cell_edits(index, text, fit);
        self.apply("Changing the cell", edits, false);
    }

    pub fn preview_cell(self: Pin<&mut Self>, index: i32, text: &QString, fit: bool) {
        let edits = self.cell_edits(index, text, fit);
        self.apply("Preview", edits, true);
    }

    pub fn cancel_preview(mut self: Pin<&mut Self>) {
        let was = *self.previewing() || self.rust().preview_edit.is_some();
        self.as_mut().drop_pending();
        if was {
            let page = *self.preview_page();
            self.show_page(page);
        }
    }

    pub fn delete_items(self: Pin<&mut Self>, indices: &QString) {
        use pdf2word_core::edit::{NewTextStyle, TextEdit};
        let idx: Vec<usize> = serde_json::from_str(&indices.to_string()).unwrap_or_default();
        let runs = self.runs();
        let page = self.page_index();
        let edits: Vec<TextEdit> = idx
            .iter()
            .filter_map(|i| runs.get(*i))
            .map(|it| {
                if let Some(at) = it.scan.clone() {
                    TextEdit::ScanText { page, at, text: String::new(), size: it.size, color: it.color, style: NewTextStyle::default(), fit: false }
                } else if it.outlined {
                    TextEdit::Outlined {
                        page,
                        x: it.x,
                        y: it.y,
                        w: it.w,
                        h: it.h,
                        baseline: it.baseline,
                        text: String::new(),
                        size: it.size,
                        color: it.color,
                        style: NewTextStyle::default(),
                        fit: false,
                    }
                } else {
                    TextEdit::Delete { page, objects: it.objects.clone() }
                }
            })
            .collect();
        let what = if edits.len() == 1 { "Deleting text".to_string() } else { format!("Deleting {} lines", edits.len()) };
        self.apply(&what, edits, false);
    }

    pub fn move_text(self: Pin<&mut Self>, index: i32, dx: f64, dy: f64) {
        let Some(item) = usize::try_from(index).ok().and_then(|i| self.runs().get(i).cloned()) else { return };
        if item.outlined || (dx.abs() < 1e-4 && dy.abs() < 1e-4) {
            return;
        }
        let edit = pdf2word_core::edit::TextEdit::Move { page: self.page_index(), objects: item.objects, dx: dx as f32, dy: dy as f32 };
        self.apply("Moving text", vec![edit], false);
    }

    pub fn set_annotation(self: Pin<&mut Self>, index: i32, text: &QString) {
        let Some(a) = usize::try_from(index).ok().and_then(|i| self.rust().annots.get(i).cloned()) else { return };
        let text = text.to_string();
        if text == a.value {
            return;
        }
        let edit = pdf2word_core::edit::TextEdit::AnnotationText { page: a.page, annot: a.annot, text };
        let what = if a.name.is_empty() { "Changing the note".to_string() } else { format!("Filling in {}", a.name) };
        self.apply(&what, vec![edit], false);
    }

    pub fn join_items(self: Pin<&mut Self>, indices: &QString, paragraphs: bool) {
        let mut idx: Vec<usize> = serde_json::from_str(&indices.to_string()).unwrap_or_default();
        idx.sort_unstable();
        idx.dedup();
        let Some(pt) = self.rust().page_text.as_ref() else { return };
        let mut objects = Vec::new();
        let mut texts = Vec::new();
        if paragraphs {
            for p in idx.iter().filter_map(|i| pt.paragraphs.get(*i)) {
                objects.extend(p.items.iter().filter_map(|i| pt.items.get(*i)).flat_map(|i| i.objects.clone()));
                texts.push(p.text.clone());
            }
        } else {
            // Lines in reading order: top to bottom, left to right.
            let mut items: Vec<&pdf2word_core::edit::TextItem> = idx.iter().filter_map(|i| pt.items.get(*i)).collect();
            items.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
            for it in items {
                objects.extend(it.objects.clone());
                texts.push(it.text.trim().to_string());
            }
        }
        if objects.is_empty() || (paragraphs && texts.len() < 2) {
            return;
        }
        let text = texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
        let edit = pdf2word_core::edit::TextEdit::Paragraph { page: self.page_index(), objects, text, fit: false, push_down: true, flow: false, spans: Vec::new(), format: Default::default() };
        let what = if paragraphs { "Joining paragraphs" } else { "Making a paragraph of the lines" };
        self.apply(what, vec![edit], false);
    }

    pub fn check_spelling(mut self: Pin<&mut Self>) {
        let Some(source) = self.selected_source() else { return };
        if *self.find_busy() {
            return;
        }
        let password = opt_string(self.password());
        self.as_mut().set_find_busy(true);
        self.as_mut().set_status(QString::from("Checking the spelling…"));
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let result = pdf2word_core::edit::spell_check(&source, password.as_deref(), None, &[], None);
            let _ = qt_thread.queue(move |mut obj| {
                obj.as_mut().set_find_busy(false);
                match result {
                    Ok(check) => {
                        let v: Vec<Value> = check
                            .misspellings
                            .iter()
                            .enumerate()
                            .map(|(i, m)| json!({ "i": i, "page": m.found.page + 1, "before": m.found.before, "found": m.found.found, "after": m.found.after, "suggestions": m.suggestions }))
                            .collect();
                        let mut msg = format!("{} unknown word{}", v.len(), if v.len() == 1 { "" } else { "s" });
                        if !check.missing_dictionaries.is_empty() {
                            msg.push_str(&format!(" — no dictionary for {} (not checked)", check.missing_dictionaries.join(", ")));
                        }
                        obj.as_mut().set_status(QString::from(&msg));
                        obj.as_mut().rust_mut().matches = check.misspellings.into_iter().map(|m| m.found).collect();
                        obj.as_mut().rust_mut().matches_source = source;
                        obj.as_mut().set_find_json(QString::from(&Value::Array(v).to_string()));
                    }
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Spell check failed: {e:#}"))),
                }
            });
        });
    }

    fn speller(self: Pin<&mut Self>) -> (&mut pdf2word_core::edit::Speller, Option<String>) {
        let r = self.rust_mut().get_mut();
        let lang = r.page_lang.clone();
        (r.speller.get_or_insert_with(pdf2word_core::edit::Speller::new), lang)
    }

    pub fn spell_marks(self: Pin<&mut Self>, text: &QString) -> QString {
        let text = text.to_string();
        let (speller, page_lang) = self.speller();
        let lang = pdf2word_core::edit::Speller::language_of(&text, page_lang.as_deref());
        // Char positions to the UTF-16 positions of QML strings.
        let mut u16_at = Vec::with_capacity(text.len() + 1);
        let mut n = 0;
        for c in text.chars() {
            u16_at.push(n);
            n += c.len_utf16();
        }
        u16_at.push(n);
        let marks: Vec<[usize; 2]> = speller.unknown_words(&text, &lang).into_iter().map(|(s, e)| [u16_at[s], u16_at[e]]).collect();
        QString::from(&serde_json::to_string(&marks).unwrap_or_default())
    }

    pub fn spell_suggest(self: Pin<&mut Self>, word: &QString) -> QString {
        let word = word.to_string();
        let (speller, page_lang) = self.speller();
        let lang = page_lang.unwrap_or_else(|| "en".into());
        QString::from(&serde_json::to_string(&speller.suggest(&word, &lang)).unwrap_or_default())
    }

    pub fn spell_accept(mut self: Pin<&mut Self>, word: &QString, remember: bool) {
        let word = word.to_string();
        let (speller, _) = self.as_mut().speller();
        if !remember {
            speller.ignore(&word);
            return;
        }
        if let Err(e) = speller.add_to_dictionary(&word) {
            self.as_mut().set_status(QString::from(&format!("Could not add “{word}” to the dictionary: {e:#}")));
        }
    }

    pub fn check_glyphs(mut self: Pin<&mut Self>, index: i32, text: &QString) {
        let Some(item) = usize::try_from(index).ok().and_then(|i| self.runs().get(i).cloned()) else { return };
        let text = text.to_string();
        let Some(source) = self.selected_source() else { return };
        if item.outlined || text == item.text {
            self.as_mut().set_glyph_hint(QString::default());
            return;
        }
        let password = opt_string(self.password());
        let page = self.page_index();
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let hint = match pdf2word_core::edit::check_glyphs(&source, password.as_deref(), page, &item.objects, &text, None) {
                Ok(g) if !g.missing.is_empty() => {
                    let chars: String = g.missing.iter().take(12).collect();
                    match g.substitute {
                        Some(sub) => format!("{} lacks “{chars}”: set in {sub}", g.font),
                        None => format!("{} lacks “{chars}” and no installed font has them", g.font),
                    }
                }
                _ => String::new(),
            };
            let _ = qt_thread.queue(move |mut obj| obj.as_mut().set_glyph_hint(QString::from(&hint)));
        });
    }

    /// Moves several runs at once (one undo step).
    pub fn move_items(self: Pin<&mut Self>, indices: &QString, dx: f64, dy: f64) {
        let idx: Vec<usize> = serde_json::from_str(&indices.to_string()).unwrap_or_default();
        if dx.abs() < 1e-5 && dy.abs() < 1e-5 {
            return;
        }
        let runs = self.runs();
        let page = self.page_index();
        let edits: Vec<_> = idx
            .iter()
            .filter_map(|i| runs.get(*i))
            .filter(|it| !it.outlined)
            .map(|it| pdf2word_core::edit::TextEdit::Move { page, objects: it.objects.clone(), dx: dx as f32, dy: dy as f32 })
            .collect();
        if !edits.is_empty() {
            self.apply("Moving text", edits, false);
        }
    }

    /// Adds several pieces of text at once (pasting): a JSON array of
    /// `{x, y, text, size, style}` with `style` as for [`Self::insert_text`].
    pub fn insert_items(self: Pin<&mut Self>, items: &QString) {
        let v: Value = serde_json::from_str(&items.to_string()).unwrap_or(Value::Null);
        let page = self.page_index();
        let edits: Vec<_> = v
            .as_array()
            .map(|a| a.iter().filter_map(|it| new_text_edit(page, it)).collect())
            .unwrap_or_default();
        if !edits.is_empty() {
            self.apply("Pasting text", edits, false);
        }
    }

    pub fn insert_text(self: Pin<&mut Self>, x: f64, y: f64, text: &QString, size: f64, style: &QString) {
        let st: Value = serde_json::from_str(&style.to_string()).unwrap_or(Value::Null);
        let item = json!({ "x": x, "y": y, "text": text.to_string(), "size": size, "style": st });
        let Some(edit) = new_text_edit(self.page_index(), &item) else { return };
        self.apply("Adding text", vec![edit], false);
    }

    pub fn insert_story(self: Pin<&mut Self>, frames: &QString, text: &QString, size: f64, style: &QString, paragraph: i32) {
        use pdf2word_core::edit::{Frame, TextEdit};
        let page = self.page_index();
        let f = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let mut boxes: Vec<Frame> = serde_json::from_str::<Value>(&frames.to_string())
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .map(|v| Frame { page: v.get("page").and_then(Value::as_u64).unwrap_or(page as u64) as usize, x: f(v, "x"), y: f(v, "y"), w: f(v, "w"), h: f(v, "h") })
            .filter(|b| b.w > 0.0 && b.h > 0.0)
            .collect();
        let mut edits = Vec::new();
        if paragraph >= 0 {
            let Some(pt) = self.rust().page_text.as_ref() else { return };
            let Some(p) = pt.paragraphs.get(paragraph as usize) else { return };
            let objects = p.items.iter().filter_map(|i| pt.items.get(*i)).flat_map(|i| i.objects.clone()).collect();
            edits.push(TextEdit::Delete { page, objects });
            boxes.insert(0, Frame { page, x: p.x, y: p.y, w: p.w, h: p.h * 1.02 });
        }
        let st: Value = serde_json::from_str(&style.to_string()).unwrap_or(Value::Null);
        let item = json!({ "x": 0.0, "y": 0.0, "text": text.to_string(), "size": size, "style": st });
        let Some(TextEdit::Insert { text, size, color, style, .. }) = new_text_edit(page, &item) else { return };
        if boxes.is_empty() {
            return;
        }
        edits.push(TextEdit::Story { frames: boxes, text, size, color, style: pdf2word_core::edit::NewTextStyle { width: None, ..style } });
        self.apply(if paragraph >= 0 { "Flowing the paragraph" } else { "Adding text" }, edits, false);
    }

    pub fn find_text(mut self: Pin<&mut Self>, query: &QString, match_case: bool, whole_word: bool, options: &QString) {
        let query = query.to_string();
        let Some(source) = self.selected_source() else { return };
        let (regex, filter) = parse_find(&serde_json::from_str(&options.to_string()).unwrap_or(Value::Null));
        if (query.is_empty() && filter.is_empty()) || *self.find_busy() {
            return;
        }
        let password = opt_string(self.password());
        self.as_mut().set_find_busy(true);
        self.as_mut().set_status(QString::from("Searching…"));
        let cancel = CancelToken::new();
        self.as_mut().rust_mut().find_cancel = Some(cancel.clone());
        // Screenshot demo: Stop pressed once this many pages are searched.
        let stop_after: Option<usize> = self.edit_demo().to_string().strip_prefix("findstop:").and_then(|r| r.split(':').next()?.parse().ok());
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let opts = pdf2word_core::edit::FindOptions { match_case, whole_word, regex };
            // On a long document the matches so far are shown while the search
            // goes on, a few times a second.
            let mut last = std::time::Instant::now();
            let mut shown = usize::MAX;
            let mut progress = |done: usize, total: usize, so_far: &[pdf2word_core::edit::Match]| {
                if stop_after.is_some_and(|n| done >= n) {
                    cancel.cancel();
                }
                if done == total || last.elapsed() < std::time::Duration::from_millis(300) {
                    return;
                }
                last = std::time::Instant::now();
                let new = (shown != so_far.len()).then(|| so_far.to_vec());
                shown = so_far.len();
                let (source, count) = (source.clone(), so_far.len());
                let _ = qt_thread.queue(move |mut obj| {
                    if !*obj.find_busy() {
                        return;
                    }
                    obj.as_mut().set_status(QString::from(&format!("Searching… page {} of {total} ({count} found)", done + 1)));
                    if let Some(matches) = new {
                        show_matches(obj.as_mut(), matches, source);
                    }
                });
            };
            let result = pdf2word_core::edit::find_text_progress(&source, password.as_deref(), &query, opts, &filter, None, Some(&cancel), &mut progress);
            let stopped = cancel.is_cancelled();
            let _ = qt_thread.queue(move |mut obj| {
                obj.as_mut().set_find_busy(false);
                obj.as_mut().rust_mut().find_cancel = None;
                match result {
                    Ok(matches) => {
                        let n = matches.len();
                        let what = format!("{n} match{}", if n == 1 { "" } else { "es" });
                        obj.as_mut().set_status(QString::from(&if stopped { format!("Search stopped: {what} so far") } else { format!("{what} found") }));
                        show_matches(obj.as_mut(), matches, source);
                    }
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Search failed: {e:#}"))),
                }
            });
        });
    }

    pub fn stop_find(self: Pin<&mut Self>) {
        if let Some(c) = &self.rust().find_cancel {
            c.cancel();
        }
    }

    pub fn replace_found(mut self: Pin<&mut Self>, indices: &QString, replacement: &QString, style: &QString) {
        let idx: Vec<usize> = serde_json::from_str(&indices.to_string()).unwrap_or_default();
        let replacement = replacement.to_string();
        let change = parse_change(&serde_json::from_str(&style.to_string()).unwrap_or(Value::Null));
        if self.selected_source().as_ref() != Some(&self.rust().matches_source) {
            self.as_mut().set_status(QString::from("The document changed: search again"));
            return;
        }
        let chosen: Vec<pdf2word_core::edit::Match> = idx.iter().filter_map(|i| self.rust().matches.get(*i).cloned()).collect();
        if chosen.is_empty() {
            return;
        }
        let n = chosen.len();
        self.as_mut().set_find_json(QString::from("[]"));
        self.as_mut().rust_mut().matches.clear();
        self.as_mut().drop_pending();
        self.run_edit(
            format!("Replacing {n} match{}", if n == 1 { "" } else { "es" }),
            Box::new(move |src, pw, out| {
                let r = pdf2word_core::edit::replace_matches_styled(src, pw, &chosen, &replacement, &change, out, None)?;
                Ok((n, r.notes))
            }),
            None,
        );
    }

    pub fn recognize_outlined(mut self: Pin<&mut Self>) {
        let Some(source) = self.selected_source() else { return };
        if *self.ocr_busy() {
            return;
        }
        let input = PathBuf::from(self.input_path().to_string());
        let page = *self.preview_page();
        let password = opt_string(self.password());
        let language = opt_string(self.ocr_language()).unwrap_or_else(|| "auto".into());
        let scanned = self.rust().page_text.as_ref().is_some_and(|pt| pt.scanned);
        let what = if scanned { "scanned" } else { "outlined" };
        self.as_mut().rust_mut().ocr_pages.insert((input.clone(), page));
        if scanned {
            self.as_mut().rust_mut().scan_pages.insert((input.clone(), page));
        }
        self.as_mut().set_ocr_busy(true);
        self.as_mut().set_status(QString::from(&format!("Recognising {what} text…")));
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let result = recognise(&source, password.as_deref(), page, &language, scanned);
            let _ = qt_thread.queue(move |mut obj| {
                if *obj.preview_page() != page || obj.input_path().to_string() != input.to_string_lossy() {
                    obj.as_mut().set_ocr_busy(false);
                    return;
                }
                match result {
                    Ok(items) => {
                        let n = items.len();
                        obj.as_mut().rust_mut().outlined = items;
                        obj.as_mut().publish_page_text();
                        obj.as_mut().set_status(QString::from(&format!("{n} line{} of {what} text recognised", if n == 1 { "" } else { "s" })));
                    }
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Could not recognise the {what} text: {e:#}"))),
                }
                // Not busy once the lines are shown.
                obj.as_mut().set_ocr_busy(false);
            });
        });
    }

    pub fn undo_edit(mut self: Pin<&mut Self>) {
        if *self.edit_busy() || *self.busy() {
            return;
        }
        self.as_mut().drop_pending();
        let Ok(i) = usize::try_from(*self.selected()) else { return };
        let undone = match self.as_mut().rust_mut().queue.get_mut(i) {
            Some(item) => match item.history.undo() {
                Ok(Some(_)) => {
                    item.save_session();
                    if item.status == ItemStatus::Done {
                        item.status = ItemStatus::Waiting;
                        item.progress = 0.0;
                    }
                    Ok(true)
                }
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            },
            None => Ok(false),
        };
        if let Err(e) = &undone {
            self.as_mut().set_status(QString::from(&format!("Could not undo: {e:#}")));
        }
        if undone.unwrap_or(false) {
            self.as_mut().set_status(QString::from("Edit undone"));
            self.as_mut().sync_queue();
            self.as_mut().refresh_page_count();
            let page = *self.preview_page();
            self.as_mut().show_page(page);
            self.auto_save_item(i);
        }
    }

    pub fn redo_edit(mut self: Pin<&mut Self>) {
        if *self.edit_busy() || *self.busy() {
            return;
        }
        self.as_mut().drop_pending();
        let Ok(i) = usize::try_from(*self.selected()) else { return };
        let redone = match self.as_mut().rust_mut().queue.get_mut(i) {
            Some(item) => match item.history.redo() {
                Ok(Some(_)) => {
                    item.save_session();
                    Ok(true)
                }
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            },
            None => Ok(false),
        };
        if let Err(e) = &redone {
            self.as_mut().set_status(QString::from(&format!("Could not redo: {e:#}")));
        }
        if redone.unwrap_or(false) {
            self.as_mut().set_status(QString::from("Edit redone"));
            self.as_mut().sync_queue();
            self.as_mut().refresh_page_count();
            let page = *self.preview_page();
            self.as_mut().show_page(page);
            self.auto_save_item(i);
        }
    }

    pub fn save_edited_pdf(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(mut path) = url_to_path(url) else { return };
        if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
            path.set_extension("pdf");
        }
        let Some(source) = self.selected_source() else { return };
        if path == source {
            self.as_mut().set_status(QString::from("Choose another file name"));
            return;
        }
        self.save_version(source, path, false);
    }

    /// Writes version `source` of a file as the PDF `path` (in the background).
    fn save_version(mut self: Pin<&mut Self>, source: PathBuf, path: PathBuf, auto: bool) {
        let password = opt_string(self.password());
        if !auto {
            self.as_mut().set_status(QString::from("Saving the PDF…"));
        }
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            // Without the earlier revisions: removed text is really gone.
            // Written beside the target first, so a failure leaves it whole.
            let tmp = path.with_extension("pdf2word-saving");
            let result = pdf2word_core::edit::compact(&source, password.as_deref(), &tmp, None)
                .or_else(|_| std::fs::copy(&source, &tmp).map(|_| ()).map_err(anyhow::Error::from))
                .and_then(|_| std::fs::rename(&tmp, &path).map_err(anyhow::Error::from));
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            let _ = qt_thread.queue(move |mut obj| {
                let msg = match result {
                    Ok(()) => {
                        if let Some(q) = obj.as_mut().rust_mut().queue.iter_mut().find(|q| q.history.current() == source) {
                            q.saved = Some(source.clone());
                            q.saved_to = Some(path.clone());
                            q.save_session();
                        }
                        format!("{} {}", if auto { "Saved automatically to" } else { "Saved" }, path.display())
                    }
                    Err(e) => format!("Could not save {}: {e:#}", path.display()),
                };
                obj.as_mut().append_log(&msg);
                obj.as_mut().set_status(QString::from(&msg));
            });
        });
    }

    /// After an edit, with autosave on: writes the new version where the file
    /// was last saved.
    fn auto_save_item(self: Pin<&mut Self>, index: usize) {
        if !*self.auto_save() {
            return;
        }
        let Some((source, Some(to))) = self.rust().queue.get(index).map(|q| (q.history.current(), q.saved_to.clone())) else { return };
        if to != source {
            self.save_version(source, to, true);
        }
    }

    pub fn go_to_version(mut self: Pin<&mut Self>, applied: i32) {
        if *self.edit_busy() || *self.busy() {
            return;
        }
        self.as_mut().drop_pending();
        let (Ok(i), Ok(applied)) = (usize::try_from(*self.selected()), usize::try_from(applied)) else { return };
        let result = match self.as_mut().rust_mut().queue.get_mut(i) {
            Some(item) => item.history.go_to(applied).map(|_| {
                item.save_session();
                if item.status == ItemStatus::Done {
                    item.status = ItemStatus::Waiting;
                    item.progress = 0.0;
                }
            }),
            None => return,
        };
        match result {
            Err(e) => self.as_mut().set_status(QString::from(&format!("Could not go to that version: {e:#}"))),
            Ok(()) => {
                let msg = if applied == 0 { "Back to the file as it was opened".to_string() } else { format!("Back to the version after edit {applied}") };
                self.as_mut().set_status(QString::from(&msg));
                self.as_mut().sync_queue();
                self.as_mut().refresh_page_count();
                let page = *self.preview_page();
                self.as_mut().show_page(page);
                self.auto_save_item(i);
            }
        }
    }

    fn open_paths(&self) -> Vec<PathBuf> {
        self.rust().queue.iter().map(|q| q.input.clone()).collect()
    }

    pub fn refresh_recoverable(mut self: Pin<&mut Self>) {
        let v = recoverable_sessions(&self.open_paths());
        self.as_mut().set_recoverable_json(QString::from(&v.to_string()));
    }

    pub fn recover_files(mut self: Pin<&mut Self>, paths: &QString) {
        let list: Vec<PathBuf> = serde_json::from_str::<Vec<String>>(&paths.to_string()).unwrap_or_default().into_iter().map(PathBuf::from).filter(|p| p.is_file()).collect();
        let mut first = None;
        for p in list {
            let i = self.as_mut().add_path(p);
            first.get_or_insert(i);
        }
        self.as_mut().set_crashed(false);
        self.as_mut().refresh_recoverable();
        self.as_mut().sync_queue();
        if let Some(i) = first {
            self.select_item(i as i32);
        }
    }

    pub fn discard_recoverable(mut self: Pin<&mut Self>, paths: &QString) {
        let open = self.open_paths();
        for p in serde_json::from_str::<Vec<String>>(&paths.to_string()).unwrap_or_default().into_iter().map(PathBuf::from) {
            if !open.contains(&p) {
                let _ = std::fs::remove_dir_all(history_dir(&p));
            }
        }
        self.as_mut().set_crashed(false);
        self.refresh_recoverable();
    }

    fn page_ops(self: Pin<&mut Self>, what: &str, ops: Vec<pdf2word_core::pages::PageOp>) {
        self.run_edit(
            what.to_string(),
            Box::new(move |src, pw, out| {
                pdf2word_core::pages::apply_page_ops(src, pw, &ops, out)?;
                Ok((1, Vec::new()))
            }),
            None,
        );
    }

    pub fn page_op(mut self: Pin<&mut Self>, kind: &QString) {
        use pdf2word_core::pages::PageOp;
        let page = self.page_index();
        let count = (*self.page_count()).max(0) as usize;
        let (what, op, next) = match kind.to_string().as_str() {
            "rotate-left" => ("Turning the page", PageOp::Rotate { pages: vec![page], degrees: -90 }, page),
            "rotate-right" => ("Turning the page", PageOp::Rotate { pages: vec![page], degrees: 90 }, page),
            "delete" if count > 1 => ("Deleting the page", PageOp::Delete { pages: vec![page] }, page.min(count - 2)),
            "move-earlier" if page > 0 => ("Moving the page", PageOp::Move { from: page, to: page - 1 }, page - 1),
            "move-later" if page + 1 < count => ("Moving the page", PageOp::Move { from: page, to: page + 1 }, page + 1),
            "insert-blank" => ("Inserting a page", PageOp::InsertBlank { at: page + 1 }, page + 1),
            _ => return,
        };
        self.as_mut().rust_mut().goto_after_edit = Some(next as i32 + 1);
        self.page_ops(what, vec![op]);
    }

    pub fn insert_pdf(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(file) = url_to_path(url) else { return };
        let at = self.page_index() + 1;
        self.as_mut().rust_mut().goto_after_edit = Some(at as i32 + 1);
        let password = opt_string(self.password());
        self.page_ops("Inserting pages", vec![pdf2word_core::pages::PageOp::InsertPdf { at, file, password, pages: None }]);
    }

    pub fn extract_pages(mut self: Pin<&mut Self>, spec: &QString, url: &QUrl) {
        let Some(mut out) = url_to_path(url) else { return };
        if out.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
            out.set_extension("pdf");
        }
        let Some(source) = self.selected_source() else { return };
        let password = opt_string(self.password());
        let count = (*self.page_count()).max(0) as usize;
        let msg = match pdf2word_core::parse_page_range(&spec.to_string(), count)
            .and_then(|pages| pdf2word_core::pages::extract(&source, password.as_deref(), &pages, &out).map(|_| pages.len()))
        {
            Ok(n) => format!("Saved {n} page{} as {}", if n == 1 { "" } else { "s" }, out.display()),
            Err(e) => format!("Could not extract the pages: {e:#}"),
        };
        self.as_mut().append_log(&msg);
        self.as_mut().set_status(QString::from(&msg));
    }

    pub fn split_pdf(mut self: Pin<&mut Self>, every: i32, folder: &QUrl) {
        let Some(dir) = url_to_path(folder).filter(|p| p.is_dir()) else { return };
        let Some(source) = self.selected_source() else { return };
        let input = PathBuf::from(self.input_path().to_string());
        let password = opt_string(self.password());
        // Name the parts after the original file, not the edited copy.
        let tmp = std::env::temp_dir().join(format!("pdf2word-split-{}", std::process::id()));
        let named = tmp.join(input.file_name().unwrap_or_default());
        let result = std::fs::create_dir_all(&tmp)
            .map_err(anyhow::Error::from)
            .and_then(|_| std::fs::copy(&source, &named).map_err(anyhow::Error::from))
            .and_then(|_| pdf2word_core::pages::split(&named, password.as_deref(), every.max(1) as usize, &dir));
        let _ = std::fs::remove_dir_all(&tmp);
        let msg = match result {
            Ok(parts) => format!("Split into {} file{} in {}", parts.len(), if parts.len() == 1 { "" } else { "s" }, dir.display()),
            Err(e) => format!("Could not split the PDF: {e:#}"),
        };
        self.as_mut().append_log(&msg);
        self.as_mut().set_status(QString::from(&msg));
    }

    pub fn merge_files(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(mut out) = url_to_path(url) else { return };
        if out.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
            out.set_extension("pdf");
        }
        let password = opt_string(self.password());
        let inputs: Vec<(PathBuf, Option<String>)> = self.rust().queue.iter().map(|q| (q.source(), password.clone())).collect();
        if inputs.len() < 2 {
            return;
        }
        match pdf2word_core::pages::merge(&inputs, &out) {
            Ok(()) => {
                let msg = format!("Joined {} files into {}", inputs.len(), out.display());
                self.as_mut().append_log(&msg);
                let i = self.as_mut().add_path(out);
                self.as_mut().sync_queue();
                self.as_mut().select_item(i as i32);
                self.as_mut().set_status(QString::from(&msg));
            }
            Err(e) => self.as_mut().set_status(QString::from(&format!("Could not join the files: {e:#}"))),
        }
    }

    pub fn redact_area(self: Pin<&mut Self>, x: f64, y: f64, w: f64, h: f64) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let edit = pdf2word_core::edit::TextEdit::Redact { page: self.page_index(), x: x as f32, y: y as f32, w: w as f32, h: h as f32, fill: None };
        self.apply("Redacting", vec![edit], false);
    }

    pub fn redact_found(mut self: Pin<&mut Self>, indices: &QString) {
        let idx: Vec<usize> = serde_json::from_str(&indices.to_string()).unwrap_or_default();
        if self.selected_source().as_ref() != Some(&self.rust().matches_source) {
            self.as_mut().set_status(QString::from("The document changed: search again"));
            return;
        }
        let chosen: Vec<pdf2word_core::edit::Match> = idx.iter().filter_map(|i| self.rust().matches.get(*i).cloned()).collect();
        if chosen.is_empty() {
            return;
        }
        let n = chosen.len();
        self.as_mut().set_find_json(QString::from("[]"));
        self.as_mut().rust_mut().matches.clear();
        self.as_mut().drop_pending();
        self.run_edit(
            format!("Redacting {n} match{}", if n == 1 { "" } else { "es" }),
            Box::new(move |src, pw, out| {
                let r = pdf2word_core::edit::redact_matches(src, pw, &chosen, None, out, None)?;
                Ok((n, r.notes))
            }),
            None,
        );
    }

    fn image_path(&self, index: i32) -> Option<Vec<usize>> {
        let pt = self.rust().page_text.as_ref()?;
        usize::try_from(index).ok().and_then(|i| pt.images.get(i)).map(|im| im.path.clone())
    }

    pub fn delete_image(self: Pin<&mut Self>, index: i32) {
        let Some(path) = self.image_path(index) else { return };
        let edit = pdf2word_core::edit::TextEdit::Image { page: self.page_index(), path, change: pdf2word_core::edit::ImageChange::Delete };
        self.apply("Deleting the picture", vec![edit], false);
    }

    pub fn place_image(self: Pin<&mut Self>, index: i32, x: f64, y: f64, w: f64, h: f64) {
        let Some(path) = self.image_path(index) else { return };
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let change = pdf2word_core::edit::ImageChange::Place { x: x as f32, y: y as f32, w: w as f32, h: h as f32 };
        let edit = pdf2word_core::edit::TextEdit::Image { page: self.page_index(), path, change };
        self.apply("Placing the picture", vec![edit], false);
    }

    pub fn add_link(mut self: Pin<&mut Self>, x: f64, y: f64, w: f64, h: f64, target: &QString) {
        use pdf2word_core::edit::{LinkChange, TextEdit};
        let Some(target) = parse_link_target(&target.to_string(), *self.page_count()) else {
            self.as_mut().set_status(QString::from("Give a page number or a web or e-mail address"));
            return;
        };
        let change = LinkChange::Add { x: x as f32, y: y as f32, w: w as f32, h: h as f32, target };
        let page = self.page_index();
        self.apply("Adding a link", vec![TextEdit::Link { page, change }], false);
    }

    fn author(&self) -> String {
        self.comment_author().to_string().trim().to_string()
    }

    pub fn add_note(self: Pin<&mut Self>, x: f64, y: f64, text: &QString, color: &QString) {
        use pdf2word_core::edit::{CommentChange, TextEdit};
        let color = parse_color(&color.to_string()).unwrap_or([255, 210, 0]);
        let change = CommentChange::Note { x: x as f32, y: y as f32, text: text.to_string(), author: self.author(), color };
        let page = self.page_index();
        self.apply("Adding a note", vec![TextEdit::Comment { page, change }], false);
    }

    pub fn mark_text(mut self: Pin<&mut Self>, kind: &QString, boxes: &QString, text: &QString, color: &QString) {
        use pdf2word_core::edit::{CommentChange, MarkupKind, TextEdit};
        let (kind, what, default) = match kind.to_string().as_str() {
            "underline" => (MarkupKind::Underline, "Underlining", [0, 90, 220]),
            "strikeout" => (MarkupKind::StrikeOut, "Striking out", [220, 0, 0]),
            "squiggly" => (MarkupKind::Squiggly, "Marking", [0, 160, 60]),
            _ => (MarkupKind::Highlight, "Highlighting", [255, 225, 0]),
        };
        let v: Value = serde_json::from_str(&boxes.to_string()).unwrap_or(Value::Null);
        let boxes: Vec<[f32; 4]> = v
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|b| {
                        let b = b.as_array()?;
                        let f = |i: usize| b.get(i).and_then(Value::as_f64).map(|x| x as f32);
                        Some([f(0)?, f(1)?, f(2)?, f(3)?])
                    })
                    .filter(|b| b[2] > 0.0 && b[3] > 0.0)
                    .collect()
            })
            .unwrap_or_default();
        if boxes.is_empty() {
            self.as_mut().set_status(QString::from("Select the lines to mark first"));
            return;
        }
        let color = parse_color(&color.to_string()).unwrap_or(default);
        let change = CommentChange::Markup { kind, boxes, text: text.to_string(), author: self.author(), color };
        let page = self.page_index();
        self.apply(&format!("{what} the text"), vec![TextEdit::Comment { page, change }], false);
    }

    pub fn change_comment(self: Pin<&mut Self>, annot: i32, change: &QString) {
        use pdf2word_core::edit::{CommentChange, ReviewState, TextEdit};
        let Ok(annot) = usize::try_from(annot) else { return };
        let v: Value = serde_json::from_str(&change.to_string()).unwrap_or(Value::Null);
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let (change, what) = if v.get("delete").and_then(Value::as_bool) == Some(true) {
            (CommentChange::Delete { annot }, "Removing the comment")
        } else if let Some(text) = s("reply") {
            (CommentChange::Reply { annot, text, author: self.author() }, "Answering the comment")
        } else if let Some(st) = s("state") {
            let state = match st.as_str() {
                "Accepted" => ReviewState::Accepted,
                "Rejected" => ReviewState::Rejected,
                "Cancelled" => ReviewState::Cancelled,
                "Completed" => ReviewState::Completed,
                _ => ReviewState::None,
            };
            (CommentChange::State { annot, state, author: self.author() }, "Marking the comment")
        } else if let Some(c) = s("color").and_then(|c| parse_color(&c)) {
            (CommentChange::Color { annot, color: c }, "Recolouring the comment")
        } else if let Some(text) = s("text") {
            (CommentChange::Text { annot, text }, "Changing the comment")
        } else {
            return;
        };
        let page = self.page_index();
        self.apply(what, vec![TextEdit::Comment { page, change }], false);
    }

    pub fn export_comments(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(mut out) = url_to_path(url) else { return };
        if out.extension().is_none() {
            out.set_extension("txt");
        }
        let Some(source) = self.selected_source() else { return };
        let password = opt_string(self.password());
        let msg = match pdf2word_core::edit::comment_summary(&source, password.as_deref()).and_then(|s| std::fs::write(&out, s).map_err(Into::into)) {
            Ok(()) => format!("Comments written to {}", out.display()),
            Err(e) => format!("The comments could not be written: {e}"),
        };
        self.as_mut().set_status(QString::from(&msg));
    }

    pub fn refresh_access(mut self: Pin<&mut Self>) {
        let Some(source) = self.selected_source() else { return };
        if *self.access_busy() {
            return;
        }
        let input = self.input_path().to_string();
        let password = opt_string(self.password());
        self.as_mut().set_access_busy(true);
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let result = pdf2word_core::edit::accessibility(&source, password.as_deref(), None).map(|info| {
                let ua = pdf2word_core::edit::pdfua_report(&source, password.as_deref(), &info, None).ok();
                (info, ua)
            });
            let _ = qt_thread.queue(move |mut obj| {
                obj.as_mut().set_access_busy(false);
                if obj.input_path().to_string() != input {
                    return;
                }
                match result {
                    Ok((info, ua)) => obj.as_mut().set_access_json(QString::from(&access_json(&info, ua.as_ref()).to_string())),
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Cannot read the accessibility: {e:#}"))),
                }
                // Changed meanwhile: again.
                if obj.selected_source().as_deref() != Some(source.as_path()) {
                    obj.as_mut().refresh_access();
                }
            });
        });
    }

    pub fn change_access(self: Pin<&mut Self>, changes: &QString) {
        use pdf2word_core::edit::AccessChange;
        let v: Value = serde_json::from_str(&changes.to_string()).unwrap_or(Value::Null);
        let num = |c: &Value, k: &str| c.get(k).and_then(Value::as_u64).map(|n| n as usize);
        let list: Vec<AccessChange> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let text = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_string);
                if let Some(t) = text("title") {
                    return Some(AccessChange::Title(t));
                }
                if let Some(l) = text("lang") {
                    return Some(AccessChange::Language(l));
                }
                let elem = num(c, "elem")?;
                if let Some(role) = text("role") {
                    return Some(AccessChange::Role { elem, role });
                }
                if let Some(t) = text("alt") {
                    return Some(AccessChange::Alt { elem, text: t });
                }
                let target = num(c, "target")?;
                Some(AccessChange::Move { elem, target, after: c.get("after").and_then(Value::as_bool).unwrap_or(false) })
            })
            .collect();
        if list.is_empty() {
            return;
        }
        let what = match &list[..] {
            [AccessChange::Title(_)] => "Setting the title",
            [AccessChange::Language(_)] => "Setting the language",
            [AccessChange::Role { .. }] => "Changing the tag",
            [AccessChange::Alt { .. }] => "Setting the alternative text",
            [AccessChange::Move { .. }] => "Changing the reading order",
            _ => "Changing the accessibility",
        };
        self.run_edit(
            what.to_string(),
            Box::new(move |src, pw, out| {
                pdf2word_core::edit::apply_access(src, pw, &list, out)?;
                Ok((1, Vec::new()))
            }),
            None,
        );
    }

    pub fn mark_pdfua(self: Pin<&mut Self>) {
        self.run_edit(
            "Marking as PDF/UA-1".to_string(),
            Box::new(move |src, pw, out| {
                let r = pdf2word_core::edit::mark_pdfua(src, pw, out, None)?;
                if !r.passes() {
                    let first = r.issues.iter().find(|i| i.severity == pdf2word_core::edit::Severity::Error).map(|i| i.message.clone()).unwrap_or_default();
                    anyhow::bail!("not marked: {} problem(s) need a person, e.g. {first}", r.left_for_people());
                }
                Ok((1, r.fixed))
            }),
            None,
        );
    }

    pub fn refresh_signatures(self: Pin<&mut Self>) {
        let Some(source) = self.selected_source() else { return };
        let password = opt_string(self.password());
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let result = pdf2word_core::edit::verify_signatures(&source, password.as_deref());
            let _ = qt_thread.queue(move |mut obj| {
                // Still the version that was checked?
                if obj.selected_source().as_deref() != Some(source.as_path()) {
                    return;
                }
                match result {
                    Ok(list) => obj.as_mut().set_signatures_json(QString::from(&signatures_json(&list).to_string())),
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Cannot check the signatures: {e:#}"))),
                }
            });
        });
    }

    pub fn sign_pdf(self: Pin<&mut Self>, certificate: &QUrl, password: &QString, details: &QString) {
        let Some(cert) = url_to_path(certificate) else {
            self.set_status(QString::from("Choose the certificate (.p12 or .pfx) to sign with"));
            return;
        };
        let d: Value = serde_json::from_str(&details.to_string()).unwrap_or(Value::Null);
        let text = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let page = d.get("page").and_then(Value::as_u64).unwrap_or(0) as usize;
        let rect: Vec<f32> = d.get("box").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).map(|v| v as f32).collect()).unwrap_or_default();
        let opts = pdf2word_core::edit::SignOptions {
            certificate: cert,
            certificate_password: password.to_string(),
            field: None,
            reason: text("reason"),
            location: text("location"),
            contact: String::new(),
            visible: (page >= 1 && rect.len() == 4).then(|| (page - 1, [rect[0], rect[1], rect[2], rect[3]])),
        };
        self.run_edit(
            "Signing".to_string(),
            Box::new(move |src, pw, out| {
                let c = pdf2word_core::edit::sign_pdf(src, pw, out, &opts)?;
                Ok((1, vec![c.summary()]))
            }),
            None,
        );
    }

    pub fn add_form_field(self: Pin<&mut Self>, spec: &QString) {
        use pdf2word_core::edit::{FieldKind, NewField};
        let d: Value = serde_json::from_str(&spec.to_string()).unwrap_or(Value::Null);
        let text = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let num = |k: &str| d.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let flag = |k: &str| d.get(k).and_then(Value::as_bool).unwrap_or(false);
        let Some(kind) = FieldKind::parse(&text("kind")) else { return };
        let field = NewField {
            kind,
            name: text("name"),
            page: (d.get("page").and_then(Value::as_u64).unwrap_or(1).max(1) - 1) as usize,
            rect: [num("x"), num("y"), num("w"), num("h")],
            tooltip: text("tooltip"),
            value: text("value"),
            options: d.get("options").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|o| !o.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
            export: text("export"),
            multiline: flag("multiline"),
            max_len: None,
            required: flag("required"),
            read_only: flag("readOnly"),
            editable: flag("editable"),
            font_size: 0.0,
        };
        self.run_edit(
            format!("Adding a {} field", kind.name()),
            Box::new(move |src, pw, out| {
                let names = pdf2word_core::edit::add_form_fields(src, pw, &[field], out, None)?;
                Ok((1, names.iter().map(|n| format!("Added the field {n}")).collect()))
            }),
            None,
        );
    }

    pub fn shrink_pdf(self: Pin<&mut Self>, level: &QString) {
        let Some(opts) = pdf2word_core::edit::ShrinkOptions::preset(&level.to_string()) else { return };
        self.run_edit(
            "Making the file smaller".to_string(),
            Box::new(move |src, pw, out| {
                let r = pdf2word_core::edit::shrink_pdf(src, pw, out, &opts, None)?;
                if r.after >= r.before {
                    return Ok((0, r.notes));
                }
                let mut notes = vec![r.summary()];
                notes.extend(r.notes);
                Ok((1, notes))
            }),
            None,
        );
    }

    pub fn auto_tag(self: Pin<&mut Self>, language: &QString) {
        let lang = opt_string(language);
        self.run_edit(
            "Adding tags".to_string(),
            Box::new(move |src, pw, out| {
                pdf2word_core::edit::auto_tag(src, pw, lang.as_deref(), out, None)?;
                Ok((1, Vec::new()))
            }),
            None,
        );
    }

    pub fn make_searchable(mut self: Pin<&mut Self>, language: &QString) {
        use pdf2word_core::edit::{make_searchable, SearchableOptions};
        if *self.busy() || *self.edit_busy() {
            return;
        }
        let language = opt_string(language).unwrap_or_else(|| "auto".into());
        // Done once: the pages have text afterwards.
        self.as_mut().set_scanned_pages(0);
        let info = self.document_info().to_string();
        if let Some((head, _)) = info.split_once(" · scanned pages") {
            self.as_mut().set_document_info(QString::from(head));
        }
        self.run_edit(
            "Making scanned pages searchable".to_string(),
            Box::new(move |src, pw, out| {
                let opts = SearchableOptions { language, ..Default::default() };
                let r = make_searchable(src, pw, out, &opts, None, &mut |_, _| {})?;
                let list = |p: &[usize]| p.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
                let mut notes = Vec::new();
                if !r.pages.is_empty() {
                    notes.push(format!("{} words can be searched and copied on page{} {}", r.words, if r.pages.len() == 1 { "" } else { "s" }, list(&r.pages)));
                }
                if !r.empty.is_empty() {
                    notes.push(format!("no text found on page{} {}", if r.empty.len() == 1 { "" } else { "s" }, list(&r.empty)));
                }
                notes.extend(r.notes);
                Ok((r.pages.len(), notes))
            }),
            None,
        );
    }

    pub fn compare_with(self: Pin<&mut Self>, url: &QUrl) {
        let Some(old) = url_to_path(url) else { return };
        self.start_comparison(old);
    }

    pub fn compare_with_original(self: Pin<&mut Self>) {
        let Some(item) = usize::try_from(*self.selected()).ok().and_then(|i| self.rust().queue.get(i)) else { return };
        let old = item.input.clone();
        self.start_comparison(old);
    }

    fn start_comparison(mut self: Pin<&mut Self>, old: PathBuf) {
        let Some(new) = self.selected_source() else { return };
        if *self.compare_busy() {
            return;
        }
        // Copied, as the newer file may be replaced by an edit meanwhile.
        let dir = std::env::temp_dir().join(format!("pdf2word-compare-{}", std::process::id()));
        let copy = dir.join("newer.pdf");
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(&new, &copy)) {
            self.as_mut().set_status(QString::from(&format!("Cannot compare: {e}")));
            return;
        }
        let input = self.input_path().to_string();
        let name = old.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let password = opt_string(self.password());
        self.as_mut().set_compare_busy(true);
        self.as_mut().set_status(QString::from(&format!("Comparing with {name}…")));
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            // The older file may have no password, or the same one.
            let result = pdf2word_core::edit::compare_pdfs(&old, password.as_deref(), &copy, password.as_deref(), None)
                .or_else(|_| pdf2word_core::edit::compare_pdfs(&old, None, &copy, password.as_deref(), None));
            let _ = qt_thread.queue(move |mut obj| {
                obj.as_mut().set_compare_busy(false);
                if obj.input_path().to_string() != input {
                    return;
                }
                match result {
                    Ok(cmp) => {
                        let n = cmp.change_count();
                        obj.as_mut().set_compare_json(QString::from(&comparison_json(&cmp, &name).to_string()));
                        obj.as_mut().rust_mut().comparison = Some((cmp, copy, name.clone()));
                        let msg = if n == 0 { format!("No changes from {name}") } else { format!("{n} change{} from {name}", if n == 1 { "" } else { "s" }) };
                        obj.as_mut().set_status(QString::from(&msg));
                    }
                    Err(e) => obj.as_mut().set_status(QString::from(&format!("Cannot compare: {e:#}"))),
                }
            });
        });
    }

    pub fn clear_comparison(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().comparison = None;
        self.as_mut().set_compare_json(QString::from("{}"));
    }

    pub fn save_comparison(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(mut out) = url_to_path(url) else { return };
        if out.extension().is_none() {
            out.set_extension("txt");
        }
        let Some((cmp, _, name)) = &self.rust().comparison else { return };
        let text = format!("Compared with {name}\n{}", cmp.report());
        let msg = match std::fs::write(&out, text) {
            Ok(()) => format!("Comparison written to {}", out.display()),
            Err(e) => format!("The comparison could not be written: {e}"),
        };
        self.as_mut().set_status(QString::from(&msg));
    }

    pub fn export_comparison(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(mut out) = url_to_path(url) else { return };
        if out.extension().is_none() {
            out.set_extension("pdf");
        }
        let Some((cmp, newer, _)) = &self.rust().comparison else { return };
        let password = opt_string(self.password());
        let msg = match pdf2word_core::edit::mark_changes(newer, password.as_deref(), cmp, &out, None) {
            Ok(n) => format!("{n} change{} marked in {}", if n == 1 { "" } else { "s" }, out.display()),
            Err(e) => format!("The marked copy could not be written: {e:#}"),
        };
        self.as_mut().set_status(QString::from(&msg));
    }

    pub fn add_page_marks(mut self: Pin<&mut Self>, spec: &QString) {
        use pdf2word_core::edit::{page_mark_edits, Bates, PageMarks, Watermark};
        let v: Value = serde_json::from_str(&spec.to_string()).unwrap_or(Value::Null);
        let count = (*self.page_count()).max(0) as usize;
        let three = |k: &str| {
            let a = v.get(k).and_then(Value::as_array);
            std::array::from_fn(|i| a.and_then(|a| a.get(i)).and_then(Value::as_str).unwrap_or("").to_string())
        };
        let num = |o: &Value, k: &str, d: f64| o.get(k).and_then(Value::as_f64).unwrap_or(d);
        let colour = |o: &Value, d: [u8; 3]| o.get("color").and_then(Value::as_str).and_then(parse_color).unwrap_or(d);
        let spec_pages = v.get("pages").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let pages = if spec_pages.is_empty() {
            Vec::new()
        } else {
            match pdf2word_core::parse_page_range(&spec_pages, count) {
                Ok(p) => p,
                Err(e) => {
                    self.as_mut().set_status(QString::from(e.to_string().as_str()));
                    return;
                }
            }
        };
        let bates = v.get("bates").filter(|b| b.is_object()).map(|b| Bates {
            prefix: b.get("prefix").and_then(Value::as_str).unwrap_or("").to_string(),
            suffix: b.get("suffix").and_then(Value::as_str).unwrap_or("").to_string(),
            start: num(b, "start", 1.0).max(0.0) as u64,
            digits: num(b, "digits", 6.0).clamp(0.0, 20.0) as usize,
        });
        let watermark = v.get("watermark").filter(|w| w.is_object()).map(|w| Watermark {
            text: w.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
            size: num(w, "size", 72.0) as f32,
            color: colour(w, [200, 200, 200]),
            opacity: num(w, "opacity", 0.3).clamp(0.0, 1.0) as f32,
            angle: num(w, "angle", 45.0) as f32,
            behind: w.get("behind").and_then(Value::as_bool).unwrap_or(true),
        });
        let input = PathBuf::from(self.input_path().to_string());
        let marks = PageMarks {
            header: three("header"),
            footer: three("footer"),
            size: num(&v, "size", 10.0) as f32,
            color: colour(&v, [0, 0, 0]),
            margin: num(&v, "margin", 28.0) as f32,
            pages,
            first_number: num(&v, "first", 1.0).max(1.0) as usize,
            bates,
            watermark,
            file_name: input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            ..Default::default()
        };
        let edits = page_mark_edits(count, &marks);
        if edits.is_empty() {
            self.as_mut().set_status(QString::from("Nothing to add"));
            return;
        }
        self.apply("Adding headers and footers", edits, false);
    }

    pub fn set_link(mut self: Pin<&mut Self>, annot: i32, target: &QString) {
        use pdf2word_core::edit::{LinkChange, TextEdit};
        let Ok(annot) = usize::try_from(annot) else { return };
        let t = target.to_string();
        let change = if t.trim().is_empty() {
            LinkChange::Delete { annot }
        } else {
            let Some(target) = parse_link_target(&t, *self.page_count()) else {
                self.as_mut().set_status(QString::from("Give a page number or a web or e-mail address"));
                return;
            };
            LinkChange::Target { annot, target }
        };
        let page = self.page_index();
        self.apply(if t.trim().is_empty() { "Removing the link" } else { "Changing the link" }, vec![TextEdit::Link { page, change }], false);
    }

    pub fn change_image(self: Pin<&mut Self>, index: i32, change: &QString) {
        use pdf2word_core::edit::ImageChange;
        let Some(path) = self.image_path(index) else { return };
        let v: Value = serde_json::from_str(&change.to_string()).unwrap_or(Value::Null);
        let (change, what) = if let Some(c) = v.get("crop").and_then(Value::as_array) {
            let f = |i: usize| c.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            (ImageChange::Crop { left: f(0), top: f(1), right: f(2), bottom: f(3) }, "Cropping the picture")
        } else if let Some(n) = v.get("rotate").and_then(Value::as_i64) {
            (ImageChange::Rotate { quarters: n as i32 }, "Turning the picture")
        } else if let Some(d) = v.get("flip").and_then(Value::as_str) {
            (ImageChange::Flip { vertical: d == "v" }, "Mirroring the picture")
        } else if let Some(o) = v.get("opacity").and_then(Value::as_f64) {
            (ImageChange::Opacity { value: o as f32 }, "Fading the picture")
        } else {
            return;
        };
        let edit = pdf2word_core::edit::TextEdit::Image { page: self.page_index(), path, change };
        self.apply(what, vec![edit], false);
    }

    pub fn change_shape(self: Pin<&mut Self>, index: i32, change: &QString) {
        use pdf2word_core::edit::{ShapeChange, TextEdit};
        let Some(path) = self.rust().page_text.as_ref().and_then(|pt| usize::try_from(index).ok().and_then(|i| pt.shapes.get(i))).map(|s| s.path.clone()) else { return };
        let v: Value = serde_json::from_str(&change.to_string()).unwrap_or(Value::Null);
        let colour = |k: &str| v.get(k).and_then(Value::as_str).map(|s| if s == "none" { None } else { parse_color(s) });
        let (change, what) = if v.get("delete").and_then(Value::as_bool) == Some(true) {
            (ShapeChange::Delete, "Deleting the shape")
        } else if v.get("dx").is_some() || v.get("dy").is_some() {
            let f = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            (ShapeChange::Move { dx: f("dx"), dy: f("dy") }, "Moving the shape")
        } else {
            let line_width = v.get("width").and_then(Value::as_f64).map(|w| w.max(0.0) as f32);
            (ShapeChange::Style { fill: colour("fill"), stroke: colour("stroke"), line_width }, "Changing the shape")
        };
        let page = self.page_index();
        self.apply(what, vec![TextEdit::Shape { page, path, change }], false);
    }

    pub fn insert_shape(self: Pin<&mut Self>, kind: &QString, x: f64, y: f64, w: f64, h: f64, style: &QString) {
        use pdf2word_core::edit::{ShapeKind, TextEdit};
        let kind = match kind.to_string().as_str() {
            "ellipse" => ShapeKind::Ellipse,
            "line" => ShapeKind::Line,
            "arrow" => ShapeKind::Arrow,
            _ => ShapeKind::Rectangle,
        };
        let v: Value = serde_json::from_str(&style.to_string()).unwrap_or(Value::Null);
        let colour = |k: &str| v.get(k).and_then(Value::as_str).and_then(parse_color);
        let edit = TextEdit::InsertShape {
            page: self.page_index(),
            kind,
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
            fill: colour("fill"),
            stroke: colour("stroke"),
            line_width: v.get("width").and_then(Value::as_f64).unwrap_or(1.5) as f32,
        };
        self.apply("Drawing a shape", vec![edit], false);
    }

    pub fn replace_image(self: Pin<&mut Self>, index: i32, url: &QUrl) {
        let (Some(path), Some(file)) = (self.image_path(index), url_to_path(url)) else { return };
        let edit = pdf2word_core::edit::TextEdit::Image { page: self.page_index(), path, change: pdf2word_core::edit::ImageChange::Replace { file } };
        self.apply("Replacing the picture", vec![edit], false);
    }

    pub fn insert_image(mut self: Pin<&mut Self>, url: &QUrl) {
        let Some(file) = url_to_path(url) else { return };
        let Some((iw, ih)) = pdf2word_core::edit::image_size(&file) else {
            self.as_mut().set_status(QString::from("This picture cannot be read"));
            return;
        };
        // A third of the page wide (or less tall than half of it), centred.
        let (pw, ph) = self.rust().page_text.as_ref().map(|p| (p.width as f64, p.height as f64)).unwrap_or((612.0, 792.0));
        let mut w = pw / 3.0;
        let mut h = w * ih as f64 / iw.max(1) as f64;
        if h > ph / 2.0 {
            h = ph / 2.0;
            w = h * iw as f64 / ih.max(1) as f64;
        }
        let (fw, fh) = (w / pw, h / ph);
        let edit = pdf2word_core::edit::TextEdit::InsertImage { page: self.page_index(), x: (0.5 - fw / 2.0) as f32, y: (0.5 - fh / 2.0) as f32, w: fw as f32, h: fh as f32, file };
        self.apply("Adding the picture", vec![edit], false);
    }

    pub fn unsaved_files(&self) -> i32 {
        self.rust().queue.iter().filter(|q| q.edits() > 0 && q.saved.as_ref() != Some(&q.source())).count() as i32
    }

    pub fn save_all_edited(mut self: Pin<&mut Self>, folder: &QUrl) {
        let Some(dir) = url_to_path(folder).filter(|p| p.is_dir()) else { return };
        let password = opt_string(self.password());
        let mut saved = 0;
        let mut failed = Vec::new();
        let items: Vec<(usize, PathBuf, PathBuf)> = self
            .rust()
            .queue
            .iter()
            .enumerate()
            .filter(|(_, q)| q.edits() > 0)
            .map(|(i, q)| (i, q.input.clone(), q.source()))
            .collect();
        for (i, input, source) in items {
            let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
            let target = dir.join(format!("{stem}-edited.pdf"));
            match pdf2word_core::edit::compact(&source, password.as_deref(), &target, None) {
                Ok(()) => {
                    saved += 1;
                    if let Some(q) = self.as_mut().rust_mut().queue.get_mut(i) {
                        q.saved = Some(source);
                    }
                }
                Err(e) => failed.push(format!("{}: {e:#}", input.display())),
            }
        }
        for f in &failed {
            self.as_mut().append_log(&format!("✖ {f}"));
        }
        let msg = format!("{saved} edited PDF{} saved in {}", if saved == 1 { "" } else { "s" }, dir.display());
        self.as_mut().append_log(&msg);
        self.as_mut().set_status(QString::from(&msg));
    }

    pub fn discard_all_edits(mut self: Pin<&mut Self>) {
        for q in self.as_mut().rust_mut().queue.iter_mut() {
            q.discard_versions();
        }
        self.as_mut().sync_queue();
    }

    pub fn save_settings(&self) {
        let Some(path) = settings_file() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = serde_json::to_string_pretty(&self.rust().settings_json()).unwrap_or_default();
        if let Err(e) = std::fs::write(&path, text) {
            log::warn!("could not save settings to {}: {e}", path.display());
        }
    }
}
