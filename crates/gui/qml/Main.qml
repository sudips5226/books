import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs

import com.pdf2word.app

ApplicationWindow {
    id: window
    width: 1240
    height: 840
    minimumWidth: 960
    minimumHeight: 620
    visible: true
    title: conv.inputPath.length > 0 ? "PDF to Word — " + conv.inputPath.split(/[\\/]/).pop() : "PDF to Word"

    readonly property color accent: "#2b579a"
    readonly property bool dark: palette.window.hslLightness < 0.5
    readonly property color subtle: dark ? "#9aa4b2" : "#5f6b7a"
    readonly property var swatches: ["#000000", "#1f4e79", "#c00000", "#2e7d32", "#7030a0", "#808080"]
    readonly property var queue: JSON.parse(conv.queueJson)
    readonly property var structure: JSON.parse(conv.structureJson)
    readonly property var pageText: JSON.parse(conv.pageTextJson)
    readonly property var textItems: pageText.items || []
    readonly property var paragraphs: pageText.paragraphs || []
    readonly property var images: pageText.images || []
    // Dragging on the page draws a box that is redacted.
    property bool redactMode: false
    // Drawn shapes: shown and editable in shape mode; `drawShape` is the kind
    // the next drag draws ("" for none), with these colours and width.
    property bool shapeMode: false
    property string drawShape: ""
    // A form field to place: its kind ("text", "check", "radio", "combo",
    // "list", "signature") while the box is dragged on the page.
    property string drawField: ""
    readonly property var fieldKinds: [["text", "Text box"], ["check", "Check box"], ["radio", "Radio button"], ["combo", "Drop-down list"], ["list", "List box"], ["signature", "Signature place"]]
    // Click the page to put a sticky note there.
    property bool noteMode: false
    readonly property var comments: pageText.comments || []
    // What screen readers get from the file (read when the panel opens).
    readonly property var access: JSON.parse(conv.accessJson)
    // The problems the accessibility panel lists: those against PDF/UA-1 when asked.
    readonly property var accessIssues: uaCheck.checked && access.ua ? access.ua.issues : (access.issues || [])
    property int accessSel: -1
    readonly property var accessRoleColors: ({ "H": "#7b3fbf", "P": "#4a78b0", "Figure": "#d9822b", "Formula": "#d9822b", "Caption": "#8a8a3a", "TH": "#2e8b57", "TD": "#3fa36b", "LI": "#1f9e9e", "LBody": "#1f9e9e", "Lbl": "#1f9e9e" })
    function accessColor(role) {
        if (/^H[1-6]?$/.test(role)) return accessRoleColors["H"]
        return accessRoleColors[role] || "#777777"
    }
    // The tags read as blocks on this page, in reading order, with their box here.
    readonly property var accessBlocks: {
        var out = []
        var els = access.elements || []
        for (var i = 0; i < els.length; i++) {
            var e = els[i]
            if (!e.block) continue
            for (var k = 0; k < e.boxes.length; k++)
                if (e.boxes[k][0] === conv.previewPage) {
                    out.push({ id: e.id, role: e.role, tag: e.tag, text: e.text, alt: e.alt, box: e.boxes[k].slice(1), n: out.length + 1 })
                    break
                }
        }
        return out
    }
    function accessChange(list) { conv.changeAccess(JSON.stringify(list)) }

    // The last comparison with another PDF (or the file as opened).
    readonly property var comparison: JSON.parse(conv.compareJson)
    readonly property bool comparing: comparison.count !== undefined
    readonly property var compareColors: ({ "added": "#2e9d4f", "removed": "#d0393b", "changed": "#e69b00", "moved": "#7b61ff", "graphics": "#2a7de1", "page added": "#2e9d4f", "page removed": "#d0393b" })
    // Every change, with the page of the newer file to show it on.
    readonly property var compareRows: {
        var rows = []
        if (!comparing) return rows
        var last = 1
        for (var i = 0; i < comparison.pages.length; i++) {
            var p = comparison.pages[i]
            if (p.new > 0) last = p.new
            var label = p.new > 0 ? (p.old > 0 && p.old !== p.new ? "Page " + p.new + " (was " + p.old + ")" : p.old > 0 ? "Page " + p.new : "Page " + p.new + " (new)") : "Old page " + p.old + " (removed)"
            for (var k = 0; k < p.changes.length; k++)
                rows.push({ section: label, page: Math.min(last, Math.max(1, conv.pageCount)), change: p.changes[k] })
        }
        return rows
    }
    // The changes shown on this page.
    readonly property var compareHere: {
        if (!comparing) return []
        for (var i = 0; i < comparison.pages.length; i++)
            if (comparison.pages[i].new === conv.previewPage) return comparison.pages[i].changes
        return []
    }
    function changeText(c) {
        var q = function (t) { return "“" + (t.length > 120 ? t.substring(0, 120) + "…" : t) + "”" }
        if (c.kind === "added") return "Added " + q(c.new)
        if (c.kind === "removed") return "Removed " + q(c.old)
        if (c.kind === "changed") return q(c.old) + " → " + q(c.new)
        if (c.kind === "moved") return "Moved " + q(c.new)
        if (c.kind === "graphics") return "A picture or drawing changed"
        if (c.kind === "page added") return "Page added"
        return "Page removed"
    }
    // Comments that answer no other (answers are shown inside them).
    readonly property var topComments: comments.filter(function (c) { return c.replyTo === null || c.replyTo === undefined })
    // The selected lines' boxes (in paragraph mode, the lines in the
    // selected paragraphs), for marking text.
    function selectedLineBoxes() {
        var sel = editIndex >= 0 ? [editIndex] : selection
        var out = []
        for (var k = 0; k < sel.length; k++) {
            if (!paragraphMode) {
                var t = textItems[sel[k]]
                if (t) out.push([t.x, t.y, t.w, t.h])
                continue
            }
            var p = paragraphs[sel[k]]
            if (!p) continue
            for (var i = 0; i < textItems.length; i++) {
                var l = textItems[i], cx = l.x + l.w / 2, cy = l.y + l.h / 2
                if (!l.outlined && cx >= p.x && cx <= p.x + p.w && cy >= p.y && cy <= p.y + p.h) out.push([l.x, l.y, l.w, l.h])
            }
        }
        return out
    }
    function markSelection(kind) {
        var boxes = selectedLineBoxes()
        closeEditor(true)
        conv.markText(kind, JSON.stringify(boxes), "", "")
        selection = []
    }
    function kindName(k) {
        return ({ Note: "Note", Highlight: "Highlight", Underline: "Underline", StrikeOut: "Strike-out", Squiggly: "Squiggle",
                  FreeText: "Text box", Drawing: "Drawing", Stamp: "Stamp", Other: "Comment" })[k] || k
    }
    property string shapeFill: ""
    property string shapeStroke: "#1f4e79"
    property real shapeWidth: 1.5
    readonly property var shapes: pageText.shapes || []
    readonly property var links: pageText.links || []
    // The box around the selected lines or paragraphs (fractions of the page), or null.
    function selectionBox() {
        var sel = editIndex >= 0 ? [editIndex] : selection
        if (sel.length === 0) return null
        var x0 = 1, y0 = 1, x1 = 0, y1 = 0
        for (var k = 0; k < sel.length; k++) {
            var t = paragraphMode ? paragraphs[sel[k]] : textItems[sel[k]]
            if (!t) continue
            x0 = Math.min(x0, t.x); y0 = Math.min(y0, t.y); x1 = Math.max(x1, t.x + t.w); y1 = Math.max(y1, t.y + t.h)
        }
        return x1 > x0 ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : null
    }
    // A picture being cropped (its index), or -1.
    property int cropIndex: -1
    // Edit whole paragraphs instead of single lines.
    property bool paragraphMode: false
    // Words the dictionary does not know are underlined in the editors.
    property bool spellAsYouType: true
    // Counts words ignored or added, so the marks are checked again.
    property int spellingLearned: 0
    // Runs selected with Ctrl/Shift-click.
    property var selection: []
    // Copied runs with their look, for pasting with formatting.
    property var clip: []
    property string clipText: ""
    // Where the pointer last was on the page (fractions), for pasting.
    property point pastePoint: Qt.point(-1, -1)
    // Arrow-key moves of the selection not yet applied (fractions of the page).
    property real nudgeX: 0
    property real nudgeY: 0
    // Alignment guides while dragging (overlay pixels, -1: none).
    property real guideX: -1
    property real guideY: -1

    function familyOf(font) {
        var n = String(font || "").replace(/^[A-Z]{6}\+/, "").replace(/\s*\(.*\)$/, "").split(/[-,]/)[0]
        n = n.replace(/(PSMT|MT|PS|Bold|Italic|Oblique|Regular)+$/g, "").replace(/([a-z])([A-Z])/g, "$1 $2").trim()
        // The standard PDF fonts: their generic families.
        var std = { "Helvetica": "", "Arial": "", "Times": "serif", "Times Roman": "serif", "Courier": "mono" }
        return std[n] !== undefined ? std[n] : n
    }
    function copySelection(cut) {
        if (paragraphMode || selection.length === 0) return
        var sel = selection.slice().sort((a, b) => a - b)
        var items = [], lines = []
        for (var k = 0; k < sel.length; k++) {
            var t = textItems[sel[k]]
            if (!t) continue
            items.push({ x: t.x, y: t.y, text: t.text, size: t.size,
                         style: { family: familyOf(t.font) || (t.serif ? "serif" : ""), bold: t.bold, italic: t.italic, color: t.color } })
            lines.push(t.text)
        }
        clip = items
        clipText = lines.join("\n")
        clipHelper.text = clipText
        clipHelper.selectAll()
        clipHelper.copy()
        if (cut) { conv.deleteItems(JSON.stringify(sel)); selection = [] }
    }
    function paste() {
        clipHelper.text = ""
        clipHelper.paste()
        var sys = clipHelper.text
        var at = pastePoint.x >= 0 ? pastePoint : null
        if (clip.length > 0 && (sys.length === 0 || sys === clipText)) {
            // Formatted: keep the pieces' places relative to each other.
            // The group's top-left corner goes to the pointer, the group staying on the page.
            var x0 = Math.min.apply(null, clip.map(c => c.x)), y0 = Math.min.apply(null, clip.map(c => c.y))
            var x1 = Math.max.apply(null, clip.map(c => c.x + 0.6 * c.text.length * c.size / (pageText.w || 612)))
            var y1 = Math.max.apply(null, clip.map(c => c.y + 1.2 * c.size / (pageText.h || 792)))
            var tx = at ? at.x : x0 + 0.02, ty = at ? at.y : y0 + 0.02
            tx = Math.max(0, Math.min(tx, 1 - (x1 - x0)))
            ty = Math.max(0, Math.min(ty, 1 - (y1 - y0)))
            var dx = tx - x0, dy = ty - y0
            var placed = clip.map(c => Object.assign({}, c, { x: c.x + dx, y: c.y + dy }))
            reselect = placed
            conv.insertItems(JSON.stringify(placed))
        } else if (sys.trim().length > 0) {
            conv.insertItems(JSON.stringify([{ x: at ? at.x : 0.1, y: at ? at.y : 0.1, text: sys, size: 11, style: {} }]))
        }
    }
    readonly property bool canNudge: conv.editMode && editIndex < 0 && selection.length > 0 && !paragraphMode && !conv.editBusy
    function nudge(dx, dy) {
        nudgeX += dx
        nudgeY += dy
        nudgeTimer.restart()
    }
    // The run (or paragraph) in the on-page editor, -1 for none.
    property int editIndex: -1
    // Open the editor on this run once the page has been read again (Tab).
    property int nextAfterEdit: -1
    readonly property var editTarget: editIndex < 0 ? null : (paragraphMode ? paragraphs[editIndex] : textItems[editIndex])

    function openEditor(i) {
        var t = paragraphMode ? paragraphs[i] : textItems[i]
        if (!t)
            return
        editIndex = i
        editor.load(t)
    }
    // The look copied with "Copy look": pasted on selected text, or painted
    // on each line or paragraph clicked while `painting`.
    property var copiedLook: null
    // Linking text boxes: the next box drawn continues the text of the
    // insert dialog, or of paragraph `linkPara` (≥ 0).
    property bool linking: false
    property int linkPara: -1
    function startLinking(para) {
        linkPara = para
        linking = true
        conv.status = (para >= 0 ? "Draw the box the paragraph continues in" : "Draw the box the text continues in") + " — on this page or another; Esc cancels"
    }
    // A box drawn while linking (fractions of the page).
    function linkBox(b) {
        linking = false
        var f = { page: conv.previewPage - 1, x: b.x, y: b.y, w: b.width, h: b.height }
        if (linkPara >= 0) {
            // The paragraph's text in the text box dialog, with its look:
            // what does not fit its own place goes on in the new box.
            var p = paragraphs[linkPara], look = lookOf(linkPara)
            var st = look ? look.style : {}
            insertDialog.para = linkPara
            insertDialog.frames = [{ page: f.page, x: p.x, y: p.y, w: p.w, h: p.h * 1.02 }]
            insertDialog.page = f.page
            insertDialog.px = f.x; insertDialog.py = f.y; insertDialog.pw = f.w; insertDialog.ph = f.h
            insertDialog.keep = true
            insertDialog.open()
            insertField.text = p.text
            insertFamily.editText = st.family || ""
            insertSize.value = Math.round(st.size || 11)
            insertBold.checked = !!st.bold
            insertItalic.checked = !!st.italic
            insertDialog.pickedColor = st.color || "#000000"
            insertAlign.currentIndex = Math.max(0, ["left", "center", "right", "justify"].indexOf(p.align))
            linkPara = -1
            conv.status = "Edit the paragraph: what does not fit its place flows into the new box"
            return
        }
        insertDialog.frames = insertDialog.frames.concat([{ page: insertDialog.page, x: insertDialog.px, y: insertDialog.py, w: insertDialog.pw, h: insertDialog.ph }])
        insertDialog.page = f.page
        insertDialog.px = f.x; insertDialog.py = f.y; insertDialog.pw = f.w; insertDialog.ph = f.h
        insertDialog.keep = true
        insertDialog.open()
        conv.status = (insertDialog.frames.length + 1) + " linked boxes: the text flows through them in order"
    }
    // Linked boxes on the page shown (numbered), while they are being made.
    readonly property var linkOutlines: {
        if (!insertDialog.visible && !linking) return []
        var all = insertDialog.frames.concat(insertDialog.pw > 0 && insertDialog.ph > 0 ? [{ page: insertDialog.page, x: insertDialog.px, y: insertDialog.py, w: insertDialog.pw, h: insertDialog.ph }] : [])
        var out = []
        for (var i = 0; i < all.length; i++)
            if (all[i].page === conv.previewPage - 1 && all.length > 1) out.push(Object.assign({ n: i + 1 }, all[i]))
        return out
    }
    property bool painting: false
    property var savedStyles: { try { return JSON.parse(conv.textStyles) } catch (e) { return [] } }
    function installedFamily(font) {
        var f = familyOf(font)
        return f === "" ? "Arial" : f === "serif" ? "Times New Roman" : f === "mono" ? "Courier New" : f
    }
    function firstItemOf(i) {
        var t = paragraphMode ? paragraphs[i] : textItems[i]
        return !t ? null : paragraphMode ? textItems[t.items[0]] : t
    }
    // The look of line (or paragraph) i: font, size, weight, slant, colour,
    // and a paragraph's alignment and the spacing set in its editor.
    function lookOf(i) {
        var first = firstItemOf(i)
        if (!first) return null
        var look = {
            style: { family: installedFamily(first.font), size: first.size, bold: first.bold, italic: first.italic, color: first.color },
            font: first.font,
            label: (familyOf(first.font) || "Sans") + " " + first.size + " pt" + (first.bold ? " bold" : "") + (first.italic ? " italic" : "")
        }
        if (paragraphMode) {
            var fmt = { align: paragraphs[i].align }
            if (editIndex === i)
                for (var k in editor.fmt)
                    if (["align", "lineSpacing", "firstIndent", "spaceBefore", "spaceAfter", "list"].indexOf(k) >= 0) fmt[k] = editor.fmt[k]
            look.format = fmt
        }
        return look
    }
    function copyLook() {
        var i = editIndex >= 0 ? editIndex : selection.length > 0 ? selection[0] : -1
        copiedLook = i >= 0 ? lookOf(i) : null
        if (copiedLook) conv.status = "Copied the look: " + copiedLook.label + " — click text to give it this look, Esc to stop"
        painting = !!copiedLook
    }
    function applyLook(look, indices) {
        if (!look || indices.length === 0) return
        var out = []
        for (var k = 0; k < indices.length; k++) {
            var first = firstItemOf(indices[k])
            if (!first) continue
            var st = Object.assign({}, look.style)
            // The same font: the text keeps the PDF's own font.
            if (look.font === first.font || st.family === installedFamily(first.font)) delete st.family
            var e = { i: indices[k], style: st }
            if (paragraphMode && look.format) e.format = look.format
            out.push(e)
        }
        closeEditor(true)
        conv.applyLooks(JSON.stringify(out), paragraphMode)
    }
    // Lines (or paragraphs) that look like line i: same font, size, weight,
    // slant and colour.
    function selectSimilar() {
        var i = editIndex >= 0 ? editIndex : selection.length > 0 ? selection[0] : -1
        var a = firstItemOf(i)
        if (!a) return
        var n = paragraphMode ? paragraphs.length : textItems.length, sel = []
        for (var k = 0; k < n; k++) {
            var b = firstItemOf(k)
            if (b && b.font === a.font && Math.abs(b.size - a.size) < 0.3 && b.bold === a.bold && b.italic === a.italic && b.color === a.color)
                sel.push(k)
        }
        closeEditor(true)
        selection = sel
        conv.status = sel.length + (paragraphMode ? " paragraphs" : " lines") + " look like it"
    }
    function saveStyle(name) {
        if (!copiedLook || !name) return
        var list = savedStyles.filter(st => st.name !== name)
        list.push({ name: name, style: copiedLook.style, format: copiedLook.format || null, font: copiedLook.font, label: copiedLook.label })
        conv.textStyles = JSON.stringify(list)
        conv.saveSettings()
    }
    function deleteStyle(name) {
        conv.textStyles = JSON.stringify(savedStyles.filter(st => st.name !== name))
        conv.saveSettings()
    }
    function closeEditor(cancelPreview) {
        editIndex = -1
        if (cancelPreview)
            conv.cancelPreview()
    }
    function toggleSelected(i) {
        var s = selection.slice()
        var k = s.indexOf(i)
        if (k >= 0) s.splice(k, 1); else s.push(i)
        selection = s
    }
    function esc(t) {
        return String(t).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    }
    // Lines to select again once the page is read again (after a move or paste).
    property var reselect: []
    property int reselectTries: 0
    function selectLike(wanted) {
        // pageText.items, not textItems: this runs before that binding is updated.
        var items = pageText.items || []
        var found = []
        for (var k = 0; k < wanted.length; k++) {
            var w = wanted[k], best = -1, dist = 0.03
            for (var i = 0; i < items.length; i++) {
                var t = items[i]
                var d = Math.abs(t.x - w.x) + Math.abs(t.y - w.y)
                if (t.text.trim() === w.text.trim() && d < dist && found.indexOf(i) < 0) { best = i; dist = d }
            }
            if (best >= 0) found.push(best)
        }
        return found
    }
    onPageTextChanged: {
        selection = []
        if (reselect.length > 0 && !conv.previewing) {
            // The page can be read more than once while an edit is applied:
            // wait for the one that has the lines (a few tries at most).
            var found = selectLike(reselect)
            reselectTries += 1
            if (found.length > 0 || reselectTries > 3) {
                selection = found
                reselect = []
                reselectTries = 0
            }
        }
        if (nextAfterEdit >= 0) {
            var n = nextAfterEdit
            nextAfterEdit = -1
            if (n < (paragraphMode ? paragraphs.length : textItems.length))
                openEditor(n)
            else
                editIndex = -1
        } else if (editIndex >= 0 && !conv.previewing) {
            editIndex = -1
        }
    }

    // Colours of the structure overlay.
    readonly property var kindColors: ({
        "heading": "#8e44ad", "paragraph": "#2b78e4", "list": "#16a085", "table": "#27ae60",
        "column": "#95a5a6", "picture": "#e67e22", "figure": "#d35400", "equation": "#c0392b",
        "rule": "#7f8c8d", "textbox": "#f1c40f", "comment": "#e84393"
    })
    readonly property var kindNames: [
        ["heading", "Heading"], ["paragraph", "Paragraph"], ["list", "List item"], ["table", "Table"],
        ["column", "Column"], ["picture", "Picture"], ["figure", "Editable figure"], ["equation", "Equation"],
        ["textbox", "Text box"], ["comment", "Comment"]
    ]

    property bool quitting: false
    readonly property var recoverable: JSON.parse(conv.recoverableJson || "[]")
    readonly property var historySteps: JSON.parse(conv.historyJson || "[]")
    function clock(t) {
        if (!t) return ""
        var d = new Date(t * 1000), now = new Date()
        var hm = d.toLocaleTimeString(Qt.locale(), "HH:mm")
        return d.toDateString() === now.toDateString() ? hm : d.toLocaleDateString(Qt.locale(), Locale.ShortFormat) + " " + hm
    }
    Component.onCompleted: if (conv.crashed && recoverable.length > 0 && (conv.screenshotPath.length === 0 || conv.editDemo === "recover")) recoverDialog.open()
    onClosing: (close) => {
        conv.saveSettings()
        if (!quitting && conv.unsavedFiles() > 0) {
            close.accepted = false
            closeDialog.open()
        }
    }

    // Edits that were not saved as PDF when the window is closed.
    Dialog {
        id: closeDialog
        title: "Unsaved edits"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 520)
        ColumnLayout {
            anchors.fill: parent
            spacing: 10
            Label {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: conv.unsavedFiles() === 1
                      ? "One file has edits that were not saved as a PDF. They are kept, and come back when you open the file again."
                      : conv.unsavedFiles() + " files have edits that were not saved as PDFs. They are kept, and come back when you open the files again."
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Button { text: "Save PDFs…"; onClicked: { closeDialog.close(); saveAllDialog.open() } }
                Button { text: "Discard edits"; onClicked: { conv.discardAllEdits(); window.quitting = true; Qt.quit() } }
                Button { text: "Keep and quit"; highlighted: true; onClicked: { window.quitting = true; Qt.quit() } }
                Button { text: "Cancel"; onClicked: closeDialog.close() }
            }
        }
    }
    FolderDialog {
        id: saveAllDialog
        title: "Folder for the edited PDFs"
        onAccepted: { conv.saveAllEdited(selectedFolder); window.quitting = true; Qt.quit() }
    }

    // Confirms forgetting edits (removing an edited file from the list).
    Dialog {
        id: discardDialog
        property var action: null
        property string what: ""
        title: "Discard edits?"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 460)
        standardButtons: Dialog.Discard | Dialog.Cancel
        Label { width: parent.width; wrapMode: Text.WordWrap; text: discardDialog.what }
        onDiscarded: { if (action) action(); close() }
    }
    function confirmDiscard(what, action) {
        discardDialog.what = what
        discardDialog.action = action
        discardDialog.open()
    }

    // The system clipboard (QML has no clipboard API of its own).
    TextEdit { id: clipHelper; visible: false; textFormat: TextEdit.PlainText }

    Timer {
        id: nudgeTimer
        interval: 600
        onTriggered: {
            if (window.selection.length > 0 && (window.nudgeX !== 0 || window.nudgeY !== 0)) {
                window.reselect = window.selection.map(i => window.textItems[i]).filter(t => !!t)
                    .map(t => ({ text: t.text, x: t.x + window.nudgeX, y: t.y + window.nudgeY }))
                conv.moveItems(JSON.stringify(window.selection), window.nudgeX, window.nudgeY)
            }
            window.nudgeX = 0
            window.nudgeY = 0
        }
    }

    Converter {
        id: conv
        Component.onCompleted: openFromArguments()
        onFinished: (success, message) => {
            if (success) {
                doneLabel.text = "✔ " + message
                doneBanner.open()
            }
        }
    }

    FileDialog {
        id: openDialog
        title: "Open PDF files"
        fileMode: FileDialog.OpenFiles
        nameFilters: ["PDF documents (*.pdf)", "All files (*)"]
        onAccepted: conv.addUrls(selectedFiles)
    }

    // What conversions write, in the order of the core's formats.
    readonly property var formats: [
        { label: "Word document (.docx)", ext: "docx", filter: "Word documents (*.docx)" },
        { label: "OpenDocument text (.odt)", ext: "odt", filter: "OpenDocument text (*.odt)" },
        { label: "Web page (.html)", ext: "html", filter: "Web pages (*.html *.htm)" },
        { label: "Markdown (.md)", ext: "md", filter: "Markdown (*.md)" },
        { label: "E-book (.epub)", ext: "epub", filter: "EPUB e-books (*.epub)" },
        { label: "Excel workbook of the tables (.xlsx)", ext: "xlsx", filter: "Excel workbooks (*.xlsx)" }
    ]
    readonly property var format: formats[conv.outputFormat] || formats[0]

    FileDialog {
        id: saveDialog
        title: "Save " + window.format.label + " as"
        fileMode: FileDialog.SaveFile
        defaultSuffix: window.format.ext
        nameFilters: [window.format.filter]
        onAccepted: conv.setOutputUrl(selectedFile)
    }

    FolderDialog {
        id: folderDialog
        title: "Folder for the converted files"
        onAccepted: conv.setOutputFolderUrl(selectedFolder)
    }

    FileDialog {
        id: savePdfDialog
        title: "Save the edited PDF as"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "pdf"
        nameFilters: ["PDF documents (*.pdf)"]
        onAccepted: conv.saveEditedPdf(selectedFile)
    }

    // Every edit of the selected file: click one to go back (or forward) to it.
    Popup {
        id: historyPopup
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 420)
        height: Math.min(window.height - 80, 460)
        padding: 12
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            Label { text: "History"; font.bold: true }
            Label {
                text: "Click a step to go back to it; later steps stay until the next edit."
                color: window.subtle
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            ListView {
                id: historyList
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                ScrollBar.vertical: ScrollBar {}
                // The original first, then each edit.
                model: [{ label: "As opened", time: 0, done: true }].concat(window.historySteps)
                readonly property int current: conv.editCount
                delegate: ItemDelegate {
                    required property var modelData
                    required property int index
                    width: ListView.view.width
                    highlighted: index === historyList.current
                    enabled: !conv.editBusy && !conv.busy
                    onClicked: { window.closeEditor(false); conv.goToVersion(index); historyPopup.close() }
                    contentItem: RowLayout {
                        Label {
                            text: (index === historyList.current ? "▶ " : "    ") + (index > 0 ? index + ". " : "") + modelData.label
                            opacity: modelData.done ? 1 : 0.45
                            font.italic: !modelData.done
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                        }
                        Label { text: window.clock(modelData.time); color: window.subtle }
                    }
                }
            }
            RowLayout {
                Item { Layout.fillWidth: true }
                Button { text: "Close"; onClicked: historyPopup.close() }
            }
        }
    }

    // Conversions from the list and from a watched folder, newest first.
    readonly property var jobs: JSON.parse(conv.jobsJson || "[]")
    readonly property int activeJobs: jobs.filter(function(j) { return j.status === "waiting" || j.status === "converting" }).length
    function duration(s) { return s < 1 ? "under a second" : s < 60 ? Math.round(s) + " s" : Math.floor(s / 60) + " min " + Math.round(s % 60) + " s" }
    FolderDialog {
        id: watchDialog
        title: "Folder to watch for new PDFs"
        onAccepted: conv.setWatchFolderUrl(selectedFolder)
    }
    Timer {
        interval: 2000
        repeat: true
        running: conv.watching
        onTriggered: conv.pollWatch()
    }
    Popup {
        id: jobsPopup
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 620)
        height: Math.min(window.height - 80, 480)
        padding: 12
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            Label { text: "Jobs"; font.bold: true }
            RowLayout {
                Layout.fillWidth: true
                Label {
                    text: conv.watching
                        ? "Watching " + conv.watchFolder + ": each new PDF is converted to " + window.format.label + " once it stops changing."
                        : "Watch a folder to convert each PDF that arrives in it, using the settings of the Output box."
                    color: window.subtle
                    wrapMode: Text.Wrap
                    Layout.fillWidth: true
                }
                Button {
                    text: conv.watching ? "Stop watching" : "Watch a folder…"
                    onClicked: conv.watching ? conv.setWatchFolderUrl("") : watchDialog.open()
                }
            }
            ListView {
                id: jobsList
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                spacing: 2
                ScrollBar.vertical: ScrollBar {}
                model: window.jobs.slice().reverse()
                delegate: Frame {
                    id: job
                    required property var modelData
                    width: ListView.view.width
                    padding: 6
                    RowLayout {
                        anchors.fill: parent
                        spacing: 8
                        Label {
                            text: ({ waiting: "…", converting: "⟳", done: "✔", failed: "✖" })[job.modelData.status]
                            color: job.modelData.status === "failed" ? "#c00000" : job.modelData.status === "done" ? "#2e7d32" : window.subtle
                            font.pointSize: 12
                        }
                        ColumnLayout {
                            spacing: 0
                            Layout.fillWidth: true
                            Label {
                                text: job.modelData.name + " → " + job.modelData.outputName
                                elide: Text.ElideMiddle
                                Layout.fillWidth: true
                            }
                            Label {
                                text: [
                                    job.modelData.source === "watch" ? "watched folder" : "file list",
                                    window.clock(job.modelData.time),
                                    job.modelData.status === "waiting" ? "waiting" : job.modelData.status === "converting" ? "converting…" : window.duration(job.modelData.seconds),
                                    job.modelData.message
                                ].filter(function(x) { return x }).join(" · ")
                                color: job.modelData.status === "failed" ? "#c00000" : window.subtle
                                font.pointSize: 9
                                elide: Text.ElideRight
                                Layout.fillWidth: true
                                ToolTip.text: job.modelData.message
                                ToolTip.visible: job.modelData.message.length > 60 && jobHover.hovered
                                HoverHandler { id: jobHover }
                            }
                        }
                        ToolButton {
                            text: "Open"
                            visible: job.modelData.status === "done"
                            onClicked: Qt.openUrlExternally("file://" + job.modelData.output)
                        }
                        ToolButton {
                            text: "Retry"
                            visible: job.modelData.status === "failed"
                            onClicked: conv.retryJob(job.modelData.id)
                        }
                        ToolButton {
                            text: "×"
                            visible: job.modelData.status !== "converting"
                            onClicked: conv.removeJob(job.modelData.id)
                            ToolTip.text: "Remove from the list (the files stay)"
                            ToolTip.visible: hovered
                        }
                    }
                }
                Label {
                    anchors.centerIn: parent
                    visible: window.jobs.length === 0
                    text: "No jobs yet."
                    color: window.subtle
                }
            }
            RowLayout {
                Button {
                    text: "Clear finished"
                    enabled: window.jobs.length > window.activeJobs
                    onClicked: conv.clearJobs()
                }
                Item { Layout.fillWidth: true }
                Button { text: "Close"; onClicked: jobsPopup.close() }
            }
        }
    }

    // Files with edits left from earlier runs (after a crash it opens by itself).
    Dialog {
        id: recoverDialog
        title: conv.crashed ? "Recover your edits" : "Unsaved edits"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 520)
        property var picked: ({})
        onAboutToShow: {
            conv.refreshRecoverable()
            var p = {}
            for (var i = 0; i < window.recoverable.length; i++) p[window.recoverable[i].path] = true
            picked = p
        }
        function chosen() {
            var out = []
            for (var i = 0; i < window.recoverable.length; i++) if (picked[window.recoverable[i].path]) out.push(window.recoverable[i].path)
            return out
        }
        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: conv.crashed ? "The program did not close properly last time. These files have edits that were not saved as PDFs:"
                                   : "These files have edits from earlier that were not saved as PDFs:"
            }
            Repeater {
                model: window.recoverable
                delegate: CheckBox {
                    required property var modelData
                    checked: !!recoverDialog.picked[modelData.path]
                    text: modelData.name + " — " + modelData.edits + (modelData.edits === 1 ? " edit" : " edits") + (modelData.when ? ", " + window.clock(modelData.when) : "")
                    onToggled: { var p = Object.assign({}, recoverDialog.picked); p[modelData.path] = checked; recoverDialog.picked = p }
                    ToolTip.text: modelData.path
                    ToolTip.visible: hovered
                }
            }
            Label { visible: window.recoverable.length === 0; text: "Nothing to recover"; color: window.subtle }
            RowLayout {
                Button {
                    text: "Discard the chosen"
                    enabled: recoverDialog.chosen().length > 0
                    onClicked: window.confirmDiscard("The edits of " + recoverDialog.chosen().length + " file(s) will be lost.", function() { conv.discardRecoverable(JSON.stringify(recoverDialog.chosen())); recoverDialog.close() })
                }
                Item { Layout.fillWidth: true }
                Button { text: "Later"; onClicked: recoverDialog.close() }
                Button {
                    text: "Open with their edits"
                    highlighted: true
                    enabled: recoverDialog.chosen().length > 0
                    onClicked: { conv.recoverFiles(JSON.stringify(recoverDialog.chosen())); recoverDialog.close() }
                }
            }
        }
    }

    // A new sticky note.
    Dialog {
        id: noteDialog
        property real px: 0
        property real py: 0
        property string pickedColor: "#ffd966"
        title: "Add a note"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 420)
        standardButtons: Dialog.Ok | Dialog.Cancel
        onOpened: { noteText.text = ""; noteText.forceActiveFocus() }
        onAccepted: conv.addNote(px, py, noteText.text, pickedColor)
        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            ScrollView {
                Layout.fillWidth: true
                Layout.preferredHeight: 110
                TextArea { id: noteText; wrapMode: TextArea.Wrap; placeholderText: "Your note" }
            }
            Row {
                spacing: 4
                Repeater {
                    model: ["#ffd966", "#f4a6a6", "#a8d5a2", "#9fc5e8", "#d5a6e8"]
                    delegate: Rectangle {
                        required property string modelData
                        width: 18; height: 18; radius: 9
                        color: modelData
                        border.color: noteDialog.pickedColor === modelData ? window.accent : "#999999"
                        border.width: noteDialog.pickedColor === modelData ? 3 : 1
                        MouseArea { anchors.fill: parent; onClicked: noteDialog.pickedColor = parent.modelData }
                    }
                }
            }
            Label { text: "By " + (conv.commentAuthor || "an unnamed author"); color: window.subtle }
        }
    }

    // One comment: its text, answers and state; answer, mark, recolour or remove it.
    Popup {
        id: commentPopup
        property var comment: ({})
        readonly property var answers: window.comments.filter(function (r) { return r.replyTo === commentPopup.comment.annot })
        function show(c) { comment = c; commentText.text = c.text || ""; replyField.text = ""; open() }
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 460)
        padding: 14
        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            Label {
                font.bold: true
                text: window.kindName(commentPopup.comment.kind) + " — " + (commentPopup.comment.author || "Unknown") + (commentPopup.comment.date ? ", " + commentPopup.comment.date : "")
                Layout.fillWidth: true
                elide: Text.ElideRight
            }
            Label {
                visible: !!commentPopup.comment.state
                text: commentPopup.comment.state ? commentPopup.comment.state.state + (commentPopup.comment.state.by ? " by " + commentPopup.comment.state.by : "") : ""
                color: window.subtle
            }
            ScrollView {
                Layout.fillWidth: true
                Layout.preferredHeight: 80
                TextArea {
                    id: commentText
                    wrapMode: TextArea.Wrap
                    readOnly: commentPopup.comment.kind === "FreeText"
                    placeholderText: "No text"
                }
            }
            Button {
                text: "Save the text"
                visible: commentText.text !== (commentPopup.comment.text || "") && !commentText.readOnly
                onClicked: { conv.changeComment(commentPopup.comment.annot, JSON.stringify({ text: commentText.text })); commentPopup.close() }
            }
            Repeater {
                model: commentPopup.answers
                delegate: Label {
                    required property var modelData
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: "↳ <b>" + (modelData.author || "Unknown") + "</b>" + (modelData.date ? " (" + modelData.date + ")" : "") + ": " + modelData.text
                    textFormat: Text.StyledText
                }
            }
            RowLayout {
                TextField { id: replyField; Layout.fillWidth: true; placeholderText: "Answer…"; onAccepted: replyButton.clicked() }
                Button {
                    id: replyButton
                    text: "Answer"
                    enabled: replyField.text.trim().length > 0
                    onClicked: { conv.changeComment(commentPopup.comment.annot, JSON.stringify({ reply: replyField.text })); commentPopup.close() }
                }
            }
            RowLayout {
                Label { text: "Status" }
                Repeater {
                    model: ["Accepted", "Rejected", "Completed", "Cancelled", "None"]
                    delegate: Button {
                        required property string modelData
                        text: modelData === "None" ? "Clear" : modelData
                        flat: true
                        onClicked: { conv.changeComment(commentPopup.comment.annot, JSON.stringify({ state: modelData })); commentPopup.close() }
                    }
                }
            }
            RowLayout {
                visible: ["Note", "Highlight", "Underline", "StrikeOut", "Squiggly"].indexOf(commentPopup.comment.kind) >= 0
                Label { text: "Colour" }
                Repeater {
                    model: ["#ffd966", "#ffe100", "#f4a6a6", "#a8d5a2", "#9fc5e8", "#c00000", "#1f4e9c"]
                    delegate: Rectangle {
                        required property string modelData
                        width: 18; height: 18; radius: 9
                        color: modelData
                        border.color: commentPopup.comment.color === modelData ? window.accent : "#999999"
                        border.width: commentPopup.comment.color === modelData ? 3 : 1
                        MouseArea { anchors.fill: parent; onClicked: { conv.changeComment(commentPopup.comment.annot, JSON.stringify({ color: parent.modelData })); commentPopup.close() } }
                    }
                }
            }
            RowLayout {
                Button { text: "Remove the comment"; onClicked: { conv.changeComment(commentPopup.comment.annot, JSON.stringify({ delete: true })); commentPopup.close() } }
                Item { Layout.fillWidth: true }
                Button { text: "Close"; onClicked: commentPopup.close() }
            }
        }
    }

    // Accessibility: title, language, tags, problems, reading order.
    Popup {
        id: accessPanel
        parent: stage
        x: stage.width - width - 12
        y: 12
        width: Math.min(stage.width - 24, 380)
        height: stage.height - 24
        modal: false
        closePolicy: Popup.CloseOnEscape
        padding: 10
        onOpened: conv.refreshAccess()
        onClosed: window.accessSel = -1
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                Label { text: "Accessibility"; font.bold: true; Layout.fillWidth: true }
                BusyIndicator { running: conv.accessBusy || conv.editBusy; visible: running; Layout.preferredWidth: 22; Layout.preferredHeight: 22 }
                Button { text: "Close"; onClicked: accessPanel.close() }
            }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 6
                rowSpacing: 4
                Label { text: "Title" }
                TextField {
                    id: accessTitle
                    Layout.fillWidth: true
                    placeholderText: "What the document is"
                    text: window.access.title || ""
                }
                Label { text: "Language" }
                RowLayout {
                    Layout.fillWidth: true
                    ComboBox {
                        id: accessLang
                        Layout.fillWidth: true
                        editable: true
                        model: ["en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "nl-NL", "pt-BR", "pl-PL", "sv-SE", "ru-RU", "ar", "he", "hi-IN", "ja-JP", "zh-CN", "ko-KR"]
                        Component.onCompleted: editText = ""
                        Connections {
                            target: conv
                            function onAccessJsonChanged() { accessLang.editText = window.access.lang || "" }
                        }
                    }
                    Button {
                        text: "Apply"
                        enabled: !conv.editBusy && window.access.tagged !== undefined && (accessTitle.text.trim() !== (window.access.title || "") || accessLang.editText.trim() !== (window.access.lang || ""))
                        onClicked: {
                            var list = []
                            if (accessTitle.text.trim() !== (window.access.title || "")) list.push({ title: accessTitle.text.trim() })
                            if (accessLang.editText.trim() !== (window.access.lang || "")) list.push({ lang: accessLang.editText.trim() })
                            window.accessChange(list)
                        }
                    }
                }
            }
            Pane {
                Layout.fillWidth: true
                visible: window.access.tagged === false
                padding: 8
                background: Rectangle { color: window.dark ? "#3a2f20" : "#fff4e0"; radius: 4 }
                RowLayout {
                    anchors.fill: parent
                    Label {
                        Layout.fillWidth: true
                        wrapMode: Text.Wrap
                        text: "Not tagged: screen readers cannot tell headings, lists, tables and pictures apart. Tags can be added from the page layout."
                    }
                    Button { text: "Add tags"; enabled: !conv.editBusy; onClicked: conv.autoTag(accessLang.editText.trim()) }
                }
            }
            // PDF/UA-1, the standard for accessible PDF: its checks and the mark.
            RowLayout {
                Layout.fillWidth: true
                visible: !!window.access.ua
                CheckBox {
                    id: uaCheck
                    text: "PDF/UA-1"
                    padding: 0
                    ToolTip.text: "List the problems against PDF/UA-1, the standard for accessible PDF (what a program can check)"
                    ToolTip.visible: hovered
                }
                Label {
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                    readonly property var ua: window.access.ua || {}
                    text: ua.passes ? (ua.claimed ? "✓ passes, marked" : "✓ passes, not marked") : ua.errors === undefined ? "" : "✗ " + ua.errors + " problem" + (ua.errors === 1 ? "" : "s") + (ua.errors > ua.forPeople ? ", " + (ua.errors - ua.forPeople) + " fixed by Make" : "")
                    color: ua.passes ? "#2e8b57" : "#c0392b"
                }
                Button {
                    text: "Make PDF/UA"
                    enabled: !conv.editBusy && window.access.tagged === true && !!window.access.ua && window.access.ua.forPeople === 0 && !(window.access.ua.passes && window.access.ua.claimed)
                    onClicked: conv.markPdfua()
                    ToolTip.text: window.access.ua && window.access.ua.forPeople > 0 ? "First fix the problems that need a person (tick PDF/UA-1 to list them)" : "Fixes what needs no person (marks, metadata, tab order, fonts not embedded …) and marks the file as PDF/UA-1"
                    ToolTip.visible: hovered
                }
            }
            Label {
                readonly property var list: window.accessIssues
                text: window.access.issues === undefined ? "Reading…" : list.length === 0 ? "✓ No problems found" : "Problems (" + list.length + ")"
                font.bold: true
                color: window.access.issues !== undefined && list.length === 0 ? "#2e8b57" : window.palette.windowText
            }
            ListView {
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(contentHeight, 120)
                visible: window.accessIssues.length > 0
                clip: true
                model: window.accessIssues
                ScrollBar.vertical: ScrollBar {}
                delegate: ItemDelegate {
                    required property var modelData
                    width: ListView.view.width
                    padding: 3
                    onClicked: {
                        if (modelData.page > 0 && modelData.page !== conv.previewPage) conv.showPage(modelData.page)
                        if (modelData.elem !== null && modelData.elem !== undefined) window.accessSel = modelData.elem
                    }
                    contentItem: Label {
                        text: (modelData.error ? "✗ " : "! ") + (modelData.page > 0 ? "p. " + modelData.page + ": " : "") + modelData.message + (modelData.fixable ? " (fixed by Make PDF/UA)" : "")
                        color: modelData.error ? "#c0392b" : window.dark ? "#e0b050" : "#9a6a00"
                        wrapMode: Text.Wrap
                    }
                }
            }
            Label {
                text: "Reading order on page " + conv.previewPage + " (" + window.accessBlocks.length + ")"
                font.bold: true
                visible: window.access.tagged === true
            }
            ListView {
                id: accessList
                Layout.fillWidth: true
                Layout.fillHeight: true
                visible: window.access.tagged === true
                clip: true
                spacing: 2
                model: window.accessBlocks
                ScrollBar.vertical: ScrollBar {}
                delegate: Rectangle {
                    required property var modelData
                    required property int index
                    width: ListView.view.width
                    height: row.implicitHeight + 6
                    radius: 3
                    color: window.accessSel === modelData.id ? Qt.rgba(0.3, 0.5, 0.9, 0.18) : "transparent"
                    MouseArea { anchors.fill: parent; onClicked: window.accessSel = modelData.id }
                    RowLayout {
                        id: row
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.verticalCenter: parent.verticalCenter
                        spacing: 4
                        Rectangle {
                            Layout.preferredWidth: 20; Layout.preferredHeight: 20; radius: 10
                            color: window.accessColor(modelData.role)
                            Label { anchors.centerIn: parent; text: modelData.n; color: "white"; font.pixelSize: 10; font.bold: true }
                        }
                        ComboBox {
                            Layout.preferredWidth: 92
                            model: window.access.roles || []
                            currentIndex: (window.access.roles || []).indexOf(modelData.tag) >= 0 ? (window.access.roles || []).indexOf(modelData.tag) : (window.access.roles || []).indexOf(modelData.role)
                            enabled: !conv.editBusy
                            onActivated: if (currentText !== modelData.role) window.accessChange([{ elem: modelData.id, role: currentText }])
                            ToolTip.text: "What this is: paragraph, heading level, list item, table cell, picture …"
                            ToolTip.visible: hovered
                        }
                        Label {
                            visible: modelData.role !== "Figure" && modelData.role !== "Formula"
                            Layout.fillWidth: true
                            text: modelData.text
                            elide: Text.ElideRight
                        }
                        TextField {
                            visible: modelData.role === "Figure" || modelData.role === "Formula"
                            Layout.fillWidth: true
                            placeholderText: "Alternative text (what it shows)"
                            text: modelData.alt || ""
                            enabled: !conv.editBusy
                            onEditingFinished: if (text.trim() !== (modelData.alt || "")) window.accessChange([{ elem: modelData.id, alt: text.trim() }])
                        }
                        ToolButton {
                            text: "▲"
                            enabled: index > 0 && !conv.editBusy
                            onClicked: window.accessChange([{ elem: modelData.id, target: window.accessBlocks[index - 1].id, after: false }])
                            ToolTip.text: "Read earlier"
                            ToolTip.visible: hovered
                        }
                        ToolButton {
                            text: "▼"
                            enabled: index < window.accessBlocks.length - 1 && !conv.editBusy
                            onClicked: window.accessChange([{ elem: modelData.id, target: window.accessBlocks[index + 1].id, after: true }])
                            ToolTip.text: "Read later"
                            ToolTip.visible: hovered
                        }
                    }
                }
            }
            Item { Layout.fillHeight: true; visible: window.access.tagged !== true }
        }
    }
    Connections {
        target: conv
        function onEditCountChanged() { if (accessPanel.visible) conv.refreshAccess() }
        function onRedoCountChanged() { if (accessPanel.visible) conv.refreshAccess() }
        function onInputPathChanged() { if (accessPanel.visible) conv.refreshAccess() }
    }

    // Making the file smaller: how much, then a new version.
    Dialog {
        id: shrinkDialog
        title: "Make the file smaller"
        anchors.centerIn: parent
        modal: true
        width: 440
        standardButtons: Dialog.Close
        property string level: "medium"
        readonly property bool done: conv.status.toString().startsWith("Making the file smaller")
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            Repeater {
                model: [["lossless", "Lossless", "Unused and repeated objects, thumbnails and leftovers removed, everything compressed. Looks exactly the same."],
                        ["medium", "Medium", "Also pictures at 150 dpi where they are shown, photos as JPEG. For reading on screen and printing at home."],
                        ["strong", "Strong", "Pictures at 96 dpi, photos at lower quality. For e-mail."]]
                delegate: ColumnLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 0
                    RadioButton {
                        text: modelData[1]
                        font.bold: true
                        checked: shrinkDialog.level === modelData[0]
                        onClicked: shrinkDialog.level = modelData[0]
                    }
                    Label {
                        Layout.fillWidth: true
                        Layout.leftMargin: 30
                        wrapMode: Text.Wrap
                        opacity: 0.75
                        font.pixelSize: 12
                        text: modelData[2]
                    }
                }
            }
            Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                opacity: 0.6
                font.pixelSize: 11
                text: "A new version of the file, which Undo takes back. Digital signatures do not survive it."
            }
            RowLayout {
                Layout.fillWidth: true
                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    visible: shrinkDialog.done
                    text: conv.status.toString().replace("Making the file smaller: done — ", "✓ ")
                }
                BusyIndicator { running: conv.editBusy; visible: running; Layout.preferredWidth: 22; Layout.preferredHeight: 22 }
                Button { text: "Make smaller"; highlighted: true; enabled: !conv.editBusy; onClicked: conv.shrinkPdf(shrinkDialog.level) }
            }
        }
    }

    // A new form field's name and settings, once its box is placed.
    Popup {
        id: fieldPopup
        parent: editOverlay.parent
        width: 330
        modal: false
        closePolicy: Popup.CloseOnEscape
        padding: 10
        property string kind: "text"
        property var box: [0, 0, 0, 0]
        readonly property bool choice: kind === "combo" || kind === "list"
        readonly property bool button: kind === "check" || kind === "radio"
        onOpened: { fieldName.text = ""; fieldTip.text = ""; fieldValue.text = ""; fieldChoices.text = ""; fieldRequired.checked = false; fieldMultiline.checked = false; fieldOn.checked = false; fieldName.forceActiveFocus() }
        onClosed: window.drawField = ""
        function add() {
            var options = fieldChoices.text.split(/[\n,]/).map(function (o) { return o.trim() }).filter(function (o) { return o !== "" })
            conv.addFormField(JSON.stringify({
                kind: kind, name: fieldName.text.trim(), page: conv.previewPage, x: box[0], y: box[1], w: box[2], h: box[3],
                tooltip: fieldTip.text.trim(), value: button ? (fieldOn.checked ? "on" : "") : fieldValue.text,
                options: options, export: button ? fieldValue.text.trim() : "", multiline: fieldMultiline.checked, required: fieldRequired.checked }))
            close()
        }
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            Label {
                font.bold: true
                text: { for (var i = 0; i < window.fieldKinds.length; i++) if (window.fieldKinds[i][0] === fieldPopup.kind) return window.fieldKinds[i][1]; return "" }
            }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 6
                rowSpacing: 4
                Label { text: fieldPopup.kind === "radio" ? "Group" : "Name" }
                TextField {
                    id: fieldName
                    Layout.fillWidth: true
                    placeholderText: fieldPopup.kind === "radio" ? "Buttons with one group name are one choice" : "Automatic (e.g. Text1)"
                }
                Label { text: "Description" }
                TextField { id: fieldTip; Layout.fillWidth: true; placeholderText: "What screen readers say (default: the name)" }
                Label { text: "Choices"; visible: fieldPopup.choice }
                TextArea { id: fieldChoices; visible: fieldPopup.choice; Layout.fillWidth: true; Layout.preferredHeight: 70; placeholderText: "One per line (or separated by commas)" }
                Label { text: fieldPopup.button ? "Value" : fieldPopup.choice ? "Chosen" : "Text"; visible: fieldPopup.kind !== "signature" }
                TextField {
                    id: fieldValue
                    visible: fieldPopup.kind !== "signature"
                    Layout.fillWidth: true
                    placeholderText: fieldPopup.button ? "When selected (default Yes, or 1, 2 … in a group)" : fieldPopup.choice ? "The choice it starts with" : "The text it starts with"
                }
            }
            RowLayout {
                CheckBox { id: fieldOn; visible: fieldPopup.button; text: "Selected"; padding: 0 }
                CheckBox { id: fieldMultiline; visible: fieldPopup.kind === "text"; text: "Several lines"; padding: 0 }
                CheckBox { id: fieldRequired; visible: fieldPopup.kind !== "signature"; text: "Required"; padding: 0 }
            }
            Label {
                visible: fieldPopup.kind === "signature"
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                opacity: 0.7
                font.pixelSize: 12
                text: "An empty place for a digital signature: sign it with Document ▾ → Signatures…, or in another program."
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Button { text: "Cancel"; onClicked: fieldPopup.close() }
                Button { text: "Add"; highlighted: true; enabled: !fieldPopup.choice || fieldChoices.text.trim() !== ""; onClicked: fieldPopup.add() }
            }
        }
    }

    // Digital signatures: the file's, checked, and signing it.
    Popup {
        id: signPanel
        parent: stage
        x: stage.width - width - 12
        y: 12
        width: Math.min(stage.width - 24, 380)
        height: stage.height - 24
        modal: false
        closePolicy: Popup.CloseOnEscape
        padding: 10
        onOpened: conv.refreshSignatures()
        readonly property var list: JSON.parse(conv.signaturesJson)
        property url certificate: ""
        function sign() {
            conv.signPdf(certificate, signPassword.text, JSON.stringify({
                reason: signReason.text.trim(), location: signLocation.text.trim(),
                page: signVisible.checked ? conv.previewPage : 0, box: [0.55, 0.86, 0.4, 0.08] }))
        }
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                Label { text: "Signatures"; font.bold: true; Layout.fillWidth: true }
                BusyIndicator { running: conv.editBusy; visible: running; Layout.preferredWidth: 22; Layout.preferredHeight: 22 }
                Button { text: "Close"; onClicked: signPanel.close() }
            }
            Label {
                visible: signPanel.list.length === 0
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                opacity: 0.75
                text: "This file is not signed."
            }
            ListView {
                id: signList
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(contentHeight, 260)
                visible: signPanel.list.length > 0
                clip: true
                spacing: 6
                model: signPanel.list
                delegate: Pane {
                    width: signList.width
                    padding: 8
                    readonly property var sig: modelData
                    background: Rectangle {
                        radius: 4
                        color: !sig.valid ? (window.dark ? "#3a2222" : "#fdecea") : sig.wholeFile ? (window.dark ? "#1f3326" : "#e8f5ec") : (window.dark ? "#3a2f20" : "#fff4e0")
                    }
                    ColumnLayout {
                        width: parent.width
                        spacing: 2
                        Label {
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                            font.bold: true
                            text: (sig.valid ? (sig.wholeFile ? "✓ " : "◐ ") : "✗ ") + (sig.signer || "Unknown signer")
                            color: sig.valid ? (sig.wholeFile ? "#2e8b57" : "#b9770e") : "#c0392b"
                        }
                        Label {
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                            text: sig.problem ? "Cannot be checked: " + sig.problem
                                : !sig.valid ? "Invalid: the document was changed where it was signed, or the signature does not match its certificate."
                                : sig.wholeFile ? "Valid: the document is as it was signed."
                                : "Valid for the document as signed; " + sig.laterUpdates + " later change" + (sig.laterUpdates === 1 ? " is" : "s are") + " not covered."
                        }
                        Label {
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                            opacity: 0.75
                            font.pixelSize: 12
                            text: [sig.time ? "Signed " + sig.time : "", sig.reason ? "Reason: " + sig.reason : "", sig.location ? "Location: " + sig.location : "",
                                   "Certificate from " + (sig.selfSigned ? "the signer (self-signed)" : sig.issuer) + (sig.validTo ? ", valid to " + sig.validTo.slice(0, 10) : ""),
                                   sig.field + (sig.page > 0 ? " on page " + sig.page : ", invisible")].filter(function (t) { return t !== "" }).join("\n")
                        }
                    }
                }
            }
            Label {
                visible: signPanel.list.length > 0
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                opacity: 0.6
                font.pixelSize: 11
                text: "Whether the certificate is trusted (who issued it, whether it was revoked) is not checked."
            }
            MenuSeparator { Layout.fillWidth: true }
            Label { text: "Sign this document"; font.bold: true }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 6
                rowSpacing: 4
                Label { text: "Certificate" }
                RowLayout {
                    Layout.fillWidth: true
                    Label {
                        Layout.fillWidth: true
                        elide: Text.ElideMiddle
                        text: signPanel.certificate.toString() === "" ? "none chosen" : decodeURIComponent(signPanel.certificate.toString().split("/").pop())
                        opacity: signPanel.certificate.toString() === "" ? 0.6 : 1
                    }
                    Button { text: "Choose…"; onClicked: certDialog.open() }
                }
                Label { text: "Password" }
                TextField { id: signPassword; Layout.fillWidth: true; echoMode: TextInput.Password; placeholderText: "The certificate file's password" }
                Label { text: "Reason" }
                TextField { id: signReason; Layout.fillWidth: true; placeholderText: "e.g. I approve this document" }
                Label { text: "Location" }
                TextField { id: signLocation; Layout.fillWidth: true; placeholderText: "Optional" }
            }
            CheckBox {
                id: signVisible
                checked: true
                padding: 0
                text: "Show it at the bottom of page " + conv.previewPage
            }
            RowLayout {
                Layout.fillWidth: true
                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    opacity: 0.6
                    font.pixelSize: 11
                    text: "Edits made after signing are added after the signature: it stays valid for the version signed."
                }
                Button {
                    text: "Sign"
                    highlighted: true
                    enabled: !conv.editBusy && signPanel.certificate.toString() !== ""
                    onClicked: signPanel.sign()
                }
            }
            Item { Layout.fillHeight: true }
        }
    }
    FileDialog {
        id: certDialog
        title: "Sign with (a certificate with its key)"
        fileMode: FileDialog.OpenFile
        nameFilters: ["Certificates with keys (*.p12 *.pfx)", "All files (*)"]
        onAccepted: signPanel.certificate = selectedFile
    }
    Connections {
        target: conv
        function onEditCountChanged() { if (signPanel.visible) conv.refreshSignatures() }
        function onRedoCountChanged() { if (signPanel.visible) conv.refreshSignatures() }
        function onInputPathChanged() { if (signPanel.visible) conv.refreshSignatures() }
    }

    // What changed between two PDFs, page by page.
    Popup {
        id: comparePanel
        parent: stage
        x: stage.width - width - 12
        y: 12
        width: Math.min(stage.width - 24, 320)
        height: Math.min(stage.height - 24, 480)
        modal: false
        closePolicy: Popup.CloseOnEscape
        padding: 10
        ColumnLayout {
            anchors.fill: parent
            spacing: 6
            Label {
                Layout.fillWidth: true
                font.bold: true
                wrapMode: Text.Wrap
                text: !window.comparing ? "" : window.comparison.count === 0 ? "No changes from " + window.comparison.old : window.comparison.count + (window.comparison.count === 1 ? " change" : " changes") + " from " + window.comparison.old
            }
            Flow {
                Layout.fillWidth: true
                spacing: 8
                Repeater {
                    model: [["added", "added"], ["removed", "removed"], ["changed", "changed"], ["moved", "moved"], ["graphics", "pictures"]]
                    delegate: Row {
                        required property var modelData
                        spacing: 3
                        Rectangle { width: 10; height: 10; anchors.verticalCenter: parent.verticalCenter; color: window.compareColors[modelData[0]] }
                        Label { text: modelData[1]; font.pointSize: 8; color: window.subtle }
                    }
                }
            }
            ListView {
                id: compareList
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: window.compareRows
                ScrollBar.vertical: ScrollBar {}
                section.property: "section"
                section.delegate: Label {
                    required property string section
                    text: section
                    font.bold: true
                    topPadding: 6
                    bottomPadding: 2
                }
                delegate: ItemDelegate {
                    required property var modelData
                    width: ListView.view.width
                    onClicked: if (modelData.page !== conv.previewPage) conv.showPage(modelData.page)
                    contentItem: RowLayout {
                        spacing: 6
                        Rectangle { Layout.preferredWidth: 4; Layout.fillHeight: true; color: window.compareColors[modelData.change.kind] }
                        Label {
                            Layout.fillWidth: true
                            text: window.changeText(modelData.change)
                            wrapMode: Text.Wrap
                            maximumLineCount: 3
                            elide: Text.ElideRight
                        }
                    }
                }
            }
            RowLayout {
                Layout.fillWidth: true
                Button { text: "Save list…"; enabled: window.comparing; onClicked: compareSaveDialog.open(); ToolTip.text: "The changes as text"; ToolTip.visible: hovered }
                Button { text: "Save marked PDF…"; enabled: window.comparing && window.comparison.count > 0; onClicked: compareExportDialog.open(); ToolTip.text: "A copy of this file with each change marked as a comment"; ToolTip.visible: hovered }
                Item { Layout.fillWidth: true }
                Button { text: "Close"; onClicked: { comparePanel.close(); conv.clearComparison() } }
            }
        }
    }
    Connections {
        target: conv
        function onCompareJsonChanged() { if (window.comparing) comparePanel.open(); else comparePanel.close() }
    }
    FileDialog {
        id: compareFileDialog
        title: "Compare with (the older PDF)"
        fileMode: FileDialog.OpenFile
        nameFilters: ["PDF documents (*.pdf)"]
        onAccepted: conv.compareWith(selectedFile)
    }
    FileDialog {
        id: compareSaveDialog
        title: "Save the list of changes as"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "txt"
        nameFilters: ["Text files (*.txt)"]
        onAccepted: conv.saveComparison(selectedFile)
    }
    FileDialog {
        id: compareExportDialog
        title: "Save a copy with the changes marked as"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "pdf"
        nameFilters: ["PDF documents (*.pdf)"]
        onAccepted: conv.exportComparison(selectedFile)
    }

    // The page's comments, by author.
    Dialog {
        id: commentsDialog
        title: "Comments on page " + conv.previewPage
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 520)
        height: Math.min(window.height - 80, 520)
        standardButtons: Dialog.Close
        readonly property var authors: {
            var a = []
            for (var i = 0; i < window.topComments.length; i++) {
                var n = window.topComments[i].author || "Unknown"
                if (a.indexOf(n) < 0) a.push(n)
            }
            return ["Everyone"].concat(a)
        }
        readonly property var shown: window.topComments.filter(function (c) {
            return commentAuthorFilter.currentIndex <= 0 || (c.author || "Unknown") === commentAuthorFilter.currentText
        })
        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            RowLayout {
                Label { text: "From" }
                ComboBox { id: commentAuthorFilter; model: commentsDialog.authors; Layout.fillWidth: true }
            }
            Label { visible: commentsDialog.shown.length === 0; text: "No comments"; color: window.subtle }
            ListView {
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: commentsDialog.shown
                ScrollBar.vertical: ScrollBar {}
                delegate: ItemDelegate {
                    required property var modelData
                    width: ListView.view.width
                    onClicked: { commentsDialog.close(); commentPopup.show(modelData) }
                    contentItem: ColumnLayout {
                        spacing: 2
                        Label {
                            text: "<b>" + window.kindName(modelData.kind) + "</b> — " + (modelData.author || "Unknown") + (modelData.date ? ", " + modelData.date : "") + (modelData.state ? "  [" + modelData.state.state + "]" : "")
                            textFormat: Text.StyledText
                        }
                        Label { visible: !!modelData.text; text: modelData.text; elide: Text.ElideRight; Layout.fillWidth: true; color: window.subtle }
                    }
                }
            }
        }
    }
    FileDialog {
        id: commentExportDialog
        title: "Save the comments as"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "txt"
        nameFilters: ["Text files (*.txt)"]
        onAccepted: conv.exportComments(selectedFile)
    }
    Dialog {
        id: authorDialog
        title: "Your name on comments"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 380)
        standardButtons: Dialog.Ok | Dialog.Cancel
        onOpened: { authorField.text = conv.commentAuthor; authorField.selectAll(); authorField.forceActiveFocus() }
        onAccepted: { conv.commentAuthor = authorField.text.trim(); conv.saveSettings() }
        TextField { id: authorField; anchors.left: parent.left; anchors.right: parent.right; onAccepted: authorDialog.accept() }
    }

    // Where a link goes: a page number, or a web or e-mail address.
    Dialog {
        id: linkDialog
        // The link changed (its annotation index), or -1 for a new one over `box`.
        property int annot: -1
        property var box: null
        property string current: ""
        title: annot >= 0 ? "Change the link" : "Add a link"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 460)
        standardButtons: Dialog.Ok | Dialog.Cancel
        onOpened: { linkField.text = current; linkField.selectAll(); linkField.forceActiveFocus() }
        onAccepted: {
            if (annot >= 0) conv.setLink(annot, linkField.text)
            else if (box) conv.addLink(box.x, box.y, box.w, box.h, linkField.text)
        }
        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            TextField {
                id: linkField
                Layout.fillWidth: true
                placeholderText: "example.com, name@example.com or a page number"
                onAccepted: linkDialog.accept()
            }
            Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                color: window.subtle
                text: "A number goes to that page of this document (1 to " + conv.pageCount + "); an address opens in the browser or the mail program."
            }
            Button {
                visible: linkDialog.annot >= 0
                text: "Remove the link"
                onClicked: { conv.setLink(linkDialog.annot, ""); linkDialog.close() }
            }
        }
    }

    // Add new text where the page was clicked, or in a box drawn on it.
    Dialog {
        id: insertDialog
        property real px: 0
        property real py: 0
        // Width of the text box (fraction of the page); 0 for a point.
        property real pw: 0
        property real ph: 0
        property int page: 0
        // Boxes before this one that the text flows through (linked boxes).
        property var frames: []
        // Reopened after drawing a linked box: the text stays.
        property bool keep: false
        // A paragraph of the page the text replaces (its box is the first), or -1.
        property int para: -1
        property string pickedColor: "#000000"
        title: pw > 0 ? "Add a text box" : "Add text"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 600)
        standardButtons: Dialog.Ok | Dialog.Cancel
        onOpened: { if (!keep) insertField.text = ""; keep = false; insertField.forceActiveFocus() }
        function styleJson() {
            var fam = ["", "serif", "mono"][insertFamily.currentIndex]
            if (insertFamily.editText && insertFamily.find(insertFamily.editText) < 0) fam = insertFamily.editText
            var st = { family: fam, bold: insertBold.checked, italic: insertItalic.checked,
                       underline: insertUnderline.checked, strike: insertStrike.checked, color: pickedColor }
            if (pw > 0) { st.width = pw; st.align = ["left", "center", "right", "justify"][insertAlign.currentIndex] }
            if (insertFeatures.features) st.features = insertFeatures.features
            if (insertFeatures.smallCaps) st.smallCaps = true
            if (insertTabs.text.trim()) st.tabs = insertTabs.text
            // Tabs and no stops in a box: a right tab with dot leaders at its
            // right edge, as in a list of contents or prices.
            else if (pw > 0 && insertField.text.indexOf("\t") >= 0) st.tabs = Math.round(pw * (window.pageText.w || 612)) + "r."
            return JSON.stringify(st)
        }
        onAccepted: {
            var all = frames.concat([{ page: page, x: px, y: py, w: pw, h: ph }])
            if (para >= 0)
                conv.insertStory(JSON.stringify(all.slice(1)), insertField.text, insertSize.value, styleJson(), para)
            else if (frames.length > 0)
                conv.insertStory(JSON.stringify(all), insertField.text, insertSize.value, styleJson(), -1)
            else
                conv.insertText(px, py, insertField.text, insertSize.value, styleJson())
            frames = []
            para = -1
        }
        onRejected: { frames = []; para = -1 }

        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            ScrollView {
                Layout.fillWidth: true
                Layout.preferredHeight: 110
                TextArea {
                    id: insertField
                    placeholderText: insertDialog.pw > 0 ? "Text of the box: it wraps at the box's width" : "New text (Enter for a new line)"
                    wrapMode: TextEdit.Wrap
                    font.bold: insertBold.checked
                    font.italic: insertItalic.checked
                    font.underline: insertUnderline.checked
                    font.strikeout: insertStrike.checked
                    font.capitalization: insertFeatures.smallCaps ? Font.SmallCaps : Font.MixedCase
                    color: insertDialog.pickedColor
                    Keys.onReturnPressed: (event) => {
                        if (event.modifiers & Qt.ControlModifier) insertDialog.accept(); else event.accepted = false
                    }
                    // Tab types a tab (to the next tab stop); Ctrl+Tab leaves the field.
                    Keys.onTabPressed: (event) => {
                        if (event.modifiers & Qt.ControlModifier) { event.accepted = false; return }
                        insertField.insert(insertField.cursorPosition, "\t")
                        event.accepted = true
                    }
                }
            }
            RowLayout {
                spacing: 6
                ComboBox {
                    id: insertFamily
                    editable: true
                    model: ["Sans-serif", "Serif", "Monospace"]
                    ToolTip.text: "A generic family, or type the name of an installed font"
                    ToolTip.visible: hovered
                }
                SpinBox {
                    id: insertSize
                    from: 4
                    to: 96
                    value: 11
                    editable: true
                }
                Label { text: "pt" }
                ToolButton { id: insertBold; text: "B"; font.bold: true; checkable: true; ToolTip.text: "Bold"; ToolTip.visible: hovered }
                ToolButton { id: insertItalic; text: "I"; font.italic: true; checkable: true; ToolTip.text: "Italic"; ToolTip.visible: hovered }
                ToolButton { id: insertUnderline; text: "U"; font.underline: true; checkable: true; ToolTip.text: "Underline"; ToolTip.visible: hovered }
                ToolButton { id: insertStrike; text: "S"; font.strikeout: true; checkable: true; ToolTip.text: "Strike through"; ToolTip.visible: hovered }
                FeaturesButton { id: insertFeatures }
                ComboBox {
                    id: insertAlign
                    visible: insertDialog.pw > 0
                    model: ["Left", "Centre", "Right", "Justify"]
                }
                Button {
                    visible: insertDialog.pw > 0 && insertDialog.ph > 0
                    text: insertDialog.frames.length > 0 ? "Link another box (" + (insertDialog.frames.length + 1) + " linked)" : "Link another box…"
                    onClicked: { insertDialog.keep = true; insertDialog.close(); window.startLinking(-1) }
                    ToolTip.text: "Text that does not fit this box goes on in the next box you draw, on this page or another (like threaded text frames)"
                    ToolTip.visible: hovered
                }
                TextField {
                    id: insertTabs
                    Layout.preferredWidth: 120
                    placeholderText: "Tab stops"
                    ToolTip.text: "Where Tab goes, in points from the left: 300r. is right-aligned at 300 pt with dot leaders; l, r, c, d (decimal point) set the alignment, a character after it the leader. In a box, tabs without stops go to a right tab with dots at its edge."
                    ToolTip.visible: hovered || activeFocus
                }
            }
            RowLayout {
                spacing: 6
                Repeater {
                    model: window.swatches
                    delegate: Rectangle {
                        required property string modelData
                        width: 18
                        height: 18
                        radius: 9
                        color: modelData
                        border.width: insertDialog.pickedColor === modelData ? 3 : 1
                        border.color: insertDialog.pickedColor === modelData ? window.accent : "#999999"
                        MouseArea { anchors.fill: parent; onClicked: insertDialog.pickedColor = parent.modelData }
                    }
                }
                Button { text: "More…"; flat: true; onClicked: { colorDialog.target = "insert"; colorDialog.selectedColor = insertDialog.pickedColor; colorDialog.open() } }
                Item { Layout.fillWidth: true }
                Label { text: "Ctrl+Enter adds the text"; color: window.subtle; font.pointSize: 8 }
            }
        }
    }

    ColorDialog {
        id: colorDialog
        // Who asked: "insert", "run" or "span".
        property string target: ""
        onAccepted: {
            var c = String(selectedColor).substring(0, 7)
            if (selectedColor.a !== undefined) c = "#" + [selectedColor.r, selectedColor.g, selectedColor.b].map(v => ("0" + Math.round(v * 255).toString(16)).slice(-2)).join("")
            if (target === "insert") insertDialog.pickedColor = c
            else if (target === "run") { editor.pickedColor = c; editor.schedulePreview() }
            else if (target === "span") editor.setSpanColor(c)
        }
    }

    FileDialog {
        id: pictureDialog
        title: "Add a picture"
        fileMode: FileDialog.OpenFile
        nameFilters: ["Pictures (*.png *.jpg *.jpeg *.bmp *.gif *.webp *.tif *.tiff)", "All files (*)"]
        onAccepted: conv.insertImage(selectedFile)
    }
    FileDialog {
        id: replacePictureDialog
        title: "Replace the picture with"
        fileMode: FileDialog.OpenFile
        nameFilters: ["Pictures (*.png *.jpg *.jpeg *.bmp *.gif *.webp *.tif *.tiff)", "All files (*)"]
        onAccepted: conv.replaceImage(imageMenu.index, selectedFile)
    }
    FileDialog {
        id: insertPdfDialog
        title: "Insert the pages of a PDF"
        fileMode: FileDialog.OpenFile
        nameFilters: ["PDF documents (*.pdf)"]
        onAccepted: conv.insertPdf(selectedFile)
    }
    FileDialog {
        id: mergeDialog
        title: "Join the listed files into"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "pdf"
        nameFilters: ["PDF documents (*.pdf)"]
        onAccepted: conv.mergeFiles(selectedFile)
    }
    Dialog {
        id: extractDialog
        title: "Save pages as a PDF"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 420)
        standardButtons: Dialog.Ok | Dialog.Cancel
        onOpened: { pagesField.text = String(conv.previewPage); pagesField.selectAll(); pagesField.forceActiveFocus() }
        onAccepted: extractFileDialog.open()
        ColumnLayout {
            anchors.fill: parent
            Label { text: "Pages (e.g. 1-3, 7):" }
            TextField { id: pagesField; Layout.fillWidth: true; onAccepted: extractDialog.accept() }
        }
    }
    Dialog {
        id: marksDialog
        title: "Headers, footers and watermark"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 560)
        standardButtons: Dialog.Ok | Dialog.Cancel
        function spec() {
            var s = {
                header: [hLeft.text, hCentre.text, hRight.text],
                footer: [fLeft.text, fCentre.text, fRight.text],
                size: marksSize.value, margin: marksMargin.value,
                pages: marksPages.text, first: marksFirst.value
            }
            if (batesOn.checked) {
                // Bates numbers go bottom right unless placed elsewhere.
                var all = s.header.concat(s.footer).join(" ")
                if (all.indexOf("{bates}") < 0) {
                    if (s.footer[2].trim().length === 0) s.footer[2] = "{bates}"
                    else s.footer[2] += "  {bates}"
                }
                s.bates = { prefix: batesPrefix.text, suffix: batesSuffix.text, start: batesStart.value, digits: batesDigits.value }
            }
            if (wmText.text.trim().length > 0)
                s.watermark = { text: wmText.text, size: wmSize.value, color: wmColor.currentValue, opacity: wmOpacity.value / 100, angle: wmAngle.value, behind: wmBehind.checked }
            return JSON.stringify(s)
        }
        onAccepted: conv.addPageMarks(spec())
        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            Label {
                text: "Use {page}, {pages}, {bates}, {date} and {file} in the text."
                opacity: 0.7
                wrapMode: Text.WordWrap
                Layout.fillWidth: true
            }
            GridLayout {
                columns: 4
                Layout.fillWidth: true
                Label { text: "" }
                Label { text: "Left" }
                Label { text: "Centre" }
                Label { text: "Right" }
                Label { text: "Header" }
                TextField { id: hLeft; Layout.fillWidth: true }
                TextField { id: hCentre; Layout.fillWidth: true }
                TextField { id: hRight; Layout.fillWidth: true }
                Label { text: "Footer" }
                TextField { id: fLeft; Layout.fillWidth: true }
                TextField { id: fCentre; Layout.fillWidth: true; placeholderText: "Page {page} of {pages}" }
                TextField { id: fRight; Layout.fillWidth: true }
            }
            RowLayout {
                Label { text: "Size" }
                SpinBox { id: marksSize; from: 5; to: 36; value: 10; editable: true }
                Label { text: "From the edge (pt)" }
                SpinBox { id: marksMargin; from: 4; to: 144; value: 28; editable: true }
            }
            RowLayout {
                Label { text: "Pages" }
                TextField { id: marksPages; placeholderText: "all"; Layout.fillWidth: true }
                Label { text: "First number" }
                SpinBox { id: marksFirst; from: 1; to: 99999; value: 1; editable: true }
            }
            RowLayout {
                CheckBox { id: batesOn; text: "Bates numbers"; ToolTip.visible: hovered; ToolTip.text: "Shown where you type {bates}, else bottom right" }
                TextField { id: batesPrefix; placeholderText: "Prefix"; enabled: batesOn.checked; Layout.preferredWidth: 80 }
                SpinBox { id: batesStart; from: 0; to: 999999999; value: 1; editable: true; enabled: batesOn.checked }
                Label { text: "digits" }
                SpinBox { id: batesDigits; from: 1; to: 12; value: 6; editable: true; enabled: batesOn.checked }
                TextField { id: batesSuffix; placeholderText: "Suffix"; enabled: batesOn.checked; Layout.preferredWidth: 60 }
            }
            RowLayout {
                Label { text: "Watermark" }
                TextField { id: wmText; placeholderText: "e.g. DRAFT"; Layout.fillWidth: true }
                ComboBox {
                    id: wmColor
                    textRole: "text"
                    valueRole: "value"
                    model: [{ text: "Grey", value: "#a0a0a0" }, { text: "Red", value: "#c00000" }, { text: "Blue", value: "#1f4e9c" }, { text: "Black", value: "#000000" }]
                }
            }
            RowLayout {
                enabled: wmText.text.trim().length > 0
                Label { text: "Size" }
                SpinBox { id: wmSize; from: 12; to: 300; value: 90; editable: true }
                Label { text: "Angle" }
                SpinBox { id: wmAngle; from: -90; to: 90; value: 45; editable: true }
                Label { text: "Opacity %" }
                SpinBox { id: wmOpacity; from: 5; to: 100; value: 30; editable: true }
                CheckBox { id: wmBehind; text: "Behind text"; checked: true }
            }
        }
    }
    FileDialog {
        id: extractFileDialog
        title: "Save the pages as"
        fileMode: FileDialog.SaveFile
        defaultSuffix: "pdf"
        nameFilters: ["PDF documents (*.pdf)"]
        onAccepted: conv.extractPages(pagesField.text, selectedFile)
    }
    Dialog {
        id: splitDialog
        title: "Split into files"
        modal: true
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 420)
        standardButtons: Dialog.Ok | Dialog.Cancel
        onAccepted: splitFolderDialog.open()
        RowLayout {
            anchors.fill: parent
            Label { text: "Pages per file:" }
            SpinBox { id: splitEvery; from: 1; to: 9999; value: 1; editable: true }
        }
    }
    FolderDialog {
        id: splitFolderDialog
        title: "Folder for the parts"
        onAccepted: conv.splitPdf(splitEvery.value, selectedFolder)
    }

    // Find, tick the matches to change, replace.
    Dialog {
        id: findDialog
        title: "Find and replace in the PDF"
        modal: false
        anchors.centerIn: parent
        width: Math.min(window.width - 80, 760)
        height: Math.min(window.height - 80, 600)
        standardButtons: Dialog.Close
        readonly property var results: JSON.parse(conv.findJson)
        // Results of a spell check (with suggestions) rather than of a search.
        readonly property bool spelling: results.length > 0 && results[0].suggestions !== undefined
        property var unticked: ({})
        onOpened: findField.forceActiveFocus()
        onResultsChanged: unticked = ({})
        function options() {
            var o = { regex: regexBox.checked }
            if (styleBox.currentIndex === 1) o.bold = true
            if (styleBox.currentIndex === 2) o.italic = true
            if (styleBox.currentIndex === 3) o.bold = false
            if (fontField.text.trim().length > 0) o.font = fontField.text
            if (minSizeBox.value > 0) o.minSize = minSizeBox.value
            return JSON.stringify(o)
        }
        function hasFilter() { return styleBox.currentIndex > 0 || fontField.text.trim().length > 0 || minSizeBox.value > 0 }
        function search() {
            if (findField.text.length > 0 || hasFilter())
                conv.findText(findField.text, matchCase.checked, wholeWord.checked, options())
        }
        // The look given to the replacement text.
        function replaceStyle() {
            var st = {}
            if (repBold.checked) st.bold = true
            if (repItalic.checked) st.italic = true
            if (repUnderline.checked) st.underline = true
            if (repColor.length > 0) st.color = repColor
            return JSON.stringify(st)
        }
        property string repColor: ""
        function ticked() {
            var v = []
            for (var k = 0; k < results.length; k++)
                if (!unticked[results[k].i]) v.push(results[k].i)
            return v
        }

        ColumnLayout {
            anchors.fill: parent
            spacing: 8
            RowLayout {
                TextField { id: findField; Layout.fillWidth: true; placeholderText: "Find"; onAccepted: findDialog.search() }
                Button { text: "Find"; visible: !conv.findBusy; enabled: findField.text.length > 0 || findDialog.hasFilter(); onClicked: findDialog.search() }
                Button {
                    text: "Stop"
                    visible: conv.findBusy
                    onClicked: conv.stopFind()
                    ToolTip.text: "Stop searching and keep the matches found so far"
                    ToolTip.visible: hovered
                }
                Button {
                    text: "Check spelling"
                    enabled: !conv.findBusy
                    onClicked: conv.checkSpelling()
                    ToolTip.text: "List the words the installed dictionaries do not know, with suggestions"
                    ToolTip.visible: hovered
                }
            }
            RowLayout {
                CheckBox {
                    text: "Mark while typing"
                    checked: window.spellAsYouType
                    onToggled: window.spellAsYouType = checked
                    ToolTip.text: "Underline unknown words in the text being edited; right-click one for suggestions"
                    ToolTip.visible: hovered
                }
                CheckBox { id: matchCase; text: "Match case" }
                CheckBox { id: wholeWord; text: "Whole words" }
                CheckBox {
                    id: regexBox
                    text: "Regular expression"
                    ToolTip.text: "Find a pattern, e.g. \\d{4}; the replacement can use its groups as $1, $2"
                    ToolTip.visible: hovered
                }
            }
            RowLayout {
                Label { text: "In text that is"; color: window.subtle }
                ComboBox { id: styleBox; model: ["any style", "bold", "italic", "not bold"]; implicitWidth: 120 }
                TextField { id: fontField; placeholderText: "font (part of its name)"; Layout.preferredWidth: 170 }
                SpinBox {
                    id: minSizeBox
                    from: 0
                    to: 200
                    editable: true
                    implicitWidth: 130
                    textFromValue: (v) => v === 0 ? "any size" : "≥ " + v + " pt"
                    valueFromText: (t) => { var m = String(t).match(/\d+/); return m ? Number(m[0]) : 0 }
                }
                Item { Layout.fillWidth: true }
                BusyIndicator { running: conv.findBusy; visible: running; implicitHeight: 24; implicitWidth: 24 }
                Label {
                    color: window.subtle
                    // While a long document is searched: the page reached and the matches so far.
                    text: conv.findBusy && conv.status.startsWith("Searching") ? conv.status.replace("Searching… ", "")
                          : findDialog.results.length === 0 ? "" : findDialog.results.length + (findDialog.results.length === 1 ? " match" : " matches")
                }
            }
            ListView {
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                model: findDialog.results
                ScrollBar.vertical: ScrollBar {}
                delegate: CheckDelegate {
                    id: resultRow
                    required property var modelData
                    width: ListView.view.width
                    checked: !findDialog.unticked[modelData.i]
                    onToggled: {
                        var u = Object.assign({}, findDialog.unticked)
                        u[modelData.i] = !checked
                        findDialog.unticked = u
                    }
                    contentItem: RowLayout {
                        Label {
                            Layout.fillWidth: true
                            textFormat: Text.StyledText
                            elide: Text.ElideRight
                            text: "<font color='" + window.subtle + "'>p. " + modelData.page + "</font>  …" + window.esc(modelData.before)
                                  + "<b>" + window.esc(modelData.found) + "</b>" + window.esc(modelData.after) + "…"
                        }
                        // Spell check: a click on a suggestion corrects this word.
                        Repeater {
                            model: (modelData.suggestions || []).slice(0, 3)
                            delegate: Button {
                                required property string modelData
                                text: modelData
                                flat: true
                                enabled: !conv.editBusy && !conv.busy
                                onClicked: conv.replaceFound(JSON.stringify([resultRow.modelData.i]), modelData, "{}")
                            }
                        }
                        // Room for the tick box.
                        Item { implicitWidth: 28 }
                    }
                }
            }
            RowLayout {
                TextField { id: replaceField; Layout.fillWidth: true; placeholderText: regexBox.checked ? "Replace with ($1 for the first group)" : "Replace with" }
                ToolButton { id: repBold; text: "B"; font.bold: true; checkable: true; ToolTip.text: "Make the replacement bold"; ToolTip.visible: hovered }
                ToolButton { id: repItalic; text: "I"; font.italic: true; checkable: true; ToolTip.text: "Make the replacement italic"; ToolTip.visible: hovered }
                ToolButton { id: repUnderline; text: "U"; font.underline: true; checkable: true; ToolTip.text: "Underline the replacement"; ToolTip.visible: hovered }
                Repeater {
                    model: ["", "#c00000", "#1f4e79", "#2e7d32"]
                    delegate: Rectangle {
                        required property string modelData
                        width: 16
                        height: 16
                        radius: 8
                        color: modelData === "" ? "transparent" : modelData
                        border.width: findDialog.repColor === modelData ? 3 : 1
                        border.color: findDialog.repColor === modelData ? window.accent : "#999999"
                        Label { anchors.centerIn: parent; text: parent.modelData === "" ? "∅" : ""; font.pointSize: 7 }
                        MouseArea { anchors.fill: parent; onClicked: findDialog.repColor = parent.modelData }
                        ToolTip.text: modelData === "" ? "Keep the colour" : "Colour of the replacement"
                    }
                }
                Button {
                    text: "Redact ticked"
                    enabled: findDialog.results.length > 0 && !conv.editBusy && !conv.busy
                    onClicked: conv.redactFound(JSON.stringify(findDialog.ticked()))
                    ToolTip.text: "Remove the ticked matches permanently and black them out"
                    ToolTip.visible: hovered
                }
                Button {
                    text: "Replace ticked"
                    enabled: findDialog.results.length > 0 && !conv.editBusy && !conv.busy
                    onClicked: conv.replaceFound(JSON.stringify(findDialog.ticked()), replaceField.text, findDialog.replaceStyle())
                }
            }
        }
    }

    function statusText(s) {
        return s === "waiting" ? "Waiting" : s === "converting" ? "Converting…" : s === "done" ? "Done" : "Failed"
    }
    function statusColor(s) {
        return s === "done" ? "#2e9d57" : s === "failed" ? "#d64545" : s === "converting" ? accent : subtle
    }

    header: ToolBar {
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 8
            anchors.rightMargin: 8
            spacing: 8

            ToolButton {
                text: "Open PDF…"
                icon.name: "document-open"
                enabled: !conv.busy
                onClicked: openDialog.open()
            }
            Label {
                text: conv.documentInfo
                elide: Text.ElideRight
                color: window.subtle
                Layout.fillWidth: true
            }
            // Scans: an invisible text layer, so they can be searched and copied.
            ToolButton {
                text: "Make searchable"
                visible: conv.scannedPages > 0
                enabled: !conv.busy && !conv.editBusy
                ToolTip.visible: hovered
                ToolTip.text: "Recognise the scanned pages and put their text over the scan, invisibly: they can be searched, selected and copied, and look the same"
                onClicked: conv.makeSearchable("")
            }
            Button {
                text: conv.busy ? "Cancel" : (conv.pending > 1 ? "Convert " + conv.pending + " files" : (conv.outputFormat === 0 ? "Convert to Word" : "Convert"))
                highlighted: !conv.busy
                enabled: conv.busy || conv.pending > 0
                onClicked: conv.busy ? conv.cancel() : conv.convert()
            }
        }
    }

    SplitView {
        anchors.fill: parent
        orientation: Qt.Horizontal

        // ------------------------------------------------------------ preview
        Pane {
            SplitView.fillWidth: true
            SplitView.minimumWidth: 420
            padding: 12

            ColumnLayout {
                anchors.fill: parent
                spacing: 8

                Rectangle {
                    id: stage
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    color: window.dark ? "#2a2d33" : "#e6e9ee"
                    radius: 6

                    Image {
                        id: preview
                        anchors.fill: parent
                        anchors.margins: 16
                        source: conv.previewSource
                        fillMode: Image.PreserveAspectFit
                        asynchronous: true
                        cache: false
                        smooth: true
                        mipmap: true
                    }

                    // Detected structure over the page.
                    Item {
                        id: overlay
                        visible: conv.showStructure && !conv.editMode && preview.status === Image.Ready
                        x: preview.x + (preview.width - preview.paintedWidth) / 2
                        y: preview.y + (preview.height - preview.paintedHeight) / 2
                        width: preview.paintedWidth
                        height: preview.paintedHeight

                        Repeater {
                            model: window.structure
                            delegate: Rectangle {
                                required property var modelData
                                readonly property color kindColor: window.kindColors[modelData.kind] || "#888888"
                                x: modelData.x * overlay.width - 1
                                y: modelData.y * overlay.height - 1
                                width: Math.max(3, modelData.w * overlay.width + 2)
                                height: Math.max(3, modelData.h * overlay.height + 2)
                                color: Qt.rgba(kindColor.r, kindColor.g, kindColor.b, modelData.kind === "column" ? 0.04 : 0.14)
                                border.color: kindColor
                                border.width: modelData.kind === "column" ? 1 : 1.5
                                z: modelData.kind === "column" ? 0 : 1

                                MouseArea {
                                    id: hover
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    acceptedButtons: Qt.NoButton
                                }
                                ToolTip.visible: hover.containsMouse
                                ToolTip.text: modelData.label
                                ToolTip.delay: 300
                                // Equations say what they were rebuilt as.
                                Rectangle {
                                    visible: modelData.kind === "equation" && modelData.label !== "Equation"
                                    anchors.left: parent.left
                                    anchors.bottom: parent.top
                                    width: eqCaption.implicitWidth + 8
                                    height: eqCaption.implicitHeight + 2
                                    color: parent.kindColor
                                    radius: 2
                                    Label { id: eqCaption; anchors.centerIn: parent; text: modelData.label; color: "white"; font.pixelSize: 10 }
                                }
                            }
                        }
                    }

                    // The tags on this page, numbered in reading order.
                    Item {
                        id: accessOverlay
                        visible: accessPanel.visible && preview.status === Image.Ready
                        x: preview.x + (preview.width - preview.paintedWidth) / 2
                        y: preview.y + (preview.height - preview.paintedHeight) / 2
                        width: preview.paintedWidth
                        height: preview.paintedHeight
                        z: 31
                        Repeater {
                            model: window.accessBlocks
                            delegate: Rectangle {
                                required property var modelData
                                readonly property color tint: window.accessColor(modelData.role)
                                readonly property bool chosen: window.accessSel === modelData.id
                                x: modelData.box[0] * accessOverlay.width - 2
                                y: modelData.box[1] * accessOverlay.height - 2
                                width: Math.max(4, modelData.box[2] * accessOverlay.width + 4)
                                height: Math.max(4, modelData.box[3] * accessOverlay.height + 4)
                                color: Qt.rgba(tint.r, tint.g, tint.b, chosen ? 0.25 : 0.08)
                                border.color: tint
                                border.width: chosen ? 2.5 : 1
                                Rectangle {
                                    x: -9; y: -9
                                    width: 18; height: 18; radius: 9
                                    color: parent.tint
                                    Label { anchors.centerIn: parent; text: modelData.n; color: "white"; font.pixelSize: 9; font.bold: true }
                                }
                                MouseArea {
                                    id: tagHover
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    onClicked: {
                                        window.accessSel = modelData.id
                                        accessList.positionViewAtIndex(modelData.n - 1, ListView.Contain)
                                    }
                                }
                                ToolTip.visible: tagHover.containsMouse
                                ToolTip.text: modelData.role + (modelData.alt ? " — " + modelData.alt : modelData.text ? " — " + modelData.text.substring(0, 80) : "")
                                ToolTip.delay: 300
                            }
                        }
                    }

                    // The changes found by comparing, on this page.
                    Item {
                        id: compareOverlay
                        visible: window.comparing && preview.status === Image.Ready
                        x: preview.x + (preview.width - preview.paintedWidth) / 2
                        y: preview.y + (preview.height - preview.paintedHeight) / 2
                        width: preview.paintedWidth
                        height: preview.paintedHeight
                        z: 30
                        Repeater {
                            model: window.compareHere
                            delegate: Item {
                                id: change
                                required property var modelData
                                readonly property color tint: window.compareColors[modelData.kind] || "#888888"
                                anchors.fill: parent
                                // Where it was, for moved lines.
                                Repeater {
                                    model: change.modelData.kind === "moved" ? change.modelData.oldBoxes : []
                                    delegate: Rectangle {
                                        required property var modelData
                                        x: modelData[0] * compareOverlay.width - 1
                                        y: modelData[1] * compareOverlay.height - 1
                                        width: modelData[2] * compareOverlay.width + 2
                                        height: modelData[3] * compareOverlay.height + 2
                                        color: "transparent"
                                        border.color: change.tint
                                        border.width: 1
                                        opacity: 0.5
                                    }
                                }
                                Repeater {
                                    model: change.modelData.boxes
                                    delegate: Rectangle {
                                        required property var modelData
                                        readonly property bool removed: change.modelData.kind === "removed"
                                        readonly property bool whole: change.modelData.kind === "page added"
                                        // Removed text: a bar where it was (before the next word).
                                        x: modelData[0] * compareOverlay.width - (removed ? 3 : 1)
                                        y: modelData[1] * compareOverlay.height - 1
                                        width: removed ? 3 : modelData[2] * compareOverlay.width + 2
                                        height: modelData[3] * compareOverlay.height + 2
                                        color: whole ? "transparent" : Qt.rgba(change.tint.r, change.tint.g, change.tint.b, removed ? 1 : 0.22)
                                        border.color: change.tint
                                        border.width: whole ? 4 : 1
                                        MouseArea {
                                            id: changeHover
                                            anchors.fill: parent
                                            anchors.margins: removed ? -4 : 0
                                            hoverEnabled: true
                                            acceptedButtons: Qt.NoButton
                                        }
                                        ToolTip.visible: changeHover.containsMouse
                                        ToolTip.text: window.changeText(change.modelData)
                                        ToolTip.delay: 200
                                    }
                                }
                            }
                        }
                    }

                    // Text runs (or paragraphs) that can be edited.
                    Item {
                        id: editOverlay
                        visible: conv.editMode && preview.status === Image.Ready
                        x: preview.x + (preview.width - preview.paintedWidth) / 2
                        y: preview.y + (preview.height - preview.paintedHeight) / 2
                        width: preview.paintedWidth
                        height: preview.paintedHeight
                        enabled: !conv.busy

                        Repeater {
                            model: window.linkOutlines
                            delegate: Rectangle {
                                required property var modelData
                                x: modelData.x * editOverlay.width
                                y: modelData.y * editOverlay.height
                                width: modelData.w * editOverlay.width
                                height: modelData.h * editOverlay.height
                                color: "transparent"
                                border.color: window.accent
                                border.width: 1.5
                                z: 20
                                Rectangle {
                                    width: 16; height: 16; radius: 8
                                    x: -8; y: -8
                                    color: window.accent
                                    Label { anchors.centerIn: parent; text: modelData.n; color: "white"; font.pixelSize: 10; font.bold: true }
                                }
                            }
                        }
                        // A click on empty space adds text there; dragging
                        // draws a text box the text wraps in.
                        MouseArea {
                            id: emptyArea
                            anchors.fill: parent
                            cursorShape: Qt.IBeamCursor
                            property point start
                            property rect band: Qt.rect(0, 0, 0, 0)
                            hoverEnabled: true
                            onPressed: (m) => { start = Qt.point(m.x, m.y); band = Qt.rect(m.x, m.y, 0, 0) }
                            onPositionChanged: (m) => {
                                window.pastePoint = Qt.point(m.x / width, m.y / height)
                                if (pressed && window.editIndex < 0)
                                    band = Qt.rect(Math.min(start.x, m.x), Math.min(start.y, m.y), Math.abs(m.x - start.x), Math.abs(m.y - start.y))
                            }
                            onReleased: (m) => {
                                var b = band
                                band = Qt.rect(0, 0, 0, 0)
                                if (window.editIndex >= 0) {
                                    window.closeEditor(true)
                                    return
                                }
                                window.selection = []
                                var box = b.width > 12
                                if (window.linking) {
                                    if (box && b.height > 6) window.linkBox(Qt.rect(b.x / width, b.y / height, b.width / width, b.height / height))
                                    else { window.linking = false; window.linkPara = -1; conv.status = "No box linked" }
                                    return
                                }
                                insertDialog.page = conv.previewPage - 1
                                insertDialog.ph = box ? b.height / height : 0
                                insertDialog.frames = []
                                insertDialog.para = -1
                                insertDialog.px = (box ? b.x : m.x) / width
                                insertDialog.py = (box ? b.y : m.y) / height
                                insertDialog.pw = box ? b.width / width : 0
                                insertDialog.open()
                            }
                            onExited: window.pastePoint = Qt.point(-1, -1)
                            Rectangle {
                                x: emptyArea.band.x
                                y: emptyArea.band.y
                                width: emptyArea.band.width
                                height: emptyArea.band.height
                                visible: width > 0
                                color: Qt.rgba(window.accent.r, window.accent.g, window.accent.b, 0.08)
                                border.color: window.accent
                                border.width: 1.5
                            }
                        }

                        Repeater {
                            model: window.paragraphMode ? window.paragraphs : window.textItems
                            delegate: Rectangle {
                                id: box
                                required property var modelData
                                required property int index
                                readonly property bool outlined: !window.paragraphMode && modelData.outlined === true
                                readonly property bool selected: window.selection.indexOf(index) >= 0
                                readonly property bool current: window.editIndex === index
                                property real dragX: 0
                                property real dragY: 0
                                x: modelData.x * editOverlay.width - 2 + dragX + (selected ? window.nudgeX * editOverlay.width : 0)
                                y: modelData.y * editOverlay.height - 2 + dragY + (selected ? window.nudgeY * editOverlay.height : 0)
                                width: Math.max(4, modelData.w * editOverlay.width + 4)
                                height: Math.max(4, modelData.h * editOverlay.height + 4)
                                radius: 2
                                readonly property color tint: outlined ? "#e67e22" : window.accent
                                color: Qt.rgba(tint.r, tint.g, tint.b, selected || current ? 0.22 : (textHover.containsMouse ? 0.16 : 0.05))
                                border.color: selected || current || textHover.containsMouse ? tint : Qt.rgba(tint.r, tint.g, tint.b, 0.4)
                                border.width: selected || current ? 2 : 1

                                MouseArea {
                                    id: textHover
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: dragging ? Qt.ClosedHandCursor : Qt.PointingHandCursor
                                    property point start
                                    property bool dragging: false
                                    onPressed: (mouse) => { start = Qt.point(mouse.x, mouse.y); dragging = false }
                                    onPositionChanged: (mouse) => {
                                        if (!pressed || window.paragraphMode || box.outlined || conv.editBusy)
                                            return
                                        var dx = mouse.x - start.x, dy = mouse.y - start.y
                                        if (!dragging && Math.abs(dx) + Math.abs(dy) > 5)
                                            dragging = true
                                        if (!dragging) return
                                        // Snap to the left edges and tops of the other lines.
                                        var W = editOverlay.width, H = editOverlay.height
                                        var nx = box.modelData.x * W + dx, ny = box.modelData.y * H + dy
                                        var gx = -1, gy = -1, best = 5, bestY = 4
                                        for (var k = 0; k < window.textItems.length; k++) {
                                            if (k === box.index) continue
                                            var o = window.textItems[k]
                                            var ex = Math.abs(o.x * W - nx), ey = Math.abs(o.y * H - ny)
                                            if (ex < best) { best = ex; gx = o.x * W }
                                            if (ey < bestY) { bestY = ey; gy = o.y * H }
                                        }
                                        if (gx >= 0) dx += gx - nx
                                        if (gy >= 0) dy += gy - ny
                                        window.guideX = gx
                                        window.guideY = gy
                                        box.dragX = dx
                                        box.dragY = dy
                                    }
                                    onReleased: (mouse) => {
                                        window.guideX = -1
                                        window.guideY = -1
                                        if (dragging) {
                                            conv.moveText(box.index, box.dragX / editOverlay.width, box.dragY / editOverlay.height)
                                            dragging = false
                                            return
                                        }
                                    }
                                    onClicked: (mouse) => {
                                        if (box.dragX !== 0 || box.dragY !== 0)
                                            return
                                        if (mouse.modifiers & (Qt.ControlModifier | Qt.ShiftModifier | Qt.MetaModifier)) {
                                            window.toggleSelected(box.index)
                                            return
                                        }
                                        if (window.painting && window.copiedLook) {
                                            window.applyLook(window.copiedLook, [box.index])
                                            return
                                        }
                                        window.selection = []
                                        window.openEditor(box.index)
                                    }
                                }
                                ToolTip.visible: textHover.containsMouse && window.editIndex < 0
                                ToolTip.text: window.paragraphMode
                                              ? (modelData.role ? modelData.role + " · " : "") + "Paragraph, " + modelData.lines + (modelData.lines === 1 ? " line" : " lines") + " — click to edit, Ctrl-click to select (to join)"
                                              : modelData.font + " · " + modelData.size + " pt — click to edit, drag to move, Ctrl-click to select"
                                ToolTip.delay: 500
                            }
                        }
                    }

                    // Form fields and free-text notes: click to fill in or change.
                    Repeater {
                        model: conv.editMode && !window.redactMode && preview.status === Image.Ready ? (window.pageText.annots || []) : []
                        delegate: Rectangle {
                            id: fieldBox
                            required property var modelData
                            readonly property bool toggle: modelData.kind === "CheckBox" || modelData.kind === "RadioButton"
                            readonly property bool on: toggle && modelData.value !== "Off" && modelData.value !== "" && (modelData.kind === "CheckBox" || modelData.value === modelData.on)
                            x: editOverlay.x + modelData.x * editOverlay.width
                            y: editOverlay.y + modelData.y * editOverlay.height
                            width: Math.max(8, modelData.w * editOverlay.width)
                            height: Math.max(8, modelData.h * editOverlay.height)
                            z: 4
                            radius: 2
                            color: Qt.rgba(0.56, 0.27, 0.68, fieldArea.containsMouse ? 0.2 : 0.07)
                            border.color: "#8e44ad"
                            border.width: fieldArea.containsMouse ? 2 : 1
                            MouseArea {
                                id: fieldArea
                                anchors.fill: parent
                                hoverEnabled: true
                                enabled: !conv.editBusy
                                cursorShape: fieldBox.modelData.readOnly ? Qt.ForbiddenCursor : Qt.PointingHandCursor
                                onClicked: {
                                    var m = fieldBox.modelData
                                    if (m.readOnly) return
                                    window.closeEditor(true)
                                    if (m.kind === "CheckBox") conv.setAnnotation(m.i, fieldBox.on ? "off" : "on")
                                    else if (m.kind === "RadioButton") { if (!fieldBox.on) conv.setAnnotation(m.i, m.on) }
                                    else fieldEditor.edit(m, fieldBox)
                                }
                            }
                            ToolTip.visible: fieldArea.containsMouse
                            ToolTip.delay: 400
                            ToolTip.text: (modelData.kind === "FreeText" ? "Note" : (modelData.name || "Field")) + (modelData.readOnly ? " (read-only)" : "")
                                          + (toggle ? (on ? " — on, click to clear" : " — click to select") : " — click to change")
                        }
                    }
                    Popup {
                        id: fieldEditor
                        property var field: ({})
                        z: 30
                        padding: 10
                        modal: false
                        focus: true
                        function edit(m, box) {
                            field = m
                            fieldText.text = m.value
                            fieldArea2.text = m.value
                            fieldChoice.currentIndex = Math.max(0, (m.options || []).indexOf(m.value))
                            x = Math.max(4, Math.min(box.x, stage.width - width - 4))
                            y = box.y + box.height + 6 + height > stage.height ? Math.max(4, box.y - height - 6) : box.y + box.height + 6
                            open()
                            if (multi) fieldArea2.forceActiveFocus(); else if (!choice) { fieldText.forceActiveFocus(); fieldText.selectAll() }
                        }
                        readonly property bool choice: field.kind === "ComboBox" || field.kind === "ListBox"
                        readonly property bool multi: field.kind === "FreeText" || field.multiline === true
                        function value() { return choice ? fieldChoice.currentText : multi ? fieldArea2.text : fieldText.text }
                        function commit() { conv.setAnnotation(field.i, value()); close() }
                        background: Rectangle { color: window.palette.window; border.color: "#8e44ad"; border.width: 1.5; radius: 6 }
                        ColumnLayout {
                            spacing: 6
                            Label {
                                text: fieldEditor.field.kind === "FreeText" ? "Note on the page" : (fieldEditor.field.name || "Form field")
                                      + (fieldEditor.field.maxLen ? " · at most " + fieldEditor.field.maxLen + " characters" : "")
                                color: window.subtle
                                font.pointSize: 9
                            }
                            TextField {
                                id: fieldText
                                visible: !fieldEditor.choice && !fieldEditor.multi
                                Layout.preferredWidth: 320
                                maximumLength: fieldEditor.field.maxLen || 32767
                                onAccepted: fieldEditor.commit()
                                Keys.onEscapePressed: fieldEditor.close()
                            }
                            ScrollView {
                                visible: fieldEditor.multi
                                Layout.preferredWidth: 360
                                Layout.preferredHeight: 110
                                TextArea {
                                    id: fieldArea2
                                    wrapMode: TextEdit.Wrap
                                    Keys.onEscapePressed: fieldEditor.close()
                                    Keys.onReturnPressed: (event) => { if (event.modifiers & Qt.ControlModifier) fieldEditor.commit(); else event.accepted = false }
                                }
                            }
                            ComboBox {
                                id: fieldChoice
                                visible: fieldEditor.choice
                                Layout.preferredWidth: 320
                                model: fieldEditor.field.options || []
                            }
                            RowLayout {
                                Item { Layout.fillWidth: true }
                                Button { text: "Cancel"; onClicked: fieldEditor.close() }
                                Button { text: "Apply"; highlighted: true; enabled: !conv.editBusy; onClicked: fieldEditor.commit() }
                            }
                        }
                    }

                    // Alignment guides while a line is dragged.
                    Rectangle {
                        visible: window.guideX >= 0
                        x: editOverlay.x + window.guideX
                        y: editOverlay.y
                        width: 1
                        height: editOverlay.height
                        color: "#e91e63"
                        z: 16
                    }
                    Rectangle {
                        visible: window.guideY >= 0
                        x: editOverlay.x
                        y: editOverlay.y + window.guideY
                        width: editOverlay.width
                        height: 1
                        color: "#e91e63"
                        z: 16
                    }

                    // Small capitals and OpenType features ("onum -liga ss01"), in a menu.
                    component FeaturesButton: ToolButton {
                        id: fbtn
                        property string features: ""
                        property bool smallCaps: false
                        signal opening()
                        signal edited()
                        text: "ﬁ ▾"
                        highlighted: smallCaps || features.length > 0
                        ToolTip.text: "Small capitals and OpenType features: figures, ligatures, kerning, stylistic sets"
                        ToolTip.visible: hovered && !fmenu.visible
                        function has(t) { return (" " + features + " ").indexOf(" " + t + " ") >= 0 }
                        // Turns tags on, or off when the first is on.
                        function flip(tags) {
                            var on = has(tags[0])
                            var list = features.split(/\s+/).filter((s) => s.length > 0 && tags.indexOf(s) < 0)
                            if (!on) list = list.concat(tags)
                            features = list.join(" ")
                            edited()
                        }
                        function mark(on) { return on ? "✓ " : "    " }
                        onClicked: { opening(); fmenu.open() }
                        Menu {
                            id: fmenu
                            y: fbtn.height
                            MenuItem { text: fbtn.mark(fbtn.smallCaps) + "Small capitals"; onTriggered: { fbtn.smallCaps = !fbtn.smallCaps; fbtn.edited() } }
                            MenuSeparator {}
                            MenuItem { text: fbtn.mark(fbtn.has("onum")) + "Old-style figures"; onTriggered: fbtn.flip(["onum"]) }
                            MenuItem { text: fbtn.mark(fbtn.has("tnum")) + "Tabular figures"; onTriggered: fbtn.flip(["tnum"]) }
                            MenuItem { text: fbtn.mark(fbtn.has("frac")) + "Fractions"; onTriggered: fbtn.flip(["frac"]) }
                            MenuItem { text: fbtn.mark(fbtn.has("-liga")) + "No ligatures"; onTriggered: fbtn.flip(["-liga", "-clig"]) }
                            MenuItem { text: fbtn.mark(fbtn.has("dlig")) + "Rare ligatures"; onTriggered: fbtn.flip(["dlig"]) }
                            MenuItem { text: fbtn.mark(fbtn.has("-kern")) + "No kerning"; onTriggered: fbtn.flip(["-kern"]) }
                            MenuSeparator {}
                            TextField {
                                width: 220
                                text: fbtn.features
                                placeholderText: "Other features: ss01 salt=2 …"
                                onEditingFinished: { if (text.trim() !== fbtn.features) { fbtn.features = text.trim(); fbtn.edited() } }
                            }
                        }
                    }

                    // Wavy red lines under the words of an editor (`parent`, a TextInput
                    // or TextEdit) the dictionary does not know, checked a moment after
                    // typing stops; right-click one for suggestions.
                    component SpellMarks: Item {
                        id: sm
                        // The editor's plain text, in its own positions.
                        property string plain: ""
                        property bool active: true
                        property var marks: []
                        signal replaced()
                        anchors.fill: parent
                        onPlainChanged: spellTimer.restart()
                        onActiveChanged: spellTimer.restart()
                        Timer {
                            id: spellTimer
                            interval: 300
                            onTriggered: sm.marks = sm.active && window.spellAsYouType && sm.plain.length > 0 ? JSON.parse(conv.spellMarks(sm.plain)) : []
                        }
                        Connections {
                            target: window
                            function onSpellAsYouTypeChanged() { spellTimer.restart() }
                            function onSpellingLearnedChanged() { spellTimer.restart() }
                        }
                        function markAt(pos) {
                            for (var i = 0; i < marks.length; i++)
                                if (pos >= marks[i][0] && pos <= marks[i][1]) return marks[i]
                            return null
                        }
                        function replace(m, word) {
                            var t = sm.parent
                            t.remove(m[0], m[1])
                            t.insert(m[0], word)
                            t.cursorPosition = m[0] + word.length
                            sm.replaced()
                        }
                        Repeater {
                            model: sm.marks
                            delegate: Canvas {
                                // Read the layout again when it changes (font, size, wrapping).
                                readonly property rect a: { sm.parent.contentWidth; sm.parent.contentHeight; sm.parent.width; return sm.parent.positionToRectangle(modelData[0]) }
                                readonly property rect b: { sm.parent.contentWidth; sm.parent.contentHeight; sm.parent.width; return sm.parent.positionToRectangle(modelData[1]) }
                                visible: Math.abs(a.y - b.y) < 1 && Math.abs(b.x - a.x) > 1
                                x: Math.min(a.x, b.x)
                                y: a.y + a.height - 2
                                width: Math.abs(b.x - a.x)
                                height: 3
                                onWidthChanged: requestPaint()
                                onPaint: {
                                    var c = getContext("2d")
                                    c.reset()
                                    c.strokeStyle = "#e0201b"
                                    c.lineWidth = 1
                                    c.beginPath()
                                    c.moveTo(0, 2)
                                    for (var px = 0; px <= width; px += 2) c.lineTo(px, px % 4 === 0 ? 2.5 : 0.5)
                                    c.stroke()
                                }
                            }
                        }
                        MouseArea {
                            anchors.fill: parent
                            acceptedButtons: Qt.RightButton
                            onPressed: (mouse) => {
                                var m = sm.markAt(sm.parent.positionAt(mouse.x, mouse.y))
                                if (!m) { mouse.accepted = false; return }
                                spellMenu.show(sm, m, mapToItem(Overlay.overlay, mouse.x, mouse.y))
                            }
                        }
                    }

                    // A paragraph is edited in place too: its text, rewrapped at the
                    // paragraph's width, over the paragraph; the rest of the page
                    // shows the live preview (text moved down, flowed on).
                    Rectangle {
                        id: inPlacePara
                        readonly property var t: window.editTarget || ({ x: 0, y: 0, w: 0, h: 0 })
                        readonly property real k: editOverlay.height / (window.pageText.h || 792)
                        readonly property real x0: (editor.boxLeft >= 0 ? editor.boxLeft : t.x) + (editor.fmt.indent || 0) / (window.pageText.w || 612)
                        readonly property real x1: editor.boxRight >= 0 ? editor.boxRight : t.x + t.w
                        visible: editor.visible && editor.para && !!window.editTarget
                        // A paragraph of vertical writing is typed in the editor
                        // panel (in its slot) while the page shows its columns
                        // as they will be.
                        x: editor.vertical ? editor.x + editor.leftPadding + verticalSlot.x : editOverlay.x + x0 * editOverlay.width - 2
                        y: editor.vertical ? editor.y + editor.topPadding + verticalSlot.y : editOverlay.y + (editor.boxTop >= 0 ? editor.boxTop : t.y) * editOverlay.height - 2
                        width: editor.vertical ? verticalSlot.width : Math.max(40, (x1 - x0) * editOverlay.width) + 4
                        height: editor.vertical ? verticalSlot.height : Math.max(t.h * editOverlay.height, paraField.contentHeight + 2) + 4
                        z: editor.vertical ? 21 : 17
                        color: "white"
                        border.color: window.accent
                        border.width: 1
                        clip: true
                        TextArea {
                            id: paraField
                            textFormat: TextEdit.RichText
                            wrapMode: TextEdit.Wrap
                            padding: 1
                            background: null
                            font.family: editor.baseFamily
                            font.pixelSize: Math.max(4, editor.baseSize * inPlacePara.k)
                            selectionColor: Qt.rgba(window.accent.r, window.accent.g, window.accent.b, 0.35)
                            color: editor.baseColor
                            font.bold: editor.baseBold
                            font.italic: editor.baseItalic
                            horizontalAlignment: {
                                var al = editor.fmt.align || editor.item.align
                                return al === "right" ? Text.AlignRight : al === "center" ? Text.AlignHCenter : al === "justify" ? Text.AlignJustify : Text.AlignLeft
                            }
                            onTextChanged: if (!editor.rendering) editor.syncPlain()
                            SpellMarks {
                                id: paraSpell
                                plain: editor.plain
                                active: inPlacePara.visible
                            }
                            Keys.onEscapePressed: window.closeEditor(true)
                            Keys.onReturnPressed: (event) => {
                                if (event.modifiers & Qt.ControlModifier) editor.apply(-1); else event.accepted = false
                            }
                            Keys.onPressed: (event) => {
                                if (!(event.modifiers & Qt.ControlModifier)) return
                                var key = event.key === Qt.Key_B ? "bold" : event.key === Qt.Key_I ? "italic" : event.key === Qt.Key_U ? "underline" : ""
                                if (key) { editor.toggle(key); event.accepted = true }
                            }
                            anchors.fill: parent
                            anchors.margins: 1
                        }
                    }

                    // A line is edited in place: caret and selection on the page, the
                    // new text drawn at once, and the real rendering shown through
                    // as soon as it matches what is typed.
                    Rectangle {
                        id: inPlace
                        readonly property var t: window.editTarget || ({ x: 0, y: 0, w: 0, h: 0 })
                        readonly property real k: editOverlay.height / (window.pageText.h || 792)
                        readonly property bool rendered: conv.previewing && editor.renderedKey === editor.key()
                        visible: editor.visible && !editor.para && !!window.editTarget && !editor.vertical
                        // Right-to-left lines grow to the left from their right edge.
                        x: editor.item.rtl ? editOverlay.x + (t.x + t.w) * editOverlay.width + 2 - width : editOverlay.x + t.x * editOverlay.width - 2
                        y: editOverlay.y + t.y * editOverlay.height - 2
                        width: Math.max(t.w * editOverlay.width, inPlaceInput.contentWidth) + 6
                        height: Math.max(t.h * editOverlay.height, inPlaceInput.contentHeight) + 4
                        z: 19
                        color: rendered || editor.text() === editor.item.text && editor.styleJson() === "{}" ? "transparent" : "white"
                        border.color: window.accent
                        border.width: 1
                        TextInput {
                            id: inPlaceInput
                            anchors.fill: parent
                            anchors.leftMargin: 2
                            verticalAlignment: TextInput.AlignVCenter
                            horizontalAlignment: editor.item.rtl ? TextInput.AlignRight : TextInput.AlignLeft
                            selectByMouse: true
                            font.family: window.familyOf(editor.item.font) || (editor.item.serif ? "serif" : "sans-serif")
                            font.pixelSize: Math.max(4, sizeBox.value * inPlace.k)
                            font.bold: boldBtn.checked
                            font.italic: italicBtn.checked
                            font.underline: underlineBtn.checked
                            font.strikeout: strikeBtn.checked
                            font.letterSpacing: runSpacing.value / 100 * Math.max(4, sizeBox.value * inPlace.k)
                            font.capitalization: runFeatures.smallCaps ? Font.SmallCaps : Font.MixedCase
                            // Until the text changes the page shows it; then this draws it.
                            color: !inPlace.rendered && (editor.text() !== editor.item.text || editor.styleJson() !== "{}")
                                   ? (editor.pickedColor || editor.item.color || "#000000") : "transparent"
                            selectionColor: Qt.rgba(window.accent.r, window.accent.g, window.accent.b, 0.35)
                            selectedTextColor: color
                            onTextEdited: { lineField.text = text; editor.schedulePreview() }
                            SpellMarks {
                                plain: inPlaceInput.text
                                active: inPlace.visible
                                onReplaced: { lineField.text = inPlaceInput.text; inPlaceVField.text = inPlaceInput.text; editor.schedulePreview() }
                            }
                            onAccepted: editor.apply(-1)
                            Keys.onEscapePressed: window.closeEditor(true)
                            Keys.onTabPressed: editor.apply(window.editIndex + 1 < window.textItems.length ? window.editIndex + 1 : -1)
                            Keys.onBacktabPressed: editor.apply(window.editIndex > 0 ? window.editIndex - 1 : -1)
                            Keys.onPressed: (event) => {
                                if (!(event.modifiers & Qt.ControlModifier)) return
                                var b = event.key === Qt.Key_B ? boldBtn : event.key === Qt.Key_I ? italicBtn : event.key === Qt.Key_U ? underlineBtn : null
                                if (b) { b.checked = !b.checked; editor.schedulePreview(); event.accepted = true }
                            }
                        }
                    }
                    // A column of vertical writing is edited in place too: the
                        // letters stack down the column (one letter wide, wrapping
                        // after each), growing down from its top.
                    Rectangle {
                        id: inPlaceV
                        readonly property var t: window.editTarget || ({ x: 0, y: 0, w: 0, h: 0 })
                        readonly property real k: editOverlay.height / (window.pageText.h || 792)
                        readonly property real em: Math.max(4, sizeBox.value * k)
                        readonly property bool rendered: conv.previewing && editor.renderedKey === editor.key()
                        visible: editor.visible && !editor.para && !!window.editTarget && editor.vertical
                        width: Math.max(t.w * editOverlay.width, em * 1.25) + 6
                        x: editOverlay.x + (t.x + t.w / 2) * editOverlay.width - width / 2
                        y: editOverlay.y + t.y * editOverlay.height - 2
                        height: Math.max(t.h * editOverlay.height, inPlaceVField.contentHeight) + 4
                        z: 19
                        color: rendered || editor.text() === editor.item.text && editor.styleJson() === "{}" ? "transparent" : "white"
                        border.color: window.accent
                        border.width: 1
                        TextEdit {
                            id: inPlaceVField
                            anchors.fill: parent
                            anchors.margins: 2
                            wrapMode: TextEdit.WrapAnywhere
                            horizontalAlignment: TextEdit.AlignHCenter
                            selectByMouse: true
                            font.family: window.familyOf(editor.item.font) || "sans-serif"
                            font.pixelSize: inPlaceV.em
                            color: !inPlaceV.rendered && (editor.text() !== editor.item.text || editor.styleJson() !== "{}")
                                   ? (editor.pickedColor || editor.item.color || "#000000") : "transparent"
                            selectionColor: Qt.rgba(window.accent.r, window.accent.g, window.accent.b, 0.35)
                            selectedTextColor: color
                            onTextChanged: if (text !== lineField.text) { lineField.text = text; editor.schedulePreview() }
                            Keys.onReturnPressed: editor.apply(-1)
                            Keys.onEnterPressed: editor.apply(-1)
                            Keys.onEscapePressed: window.closeEditor(true)
                            Keys.onTabPressed: editor.apply(window.editIndex + 1 < window.textItems.length ? window.editIndex + 1 : -1)
                            Keys.onBacktabPressed: editor.apply(window.editIndex > 0 ? window.editIndex - 1 : -1)
                        }
                    }
                    Connections {
                        target: conv
                        // The page shown is the preview of what was asked last.
                        function onPreviewSourceChanged() { if (conv.previewing) editor.renderedKey = editor.pendingKey }
                        function onPreviewingChanged() { if (!conv.previewing) editor.renderedKey = "" }
                    }

                    // The box of the paragraph being edited: drag its sides to
                    // change the width it wraps in, its top bar to move it.
                    Item {
                        id: paraBox
                        visible: conv.editMode && window.paragraphMode && editor.visible && !!window.editTarget && !editor.vertical
                        z: 18
                        readonly property var t: window.editTarget || ({ x: 0, y: 0, w: 0, h: 0 })
                        x: editOverlay.x + (editor.boxLeft >= 0 ? editor.boxLeft : t.x) * editOverlay.width
                        y: editOverlay.y + (editor.boxTop >= 0 ? editor.boxTop : t.y) * editOverlay.height
                        width: ((editor.boxRight >= 0 ? editor.boxRight : t.x + t.w) - (editor.boxLeft >= 0 ? editor.boxLeft : t.x)) * editOverlay.width
                        // The paragraph editor on the page grows as the text does;
                        // the box and its handles follow it.
                        height: inPlacePara.visible ? inPlacePara.height - 4 : t.h * editOverlay.height
                        Rectangle {
                            anchors.fill: parent
                            visible: !inPlacePara.visible
                            color: "transparent"
                            border.color: window.accent
                            border.width: 1
                            opacity: 0.8
                        }
                        component Handle: Rectangle {
                            id: handle
                            // "left", "right" or "top".
                            property string side
                            width: side === "top" ? 28 : 8
                            height: side === "top" ? 8 : 22
                            radius: 2
                            color: window.accent
                            x: side === "left" ? -width / 2 : side === "right" ? paraBox.width - width / 2 : (paraBox.width - width) / 2
                            y: side === "top" ? -height - 2 : (paraBox.height - height) / 2
                            MouseArea {
                                anchors.fill: parent
                                anchors.margins: -4
                                cursorShape: handle.side === "top" ? Qt.SizeAllCursor : Qt.SizeHorCursor
                                property point start
                                property var from
                                onPressed: (m) => {
                                    var p = mapToItem(editOverlay, m.x, m.y)
                                    start = Qt.point(p.x, p.y)
                                    from = { l: paraBox.x - editOverlay.x, r: paraBox.x - editOverlay.x + paraBox.width, t: paraBox.y - editOverlay.y }
                                }
                                onPositionChanged: (m) => {
                                    if (!pressed) return
                                    var p = mapToItem(editOverlay, m.x, m.y)
                                    var dx = p.x - start.x, dy = p.y - start.y
                                    var W = editOverlay.width, H = editOverlay.height
                                    if (handle.side === "left")
                                        editor.boxLeft = Math.max(0, Math.min(from.r - 20, from.l + dx)) / W
                                    else if (handle.side === "right")
                                        editor.boxRight = Math.min(W, Math.max(from.l + 20, from.r + dx)) / W
                                    else {
                                        editor.boxLeft = Math.max(0, from.l + dx) / W
                                        editor.boxRight = Math.min(W, from.r + dx) / W
                                        editor.boxTop = Math.max(0, from.t + dy) / H
                                    }
                                }
                                onReleased: editor.schedulePreview()
                            }
                        }
                        Handle { side: "left" }
                        Handle { side: "right" }
                        Handle { side: "top" }
                    }

                    // Pictures: drag to move, drag the corner to resize, click for more.
                    Repeater {
                        model: conv.editMode && !window.paragraphMode && !window.redactMode && preview.status === Image.Ready ? window.images : []
                        delegate: Rectangle {
                            id: pic
                            required property var modelData
                            required property int index
                            property real dx: 0
                            property real dy: 0
                            property real dw: 0
                            property real dh: 0
                            x: editOverlay.x + modelData.x * editOverlay.width + dx
                            y: editOverlay.y + modelData.y * editOverlay.height + dy
                            width: Math.max(8, modelData.w * editOverlay.width + dw)
                            height: Math.max(8, modelData.h * editOverlay.height + dh)
                            z: 1
                            color: picArea.containsMouse ? Qt.rgba(0.15, 0.6, 0.3, 0.10) : "transparent"
                            border.color: "#27ae60"
                            border.width: picArea.containsMouse ? 2 : 1
                            function commit() {
                                if (dx === 0 && dy === 0 && dw === 0 && dh === 0) return
                                conv.placeImage(index, (x - editOverlay.x) / editOverlay.width, (y - editOverlay.y) / editOverlay.height,
                                                width / editOverlay.width, height / editOverlay.height)
                            }
                            MouseArea {
                                id: picArea
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.SizeAllCursor
                                enabled: !conv.editBusy
                                property point start
                                property bool moved: false
                                onPressed: (m) => { start = Qt.point(m.x, m.y); moved = false }
                                onPositionChanged: (m) => {
                                    if (!pressed) return
                                    var ddx = m.x - start.x, ddy = m.y - start.y
                                    if (!moved && Math.abs(ddx) + Math.abs(ddy) > 5) moved = true
                                    if (moved) { pic.dx += ddx; pic.dy += ddy }
                                }
                                onReleased: { if (moved) pic.commit() }
                                onClicked: { if (!moved) { imageMenu.index = pic.index; imageMenu.popup() } }
                            }
                            Rectangle {
                                width: 12
                                height: 12
                                anchors.right: parent.right
                                anchors.bottom: parent.bottom
                                color: "#27ae60"
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.SizeFDiagCursor
                                    property point start
                                    onPressed: (m) => start = Qt.point(m.x, m.y)
                                    onPositionChanged: (m) => {
                                        if (!pressed) return
                                        // Keep the proportions.
                                        var ratio = pic.height / Math.max(1, pic.width)
                                        var ddx = m.x - start.x
                                        pic.dw += ddx
                                        pic.dh += ddx * ratio
                                    }
                                    onReleased: pic.commit()
                                }
                            }
                            // Cropping: drag over the part to keep.
                            MouseArea {
                                id: cropArea
                                visible: window.cropIndex === pic.index
                                anchors.fill: parent
                                z: 5
                                cursorShape: Qt.CrossCursor
                                property point start
                                property rect keep: Qt.rect(0, 0, 0, 0)
                                onPressed: (m) => { start = Qt.point(m.x, m.y); keep = Qt.rect(m.x, m.y, 0, 0) }
                                onPositionChanged: (m) => {
                                    if (!pressed) return
                                    var x = Math.max(0, Math.min(width, m.x)), y = Math.max(0, Math.min(height, m.y))
                                    keep = Qt.rect(Math.min(start.x, x), Math.min(start.y, y), Math.abs(x - start.x), Math.abs(y - start.y))
                                }
                                onReleased: {
                                    var k = keep
                                    keep = Qt.rect(0, 0, 0, 0)
                                    window.cropIndex = -1
                                    if (k.width < 4 || k.height < 4) { conv.status = "Not cropped"; return }
                                    conv.changeImage(pic.index, JSON.stringify({ crop: [k.x / width, k.y / height, 1 - (k.x + k.width) / width, 1 - (k.y + k.height) / height] }))
                                }
                                Rectangle { anchors.fill: parent; color: Qt.rgba(0, 0, 0, 0.35) }
                                Rectangle {
                                    x: cropArea.keep.x; y: cropArea.keep.y
                                    width: cropArea.keep.width; height: cropArea.keep.height
                                    color: Qt.rgba(1, 1, 1, 0.35)
                                    border.color: "#27ae60"; border.width: 2
                                }
                            }
                        }
                    }
                    Menu {
                        id: imageMenu
                        property int index: -1
                        MenuItem { text: "Replace picture…"; onTriggered: replacePictureDialog.open() }
                        MenuItem { text: "Crop…"; onTriggered: { window.cropIndex = imageMenu.index; conv.status = "Drag over the part of the picture to keep — Esc cancels" } }
                        MenuItem { text: "Turn right"; onTriggered: conv.changeImage(imageMenu.index, JSON.stringify({ rotate: 1 })) }
                        MenuItem { text: "Turn left"; onTriggered: conv.changeImage(imageMenu.index, JSON.stringify({ rotate: -1 })) }
                        MenuItem { text: "Mirror left to right"; onTriggered: conv.changeImage(imageMenu.index, JSON.stringify({ flip: "h" })) }
                        MenuItem { text: "Mirror top to bottom"; onTriggered: conv.changeImage(imageMenu.index, JSON.stringify({ flip: "v" })) }
                        Menu {
                            title: "See-through"
                            Repeater {
                                model: [75, 50, 25]
                                delegate: MenuItem {
                                    required property int modelData
                                    text: modelData + " % opaque"
                                    onTriggered: conv.changeImage(imageMenu.index, JSON.stringify({ opacity: modelData / 100 }))
                                }
                            }
                        }
                        MenuSeparator {}
                        MenuItem { text: "Delete picture"; onTriggered: conv.deleteImage(imageMenu.index) }
                    }

                    // Links: a thin blue box, and a badge to change or remove the link.
                    Repeater {
                        model: conv.editMode && preview.status === Image.Ready ? window.links : []
                        delegate: Rectangle {
                            id: lnk
                            required property var modelData
                            x: editOverlay.x + modelData.x * editOverlay.width
                            y: editOverlay.y + modelData.y * editOverlay.height
                            width: modelData.w * editOverlay.width
                            height: modelData.h * editOverlay.height
                            z: 12
                            color: "transparent"
                            border.color: "#1565c0"
                            border.width: 1
                            Rectangle {
                                width: 16; height: 16; radius: 8
                                x: parent.width - 8; y: -8
                                color: badge.containsMouse ? "#0d47a1" : "#1565c0"
                                Text { anchors.centerIn: parent; text: "🔗"; font.pixelSize: 9; color: "white" }
                                MouseArea {
                                    id: badge
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: { linkDialog.annot = lnk.modelData.annot; linkDialog.box = null; linkDialog.current = lnk.modelData.kind === "page" ? lnk.modelData.label.replace("Page ", "") : lnk.modelData.label; linkDialog.open() }
                                }
                                ToolTip.text: lnk.modelData.label
                                ToolTip.visible: badge.containsMouse
                            }
                        }
                    }

                    // Shapes: in shape mode, click one to change it, drag to move it.
                    Repeater {
                        model: conv.editMode && window.shapeMode && preview.status === Image.Ready ? window.shapes : []
                        delegate: Rectangle {
                            id: shp
                            required property var modelData
                            required property int index
                            property real dx: 0
                            property real dy: 0
                            x: editOverlay.x + modelData.x * editOverlay.width - 2 + dx
                            y: editOverlay.y + modelData.y * editOverlay.height - 2 + dy
                            width: Math.max(6, modelData.w * editOverlay.width + 4)
                            height: Math.max(6, modelData.h * editOverlay.height + 4)
                            z: 14
                            color: shpArea.containsMouse || shapePopup.index === index && shapePopup.visible ? Qt.rgba(0.48, 0.19, 0.63, 0.12) : "transparent"
                            border.color: "#7b1fa2"
                            border.width: shpArea.containsMouse ? 2 : 0.5
                            MouseArea {
                                id: shpArea
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.SizeAllCursor
                                enabled: !conv.editBusy && window.drawShape === ""
                                property point start
                                property bool moved: false
                                onPressed: (m) => { start = Qt.point(m.x, m.y); moved = false }
                                onPositionChanged: (m) => {
                                    if (!pressed) return
                                    var ddx = m.x - start.x, ddy = m.y - start.y
                                    if (!moved && Math.abs(ddx) + Math.abs(ddy) > 5) moved = true
                                    if (moved) { shp.dx += ddx; shp.dy += ddy }
                                }
                                onReleased: {
                                    if (moved) conv.changeShape(shp.index, JSON.stringify({ dx: shp.dx / editOverlay.width, dy: shp.dy / editOverlay.height }))
                                }
                                onClicked: (m) => {
                                    if (moved) return
                                    shapePopup.index = shp.index
                                    shapePopup.shape = shp.modelData
                                    var p = shp.mapToItem(Overlay.overlay, m.x, m.y)
                                    shapePopup.x = p.x; shapePopup.y = p.y + 8
                                    shapePopup.open()
                                }
                            }
                        }
                    }
                    Popup {
                        id: shapePopup
                        parent: Overlay.overlay
                        property int index: -1
                        property var shape: ({})
                        padding: 10
                        function set(change) { conv.changeShape(index, JSON.stringify(change)); close() }
                        component SwatchRow: Row {
                            id: row
                            property string current: ""
                            signal picked(string c)
                            spacing: 4
                            Rectangle {
                                width: 18; height: 18; radius: 9
                                color: "white"; border.color: "#999999"; border.width: row.current === "" ? 3 : 1
                                Text { anchors.centerIn: parent; text: "∅"; color: "#c00000"; font.pixelSize: 11 }
                                MouseArea { anchors.fill: parent; onClicked: row.picked("none") }
                            }
                            Repeater {
                                model: window.swatches.concat(["#ffffff", "#ffd966"])
                                delegate: Rectangle {
                                    required property string modelData
                                    width: 18; height: 18; radius: 9
                                    color: modelData
                                    border.color: row.current === modelData ? window.accent : "#999999"
                                    border.width: row.current === modelData ? 3 : 1
                                    MouseArea { anchors.fill: parent; onClicked: row.picked(parent.modelData) }
                                }
                            }
                        }
                        ColumnLayout {
                            spacing: 6
                            Label { text: "Fill" }
                            SwatchRow { current: shapePopup.shape.fill || ""; onPicked: (c) => shapePopup.set({ fill: c }) }
                            Label { text: "Outline" }
                            SwatchRow { current: shapePopup.shape.stroke || ""; onPicked: (c) => shapePopup.set({ stroke: c }) }
                            RowLayout {
                                Label { text: "Width" }
                                SpinBox {
                                    id: shapeWidthBox
                                    from: 0; to: 40; editable: true
                                    value: Math.round(shapePopup.shape.width || 1)
                                    onValueModified: shapePopup.set({ width: value })
                                }
                                Label { text: "pt" }
                            }
                            Button { text: "Delete shape"; onClicked: shapePopup.set({ delete: true }) }
                        }
                    }

                    // Comments: notes as a small sheet, marked text as a faint box; click to open.
                    Repeater {
                        model: conv.editMode && preview.status === Image.Ready ? window.topComments : []
                        delegate: Rectangle {
                            id: cm
                            required property var modelData
                            readonly property bool note: modelData.kind === "Note"
                            readonly property int answers: window.comments.filter(function (r) { return r.replyTo === cm.modelData.annot }).length
                            x: editOverlay.x + modelData.x * editOverlay.width
                            y: editOverlay.y + modelData.y * editOverlay.height
                            width: Math.max(6, modelData.w * editOverlay.width)
                            height: Math.max(6, modelData.h * editOverlay.height)
                            z: 13
                            color: "transparent"
                            border.color: cmArea.containsMouse ? "#ef6c00" : (note ? "transparent" : Qt.alpha("#ef6c00", 0.5))
                            border.width: 1
                            MouseArea {
                                id: cmArea
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                acceptedButtons: cm.note ? Qt.LeftButton : Qt.NoButton
                                onClicked: commentPopup.show(cm.modelData)
                            }
                            // Marked text keeps its lines clickable; the badge opens the comment.
                            Rectangle {
                                visible: !cm.note
                                width: 16; height: 16; radius: 8
                                x: parent.width - 8; y: -8
                                color: cmBadge.containsMouse ? "#e65100" : "#ef6c00"
                                Text { anchors.centerIn: parent; text: cm.answers > 0 ? String(cm.answers) : "✎"; font.pixelSize: 9; color: "white" }
                                MouseArea { id: cmBadge; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: commentPopup.show(cm.modelData) }
                            }
                            ToolTip.text: (cm.modelData.author || "Unknown") + ": " + (cm.modelData.text || window.kindName(cm.modelData.kind))
                            ToolTip.visible: cmArea.containsMouse || cmBadge.containsMouse
                            ToolTip.delay: 300
                        }
                    }

                    // Placing a note: click where it goes.
                    MouseArea {
                        visible: conv.editMode && window.noteMode && preview.status === Image.Ready
                        x: editOverlay.x
                        y: editOverlay.y
                        width: editOverlay.width
                        height: editOverlay.height
                        z: 16
                        cursorShape: Qt.CrossCursor
                        enabled: !conv.editBusy
                        onClicked: (m) => {
                            window.noteMode = false
                            noteDialog.px = m.x / width
                            noteDialog.py = m.y / height
                            noteDialog.open()
                        }
                    }

                    // Drawing a new shape: drag where it goes (a line from where the drag starts).
                    MouseArea {
                        id: drawArea
                        visible: conv.editMode && window.drawShape !== "" && preview.status === Image.Ready
                        x: editOverlay.x
                        y: editOverlay.y
                        width: editOverlay.width
                        height: editOverlay.height
                        z: 16
                        cursorShape: Qt.CrossCursor
                        enabled: !conv.editBusy
                        property point start
                        property point end
                        onPressed: (m) => { start = Qt.point(m.x, m.y); end = start }
                        onPositionChanged: (m) => { if (pressed) end = Qt.point(m.x, m.y) }
                        onReleased: {
                            var lines = window.drawShape === "line" || window.drawShape === "arrow"
                            var w = end.x - start.x, h = end.y - start.y
                            if (Math.abs(w) + Math.abs(h) > 6) {
                                var st = { stroke: window.shapeStroke, width: window.shapeWidth }
                                if (window.shapeFill && !lines) st.fill = window.shapeFill
                                if (lines)
                                    conv.insertShape(window.drawShape, start.x / width, start.y / height, w / width, h / height, JSON.stringify(st))
                                else
                                    conv.insertShape(window.drawShape, Math.min(start.x, end.x) / width, Math.min(start.y, end.y) / height, Math.abs(w) / width, Math.abs(h) / height, JSON.stringify(st))
                            }
                            start = end = Qt.point(0, 0)
                            window.drawShape = ""
                        }
                        Rectangle {
                            visible: drawArea.pressed
                            x: Math.min(drawArea.start.x, drawArea.end.x)
                            y: Math.min(drawArea.start.y, drawArea.end.y)
                            width: Math.abs(drawArea.end.x - drawArea.start.x)
                            height: Math.abs(drawArea.end.y - drawArea.start.y)
                            radius: window.drawShape === "ellipse" ? Math.min(width, height) / 2 : 0
                            color: window.shapeFill ? Qt.alpha(window.shapeFill, 0.4) : "transparent"
                            border.color: window.shapeStroke
                            border.width: 1.5
                        }
                    }

                    // Redaction: drag a box over what must go.
                    MouseArea {
                        id: redactArea
                        visible: conv.editMode && window.redactMode && preview.status === Image.Ready
                        x: editOverlay.x
                        y: editOverlay.y
                        width: editOverlay.width
                        height: editOverlay.height
                        z: 15
                        cursorShape: Qt.CrossCursor
                        enabled: !conv.editBusy
                        property point start
                        property rect box: Qt.rect(0, 0, 0, 0)
                        onPressed: (m) => { start = Qt.point(m.x, m.y); box = Qt.rect(m.x, m.y, 0, 0) }
                        onPositionChanged: (m) => {
                            if (pressed)
                                box = Qt.rect(Math.min(start.x, m.x), Math.min(start.y, m.y), Math.abs(m.x - start.x), Math.abs(m.y - start.y))
                        }
                        onReleased: {
                            if (box.width > 3 && box.height > 3)
                                conv.redactArea(box.x / width, box.y / height, box.width / width, box.height / height)
                            box = Qt.rect(0, 0, 0, 0)
                        }
                        Rectangle {
                            x: redactArea.box.x
                            y: redactArea.box.y
                            width: redactArea.box.width
                            height: redactArea.box.height
                            color: Qt.rgba(0, 0, 0, 0.55)
                            border.color: "#c0392b"
                            border.width: 2
                        }
                    }

                    // A new form field: drag its box (a click gives a check box or
                    // radio button its usual size), then name it.
                    MouseArea {
                        id: fieldArea
                        visible: conv.editMode && window.drawField !== "" && preview.status === Image.Ready
                        x: editOverlay.x
                        y: editOverlay.y
                        width: editOverlay.width
                        height: editOverlay.height
                        z: 16
                        cursorShape: Qt.CrossCursor
                        enabled: !conv.editBusy
                        property point start
                        property rect box: Qt.rect(0, 0, 0, 0)
                        onPressed: (m) => { start = Qt.point(m.x, m.y); box = Qt.rect(m.x, m.y, 0, 0) }
                        onPositionChanged: (m) => {
                            if (pressed)
                                box = Qt.rect(Math.min(start.x, m.x), Math.min(start.y, m.y), Math.abs(m.x - start.x), Math.abs(m.y - start.y))
                        }
                        onReleased: {
                            var b = box
                            var small = window.drawField === "check" || window.drawField === "radio"
                            if (small && (b.width < 6 || b.height < 6)) {
                                var side = Math.max(10, width * 0.022)
                                b = Qt.rect(start.x - side / 2, start.y - side / 2, side, side)
                            }
                            box = Qt.rect(0, 0, 0, 0)
                            if (b.width < 6 || b.height < 6)
                                return
                            fieldPopup.kind = window.drawField
                            fieldPopup.box = [b.x / width, b.y / height, b.width / width, b.height / height]
                            fieldPopup.x = Math.min(editOverlay.x + b.x, editOverlay.width - fieldPopup.width)
                            fieldPopup.y = editOverlay.y + b.y + b.height + 6
                            fieldPopup.open()
                        }
                        Rectangle {
                            x: fieldArea.box.x
                            y: fieldArea.box.y
                            width: fieldArea.box.width
                            height: fieldArea.box.height
                            color: Qt.rgba(0.27, 0.45, 0.75, 0.12)
                            border.color: "#4a73b5"
                            border.width: 1.5
                        }
                    }

                    // The on-page editor, next to the text being changed.
                    Pane {
                        id: editor
                        visible: conv.editMode && window.editTarget !== null && window.editTarget !== undefined
                        z: 20
                        padding: 10
                        property var item: ({})
                        property bool sizeTouched: false
                        property string pickedColor: ""
                        // The paragraph's box as dragged (fractions of the page; -1: unchanged).
                        property real boxLeft: -1
                        property real boxRight: -1
                        property real boxTop: -1
                        readonly property bool para: window.paragraphMode
                        // Vertical writing: a column, or a paragraph of columns.
                        readonly property bool vertical: {
                            var t = window.editTarget
                            if (!t) return false
                            if (!para) return !!t.vertical
                            var first = t.items && t.items.length > 0 ? window.textItems[t.items[0]] : null
                            return !!(first && first.vertical)
                        }
                        readonly property real tx: editOverlay.x + (window.editTarget ? window.editTarget.x * editOverlay.width : 0)
                        readonly property real ty: editOverlay.y + (window.editTarget ? window.editTarget.y * editOverlay.height : 0)
                        readonly property real th: !window.editTarget ? 0 : para && !vertical ? Math.max(window.editTarget.h * editOverlay.height, inPlacePara.height) : window.editTarget.h * editOverlay.height
                        width: Math.min(stage.width - 8, Math.max(editorColumn.implicitWidth + 2 * padding, para ? 480 : 420, (window.editTarget ? window.editTarget.w * editOverlay.width : 0) + 40))
                        x: Math.max(4, Math.min(tx - 10, stage.width - width - 4))
                        // Above the text when there is room, else below it.
                        y: ty - height - 8 >= 0 ? ty - height - 8 : Math.max(4, Math.min(stage.height - height - 4, ty + th + 8))
                        background: Rectangle { color: window.palette.window; border.color: window.accent; border.width: 1.5; radius: 6 }

                        // Rich paragraph editing: the plain text and a style per character
                        // (bold, italic, underline, strike, color, size, family, script,
                        // spacing in em, scale), shown as rich text.
                        property string plain: ""
                        property var charStyles: []
                        // The edit (text and look) asked for as a preview, and the one shown.
                        property string pendingKey: ""
                        property string renderedKey: ""
                        function key() { return text() + "\u0001" + (para ? paraExtra() : styleJson()) }
                        property bool rendering: false
                        property bool baseBold: false
                        property bool baseItalic: false
                        property real baseSize: 11
                        property string baseFamily: ""
                        property string baseColor: "#000000"
                        // Paragraph formatting from the panel (align, lineSpacing,
                        // indent, firstIndent, spaceBefore, spaceAfter, list).
                        property var fmt: ({})

                        function load(t) {
                            item = t
                            sizeTouched = false
                            pickedColor = ""
                            boxLeft = -1
                            boxRight = -1
                            boxTop = -1
                            lineField.text = t.text
                            if (!para) conv.checkGlyphs(window.editIndex, t.text)
                            boldBtn.checked = t.bold === true
                            italicBtn.checked = t.italic === true
                            underlineBtn.checked = false
                            strikeBtn.checked = false
                            superBtn.checked = false
                            subBtn.checked = false
                            runFamily.currentIndex = 0
                            runSpacing.value = 0
                            runScale.value = 100
                            runFeatures.features = ""
                            runFeatures.smallCaps = false
                            sizeBox.value = Math.round(t.size || 11)
                            if (para) {
                                var first = t.items && t.items.length > 0 ? window.textItems[t.items[0]] : null
                                baseBold = !!(first && first.bold)
                                baseItalic = !!(first && first.italic)
                                baseSize = first ? first.size : 11
                                baseFamily = first ? (window.familyOf(first.font) || (first.serif ? "serif" : "sans-serif")) : "sans-serif"
                                baseColor = first && first.color ? first.color : "#000000"
                                paraSize.value = Math.round(first ? first.size : 11)
                                plain = t.text
                                var cs = []
                                for (var i = 0; i < plain.length; i++) cs.push({})
                                charStyles = cs
                                fmt = {}
                                resetFormatPanel()
                                rerender()
                                paraField.forceActiveFocus()
                                paraField.cursorPosition = paraField.length
                            } else {
                                inPlaceInput.text = t.text
                                inPlaceVField.text = t.text
                                pendingKey = ""
                                renderedKey = ""
                                if (inPlace.visible) {
                                    inPlaceInput.forceActiveFocus()
                                    inPlaceInput.selectAll()
                                } else if (inPlaceV.visible) {
                                    inPlaceVField.forceActiveFocus()
                                    inPlaceVField.selectAll()
                                } else {
                                    lineField.forceActiveFocus()
                                    lineField.selectAll()
                                }
                            }
                        }
                        function text() { return para ? plain : lineField.text }
                        function styleJson() {
                            var st = {}
                            if (boldBtn.checked !== (item.bold === true)) st.bold = boldBtn.checked
                            if (italicBtn.checked !== (item.italic === true)) st.italic = italicBtn.checked
                            if (underlineBtn.checked) st.underline = true
                            if (strikeBtn.checked) st.strike = true
                            if (superBtn.checked) st.script = "super"
                            if (subBtn.checked) st.script = "sub"
                            if (runFamily.currentIndex > 0) st.family = runFamily.currentText
                            if (runSpacing.value !== 0) st.spacing = runSpacing.value / 100
                            if (runScale.value !== 100) st.scale = runScale.value / 100
                            if (runFeatures.features) st.features = runFeatures.features
                            if (runFeatures.smallCaps) st.smallCaps = true
                            if (sizeTouched) st.size = sizeBox.value
                            if (pickedColor.length > 0) st.color = pickedColor
                            return JSON.stringify(st)
                        }

                        // --- Rich paragraph text ---
                        function styleOf(i) { return charStyles[i] || {} }
                        function htmlOf() {
                            var h = "", i = 0
                            while (i < plain.length) {
                                var k = JSON.stringify(styleOf(i)), j = i + 1
                                while (j < plain.length && JSON.stringify(styleOf(j)) === k) j++
                                var st = styleOf(i), css = [], deco = []
                                if (st.bold !== undefined) css.push("font-weight:" + (st.bold ? 700 : 400))
                                if (st.italic !== undefined) css.push("font-style:" + (st.italic ? "italic" : "normal"))
                                if (st.underline) deco.push("underline")
                                if (st.strike) deco.push("line-through")
                                if (deco.length) css.push("text-decoration:" + deco.join(" "))
                                if (st.color) css.push("color:" + st.color)
                                if (st.size) css.push("font-size:" + Math.max(4, st.size * inPlacePara.k).toFixed(1) + "px")
                                if (st.family) css.push("font-family:'" + st.family.replace(/'/g, "") + "'")
                                if (st.script) css.push("vertical-align:" + st.script)
                                if (st.spacing) css.push("letter-spacing:" + Math.round(st.spacing * 100) + "%")
                                if (st.smallCaps) css.push("font-variant:small-caps")
                                var seg = window.esc(plain.substring(i, j)).replace(/\n/g, "<br>")
                                h += css.length ? "<span style=\"" + css.join(";") + "\">" + seg + "</span>" : seg
                                i = j
                            }
                            return h
                        }
                        function rerender() {
                            var a = paraField.selectionStart, b = paraField.selectionEnd, c = paraField.cursorPosition
                            rendering = true
                            paraField.text = htmlOf()
                            rendering = false
                            if (a !== b) paraField.select(a, b); else paraField.cursorPosition = Math.min(c, paraField.length)
                        }
                        // After typing: carry the styles along the text that stayed.
                        function syncPlain() {
                            var now = paraField.getText(0, paraField.length).replace(/\u2029/g, "\n").replace(/\u00a0/g, " ")
                            if (now === plain) return
                            var p = 0
                            while (p < now.length && p < plain.length && now[p] === plain[p]) p++
                            var e = 0
                            while (e < now.length - p && e < plain.length - p && now[now.length - 1 - e] === plain[plain.length - 1 - e]) e++
                            var added = now.length - p - e
                            // New text takes the style of the text before it.
                            var inherit = p > 0 ? styleOf(p - 1) : styleOf(p)
                            var cs = charStyles.slice(0, p)
                            for (var k = 0; k < added; k++) cs.push(inherit)
                            charStyles = cs.concat(charStyles.slice(plain.length - e))
                            plain = now
                            schedulePreview()
                        }
                        // The selection, or the whole paragraph.
                        function range() {
                            var a = paraField.selectionStart, b = paraField.selectionEnd
                            return a === b ? [0, plain.length] : [a, b]
                        }
                        function setStyle(key, value, at) {
                            var r = at || range(), cs = charStyles.slice()
                            for (var i = r[0]; i < r[1]; i++) {
                                var o = Object.assign({}, cs[i] || {})
                                if (value === undefined || value === null) delete o[key]; else o[key] = value
                                cs[i] = o
                            }
                            charStyles = cs
                            rerender()
                            schedulePreview()
                        }
                        function current(key, i) {
                            var v = styleOf(i)[key]
                            if (v !== undefined) return v
                            return key === "bold" ? baseBold : key === "italic" ? baseItalic : undefined
                        }
                        function toggle(key) {
                            var r = range(), all = r[1] > r[0]
                            for (var i = r[0]; i < r[1]; i++) if (!current(key, i)) { all = false; break }
                            setStyle(key, !all)
                        }
                        function toggleScript(which) {
                            var r = range(), all = r[1] > r[0]
                            for (var i = r[0]; i < r[1]; i++) if (styleOf(i).script !== which) { all = false; break }
                            setStyle("script", all ? undefined : which)
                        }
                        function setSpanColor(c) { setStyle("color", c) }
                        // Styled ranges for the edit (runs of equal style).
                        function spans() {
                            var out = [], i = 0
                            while (i < plain.length) {
                                var k = JSON.stringify(styleOf(i)), j = i + 1
                                while (j < plain.length && JSON.stringify(styleOf(j)) === k) j++
                                if (k !== "{}") out.push(Object.assign({ start: i, end: j }, styleOf(i)))
                                i = j
                            }
                            return out
                        }
                        function setFmt(key, value) {
                            var f = Object.assign({}, fmt)
                            if (value === undefined || value === null) delete f[key]; else f[key] = value
                            fmt = f
                            schedulePreview()
                        }
                        function resetFormatPanel() {
                            for (var i = 0; i < alignRow.children.length; i++)
                                if (alignRow.children[i].checkable) alignRow.children[i].checked = alignRow.children[i].value === (item.align || "left")
                            lineSpacingBox.currentIndex = 0
                            indentBox.value = 0
                            firstIndentBox.value = 0
                            beforeBox.value = 0
                            afterBox.value = 0
                            listBox.currentIndex = 0
                        }

                        // Paragraph formatting and styled ranges, as JSON.
                        function paraExtra() {
                            var f = {}
                            for (var k in fmt) if (k !== "indent") f[k] = fmt[k]
                            if (boxLeft >= 0) f.left = boxLeft
                            if (boxRight >= 0) f.right = boxRight
                            if (boxTop >= 0) f.top = boxTop
                            if (fmt.indent !== undefined && window.pageText.w > 0)
                                f.left = (boxLeft >= 0 ? boxLeft : item.x) + fmt.indent / window.pageText.w
                            var sp = spans()
                            return JSON.stringify(sp.length > 0 ? { format: f, spans: sp } : { format: f })
                        }
                        function changed() {
                            if (para) return text() !== item.text || paraExtra() !== JSON.stringify({ format: {} })
                            return text() !== item.text || styleJson() !== "{}"
                        }
                        function schedulePreview() {
                            if (visible && !para) glyphTimer.restart()
                            if (visible && changed()) previewTimer.restart()
                        }
                        function apply(next) {
                            previewTimer.stop()
                            if (!changed()) {
                                if (next >= 0) window.openEditor(next); else window.closeEditor(true)
                                return
                            }
                            window.nextAfterEdit = next
                            if (para)
                                conv.editParagraph(window.editIndex, editor.plain, fitBox.checked, pushBox.checked, flowBox.checked, editor.paraExtra())
                            else
                                conv.editRun(window.editIndex, lineField.text, fitBox.checked, styleJson())
                            if (next < 0) window.editIndex = -1
                        }
                        Timer {
                            id: glyphTimer
                            interval: 400
                            onTriggered: if (editor.visible && !editor.para) conv.checkGlyphs(window.editIndex, lineField.text)
                        }
                        Timer {
                            id: previewTimer
                            interval: 700
                            onTriggered: {
                                if (!editor.visible) return
                                editor.pendingKey = editor.key()
                                if (editor.para)
                                    conv.previewParagraph(window.editIndex, editor.plain, fitBox.checked, pushBox.checked, flowBox.checked, editor.paraExtra())
                                else
                                    conv.previewRun(window.editIndex, lineField.text, fitBox.checked, editor.styleJson())
                            }
                        }

                        ColumnLayout {
                            id: editorColumn
                            anchors.fill: parent
                            spacing: 6
                            RowLayout {
                                Label {
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    color: window.subtle
                                    font.pointSize: 9
                                    text: editor.para
                                          ? (editor.item.role ? editor.item.role + " · " : "") + (editor.vertical
                                              ? "Vertical paragraph · " + (editor.item.lines || 1) + " columns, right to left"
                                              : "Paragraph · " + (editor.item.lines || 1) + " lines · " + (editor.item.align || ""))
                                          : (editor.item.font || "") + " · " + (editor.item.size || 0) + " pt" + (editor.vertical ? " · vertical" : "")
                                            + (editor.item.scan ? " · recognised in the scan" : editor.item.outlined ? " · recognised from outlines" : "")
                                }
                                Label {
                                    visible: conv.previewing
                                    text: "Preview"
                                    color: "white"
                                    font.pointSize: 8
                                    padding: 2
                                    leftPadding: 6
                                    rightPadding: 6
                                    background: Rectangle { color: window.accent; radius: 3 }
                                }
                            }
                            TextField {
                                id: lineField
                                // Typed on the page when it can be, else here.
                                visible: !editor.para && !inPlace.visible && !inPlaceV.visible
                                Layout.fillWidth: true
                                Layout.preferredWidth: 380
                                font.bold: boldBtn.checked
                                font.italic: italicBtn.checked
                                font.underline: underlineBtn.checked
                                font.strikeout: strikeBtn.checked
                                horizontalAlignment: editor.item.rtl ? Text.AlignRight : Text.AlignLeft
                                onTextEdited: { inPlaceInput.text = text; inPlaceVField.text = text; editor.schedulePreview() }
                                onAccepted: editor.apply(-1)
                                Keys.onEscapePressed: window.closeEditor(true)
                                Keys.onTabPressed: editor.apply(window.editIndex + 1 < window.textItems.length ? window.editIndex + 1 : -1)
                                Keys.onBacktabPressed: editor.apply(window.editIndex > 0 ? window.editIndex - 1 : -1)
                                Keys.onPressed: (event) => {
                                    if (!(event.modifiers & Qt.ControlModifier)) return
                                    var b = event.key === Qt.Key_B ? boldBtn : event.key === Qt.Key_I ? italicBtn : event.key === Qt.Key_U ? underlineBtn : null
                                    if (b) { b.checked = !b.checked; editor.schedulePreview(); event.accepted = true }
                                }
                            }
                            Label {
                                visible: !editor.para && conv.glyphHint.length > 0
                                Layout.fillWidth: true
                                wrapMode: Text.WordWrap
                                font.pointSize: 8
                                color: "#d35400"
                                text: "⚠ " + conv.glyphHint
                            }
                            // Character formatting of a line.
                            Flow {
                                Layout.fillWidth: true
                                Layout.preferredWidth: 380
                                spacing: 4
                                visible: !editor.para
                                ToolButton { id: boldBtn; enabled: !editor.vertical; text: "B"; font.bold: true; checkable: true; onToggled: editor.schedulePreview(); ToolTip.text: "Bold (Ctrl+B)"; ToolTip.visible: hovered }
                                ToolButton { id: italicBtn; enabled: !editor.vertical; text: "I"; font.italic: true; checkable: true; onToggled: editor.schedulePreview(); ToolTip.text: "Italic (Ctrl+I)"; ToolTip.visible: hovered }
                                ToolButton { id: underlineBtn; enabled: !editor.vertical; text: "U"; font.underline: true; checkable: true; onToggled: editor.schedulePreview(); ToolTip.text: "Underline (Ctrl+U)"; ToolTip.visible: hovered }
                                ToolButton { id: strikeBtn; enabled: !editor.vertical; text: "S"; font.strikeout: true; checkable: true; onToggled: editor.schedulePreview(); ToolTip.text: "Strike through"; ToolTip.visible: hovered }
                                ToolButton { id: superBtn; enabled: !editor.vertical; text: "x²"; checkable: true; onToggled: { if (checked) subBtn.checked = false; editor.schedulePreview() } ToolTip.text: "Superscript"; ToolTip.visible: hovered }
                                ToolButton { id: subBtn; enabled: !editor.vertical; text: "x₂"; checkable: true; onToggled: { if (checked) superBtn.checked = false; editor.schedulePreview() } ToolTip.text: "Subscript"; ToolTip.visible: hovered }
                                SpinBox {
                                    id: sizeBox
                                    from: 4
                                    to: 144
                                    editable: true
                                    implicitWidth: 90
                                    onValueModified: { editor.sizeTouched = true; editor.schedulePreview() }
                                    ToolTip.text: "Size in points"; ToolTip.visible: hovered
                                }
                                ComboBox {
                                    id: runFamily
                                    // Vertical text keeps its font; only its size and colour change.
                                    enabled: !editor.vertical
                                    implicitWidth: 150
                                    model: ["Same font"].concat(Qt.fontFamilies())
                                    onActivated: editor.schedulePreview()
                                    ToolTip.text: "Font family (an installed font)"; ToolTip.visible: hovered
                                }
                                SpinBox {
                                    id: runSpacing
                                    enabled: !editor.vertical
                                    from: -20
                                    to: 100
                                    editable: true
                                    implicitWidth: 120
                                    textFromValue: (v) => "Spacing " + v
                                    valueFromText: (t) => { var m = String(t).match(/-?\d+/); return m ? Number(m[0]) : 0 }
                                    onValueModified: editor.schedulePreview()
                                    ToolTip.text: "Letter spacing, hundredths of an em"; ToolTip.visible: hovered
                                }
                                SpinBox {
                                    id: runScale
                                    enabled: !editor.vertical
                                    from: 50
                                    to: 200
                                    value: 100
                                    stepSize: 5
                                    editable: true
                                    implicitWidth: 120
                                    textFromValue: (v) => "Width " + v + "%"
                                    valueFromText: (t) => { var m = String(t).match(/\d+/); return m ? Number(m[0]) : 100 }
                                    onValueModified: editor.schedulePreview()
                                    ToolTip.text: "Width of the letters, %"; ToolTip.visible: hovered
                                }
                                Repeater {
                                    model: window.swatches
                                    delegate: Rectangle {
                                        required property string modelData
                                        width: 18
                                        height: 18
                                        y: 11
                                        radius: 9
                                        color: modelData
                                        border.width: editor.pickedColor === modelData ? 3 : 1
                                        border.color: editor.pickedColor === modelData ? window.accent : "#999999"
                                        MouseArea {
                                            anchors.fill: parent
                                            onClicked: { editor.pickedColor = editor.pickedColor === parent.modelData ? "" : parent.modelData; editor.schedulePreview() }
                                        }
                                    }
                                }
                                ToolButton { text: "…"; onClicked: { colorDialog.target = "run"; colorDialog.open() } ToolTip.text: "Other colour"; ToolTip.visible: hovered }
                                FeaturesButton { id: runFeatures; enabled: !editor.vertical; onEdited: editor.schedulePreview() }
                            }
                            // Where the text of a vertical paragraph is typed (the
                            // paragraph editor is placed over this).
                            Item {
                                id: verticalSlot
                                visible: editor.para && editor.vertical
                                Layout.fillWidth: true
                                Layout.preferredWidth: 520
                                Layout.preferredHeight: visible ? Math.max(48, paraField.contentHeight + 8) : 0
                            }
                            // Character formatting of the selection (or the whole paragraph).
                            Flow {
                                Layout.fillWidth: true
                                Layout.preferredWidth: 520
                                spacing: 4
                                visible: editor.para && !editor.vertical
                                ToolButton { text: "B"; font.bold: true; onClicked: editor.toggle("bold"); ToolTip.text: "Bold (Ctrl+B) — the selection, or the whole paragraph"; ToolTip.visible: hovered }
                                ToolButton { text: "I"; font.italic: true; onClicked: editor.toggle("italic"); ToolTip.text: "Italic (Ctrl+I)"; ToolTip.visible: hovered }
                                ToolButton { text: "U"; font.underline: true; onClicked: editor.toggle("underline"); ToolTip.text: "Underline (Ctrl+U)"; ToolTip.visible: hovered }
                                ToolButton { text: "S"; font.strikeout: true; onClicked: editor.toggle("strike"); ToolTip.text: "Strike through"; ToolTip.visible: hovered }
                                ToolButton { text: "x²"; onClicked: editor.toggleScript("super"); ToolTip.text: "Superscript"; ToolTip.visible: hovered }
                                ToolButton { text: "x₂"; onClicked: editor.toggleScript("sub"); ToolTip.text: "Subscript"; ToolTip.visible: hovered }
                                SpinBox {
                                    id: paraSize
                                    from: 4
                                    to: 144
                                    editable: true
                                    implicitWidth: 90
                                    onValueModified: editor.setStyle("size", value)
                                    ToolTip.text: "Size in points of the selection"; ToolTip.visible: hovered
                                }
                                ComboBox {
                                    id: paraFamily
                                    implicitWidth: 150
                                    model: ["Same font"].concat(Qt.fontFamilies())
                                    onActivated: (i) => editor.setStyle("family", i > 0 ? currentText : undefined)
                                    ToolTip.text: "Font family of the selection"; ToolTip.visible: hovered
                                }
                                Repeater {
                                    model: window.swatches
                                    delegate: Rectangle {
                                        required property string modelData
                                        width: 18
                                        height: 18
                                        y: 11
                                        radius: 9
                                        color: modelData
                                        border.width: 1
                                        border.color: "#999999"
                                        MouseArea { anchors.fill: parent; onClicked: editor.setStyle("color", parent.modelData) }
                                    }
                                }
                                ToolButton { text: "…"; onClicked: { colorDialog.target = "span"; colorDialog.open() } ToolTip.text: "Other colour"; ToolTip.visible: hovered }
                                FeaturesButton {
                                    property var span: [0, 0]
                                    onOpening: {
                                        span = editor.range()
                                        var st = editor.styleOf(span[0])
                                        features = st.features || ""
                                        smallCaps = !!st.smallCaps
                                    }
                                    onEdited: {
                                        editor.setStyle("features", features || undefined, span)
                                        editor.setStyle("smallCaps", smallCaps || undefined, span)
                                    }
                                }
                                ToolButton { text: "⌫"; onClicked: { var r = editor.range(); var cs = editor.charStyles.slice(); for (var i = r[0]; i < r[1]; i++) cs[i] = {}; editor.charStyles = cs; editor.rerender(); editor.schedulePreview() } ToolTip.text: "Clear the formatting of the selection"; ToolTip.visible: hovered }
                            }
                            // Paragraph formatting.
                            Flow {
                                id: alignRow
                                Layout.fillWidth: true
                                Layout.preferredWidth: 520
                                spacing: 4
                                visible: editor.para && !editor.vertical
                                ButtonGroup { id: alignButtons }
                                component AlignButton: ToolButton {
                                    property string value
                                    checkable: true
                                    ButtonGroup.group: alignButtons
                                    onClicked: editor.setFmt("align", value === (editor.item.align || "left") ? undefined : value)
                                    ToolTip.visible: hovered
                                }
                                AlignButton { value: "left"; text: "⇤"; ToolTip.text: "Align left" }
                                AlignButton { value: "center"; text: "↔"; ToolTip.text: "Centre" }
                                AlignButton { value: "right"; text: "⇥"; ToolTip.text: "Align right" }
                                AlignButton { value: "justify"; text: "☰"; ToolTip.text: "Justify" }
                                ComboBox {
                                    id: lineSpacingBox
                                    implicitWidth: 110
                                    model: ["Line spacing", "1.0", "1.15", "1.5", "2.0"]
                                    onActivated: (i) => editor.setFmt("lineSpacing", i > 0 ? Number(currentText) * 1.2 : undefined)
                                    ToolTip.text: "Distance between lines (1.0 = single)"; ToolTip.visible: hovered
                                }
                                ComboBox {
                                    id: listBox
                                    implicitWidth: 90
                                    model: ["No list", "•", "–", "1.", "a)"]
                                    onActivated: (i) => editor.setFmt("list", i > 0 ? currentText : undefined)
                                    ToolTip.text: "List marker before the paragraph"; ToolTip.visible: hovered
                                }
                                component PtBox: SpinBox {
                                    property string key
                                    property string tip
                                    property string label
                                    from: -200
                                    to: 400
                                    editable: true
                                    implicitWidth: 120
                                    textFromValue: (v) => label + " " + v + " pt"
                                    valueFromText: (t) => { var m = String(t).match(/-?\d+/); return m ? Number(m[0]) : 0 }
                                    onValueModified: editor.setFmt(key, value !== 0 ? value : undefined)
                                    ToolTip.text: tip + " (points)"
                                    ToolTip.visible: hovered
                                }
                                PtBox { id: indentBox; key: "indent"; label: "Indent"; tip: "Left indent"; from: 0 }
                                PtBox { id: firstIndentBox; key: "firstIndent"; label: "First"; tip: "First-line indent (negative: hanging)" }
                                PtBox { id: beforeBox; key: "spaceBefore"; label: "Before"; tip: "Space before"; from: 0 }
                                PtBox { id: afterBox; key: "spaceAfter"; label: "After"; tip: "Space after"; from: 0 }
                            }
                            RowLayout {
                                CheckBox {
                                    id: fitBox
                                    text: editor.vertical ? (editor.para ? "Keep within its columns" : "Keep within the column's length") : editor.para ? "Make smaller to fit" : "Keep within the width"
                                    checked: !editor.para
                                    onToggled: editor.schedulePreview()
                                }
                                CheckBox {
                                    id: pushBox
                                    visible: editor.para && !editor.vertical
                                    text: "Move the text below with it"
                                    checked: true
                                    ToolTip.visible: hovered
                                    ToolTip.delay: 600
                                    ToolTip.text: "Text below in the column moves down when the paragraph gets longer and up when it gets shorter"
                                    onToggled: editor.schedulePreview()
                                }
                                CheckBox {
                                    id: flowBox
                                    visible: editor.para && !editor.vertical
                                    text: "Flow on to the next column and page"
                                    checked: false
                                    ToolTip.visible: hovered
                                    ToolTip.delay: 600
                                    ToolTip.text: "What no longer fits moves to the next column or page (a page is added at the end if needed); pictures, tables and framed text stay where they are and the text goes around them"
                                    onToggled: editor.schedulePreview()
                                }
                                Item { Layout.fillWidth: true }
                                Button {
                                    text: "Delete"
                                    visible: !editor.para
                                    onClicked: { var i = window.editIndex; window.closeEditor(false); conv.deleteItems(JSON.stringify([i])) }
                                }
                                Button { text: "Cancel"; onClicked: window.closeEditor(true) }
                                Button { text: "Apply"; highlighted: true; enabled: !conv.editBusy; onClicked: editor.apply(-1) }
                            }
                            Label {
                                Layout.fillWidth: true
                                wrapMode: Text.WordWrap
                                font.pointSize: 8
                                color: window.subtle
                                text: editor.para && editor.vertical ? "Ctrl+Enter applies · Esc cancels · the text is set down the paragraph's columns, right to left; a new line starts a column · its size and colour change in Lines"
                                    : editor.para ? "Ctrl+Enter applies · Esc cancels · Ctrl+B/I/U format the selection · the paragraph wraps over as many lines as it needs"
                                    : inPlaceV.visible ? "Type down the column · Enter applies · Tab applies and edits the next column · Esc cancels"
                                    : inPlace.visible ? "Type on the page · Enter applies · Tab applies and edits the next line · Esc cancels"
                                                  : "Enter applies · Tab applies and edits the next line · Esc cancels"
                            }
                        }
                    }

                    BusyIndicator {
                        anchors.right: parent.right
                        anchors.top: parent.top
                        anchors.margins: 8
                        running: conv.editBusy || conv.ocrBusy
                        visible: running
                    }

                    Column {
                        anchors.centerIn: parent
                        spacing: 12
                        visible: window.queue.length === 0
                        Label {
                            anchors.horizontalCenter: parent.horizontalCenter
                            text: "📄"
                            font.pixelSize: 64
                        }
                        Label {
                            anchors.horizontalCenter: parent.horizontalCenter
                            text: "Drop PDF files here"
                            font.pixelSize: 18
                        }
                        Button {
                            anchors.horizontalCenter: parent.horizontalCenter
                            text: "Browse…"
                            onClicked: openDialog.open()
                        }
                    }

                    BusyIndicator {
                        anchors.centerIn: parent
                        running: conv.pageCount > 0 && preview.status !== Image.Ready
                        visible: running
                    }

                    // Drag & drop of PDF files.
                    DropArea {
                        anchors.fill: parent
                        keys: ["text/uri-list"]
                        onEntered: (drag) => dropHighlight.visible = true
                        onExited: dropHighlight.visible = false
                        onDropped: (drop) => {
                            dropHighlight.visible = false
                            if (drop.hasUrls && drop.urls.length > 0)
                                conv.addUrls(drop.urls)
                        }
                    }
                    Rectangle {
                        id: dropHighlight
                        anchors.fill: parent
                        visible: false
                        color: "transparent"
                        border.color: window.accent
                        border.width: 3
                        radius: 6
                    }
                }

                // Editing tools (wrapping onto more rows when narrow).
                Flow {
                    Layout.fillWidth: true
                    visible: conv.editMode && conv.pageCount > 0
                    spacing: 6
                    ButtonGroup { id: unitGroup }
                    Button {
                        text: "Lines"
                        checkable: true
                        checked: !window.paragraphMode
                        ButtonGroup.group: unitGroup
                        onClicked: { window.closeEditor(true); window.selection = []; window.paragraphMode = false }
                    }
                    Button {
                        text: "Paragraphs"
                        checkable: true
                        checked: window.paragraphMode
                        ButtonGroup.group: unitGroup
                        onClicked: { window.closeEditor(true); window.selection = []; window.paragraphMode = true }
                    }
                    Label {
                        width: Math.min(implicitWidth, 320)
                        height: 32
                        verticalAlignment: Text.AlignVCenter
                        elide: Text.ElideRight
                        color: window.subtle
                        text: window.selection.length > 0 ? window.selection.length + " selected"
                              : conv.editCount > 0 ? conv.editCount + (conv.editCount === 1 ? " change" : " changes") + " — converting uses the edited PDF"
                              : "Click text to change it, empty space to add text"
                    }
                    Button {
                        text: conv.ocrBusy ? "Recognising…" : window.pageText.scanned ? "Recognise scanned text" : "Recognise outlined text"
                        visible: ((window.pageText.outlined || 0) > 0 || window.pageText.scanned === true) && !window.pageText.recognised
                        enabled: !conv.ocrBusy
                        onClicked: conv.recognizeOutlined()
                        ToolTip.text: window.pageText.scanned ? "This page is a scan. Recognise its text (OCR) to edit it: changed words are rewritten in the picture."
                                                              : "Letters on this page are drawn as shapes. Recognise them (OCR) to edit them."
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Redact area"
                        checkable: true
                        checked: window.redactMode
                        onToggled: { window.closeEditor(true); window.redactMode = checked }
                        ToolTip.text: "Drag a box over text or pictures to remove them permanently (shown in black)"
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Shapes"
                        checkable: true
                        checked: window.shapeMode
                        onToggled: { window.closeEditor(true); window.shapeMode = checked }
                        ToolTip.text: "Show the lines, boxes and drawings of the page: click one to change its colours or width or delete it, drag it to move it"
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Draw ▾"
                        enabled: !conv.editBusy && !conv.busy
                        onClicked: drawMenu.popup()
                        Menu {
                            id: drawMenu
                            Repeater {
                                model: [["rectangle", "Rectangle"], ["ellipse", "Ellipse"], ["line", "Line"], ["arrow", "Arrow"]]
                                delegate: MenuItem {
                                    required property var modelData
                                    text: modelData[1]
                                    onTriggered: { window.closeEditor(true); window.drawShape = modelData[0]; conv.status = "Drag on the page to draw the " + modelData[1].toLowerCase() + " — Esc cancels" }
                                }
                            }
                            Menu {
                                title: "Form field"
                                Repeater {
                                    model: window.fieldKinds
                                    delegate: MenuItem {
                                        required property var modelData
                                        text: modelData[1]
                                        onTriggered: {
                                            window.closeEditor(true)
                                            window.drawField = modelData[0]
                                            conv.status = (modelData[0] === "check" || modelData[0] === "radio" ? "Click or drag" : "Drag") + " on the page where the " + modelData[1].toLowerCase() + " goes — Esc cancels"
                                        }
                                    }
                                }
                            }
                            MenuSeparator {}
                            Menu {
                                title: "Fill"
                                Repeater {
                                    model: [["", "None"], ["#ffd966", "Yellow"], ["#dbe9f6", "Light blue"], ["#1f4e79", "Blue"], ["#c00000", "Red"], ["#2e7d32", "Green"], ["#000000", "Black"]]
                                    delegate: MenuItem { required property var modelData; text: (window.shapeFill === modelData[0] ? "✓ " : "    ") + modelData[1]; onTriggered: window.shapeFill = modelData[0] }
                                }
                            }
                            Menu {
                                title: "Outline"
                                Repeater {
                                    model: [["#1f4e79", "Blue"], ["#000000", "Black"], ["#c00000", "Red"], ["#2e7d32", "Green"], ["#808080", "Grey"]]
                                    delegate: MenuItem { required property var modelData; text: (window.shapeStroke === modelData[0] ? "✓ " : "    ") + modelData[1]; onTriggered: window.shapeStroke = modelData[0] }
                                }
                            }
                            Menu {
                                title: "Width"
                                Repeater {
                                    model: [0.75, 1.5, 3, 6]
                                    delegate: MenuItem { required property real modelData; text: (window.shapeWidth === modelData ? "✓ " : "    ") + modelData + " pt"; onTriggered: window.shapeWidth = modelData }
                                }
                            }
                        }
                    }
                    Button {
                        text: "Add picture…"
                        enabled: !conv.editBusy && !conv.busy
                        onClicked: pictureDialog.open()
                    }
                    Button {
                        id: stylesButton
                        text: window.painting ? "Painting look… (Esc)" : "Look ▾"
                        highlighted: window.painting
                        enabled: conv.editMode && !conv.editBusy
                        onClicked: window.painting ? (window.painting = false) : stylesMenu.popup(stylesButton, 0, stylesButton.height)
                        ToolTip.text: "Copy the look of text to other text, select text that looks alike, and keep looks as named styles"
                        ToolTip.visible: hovered
                        Menu {
                            id: stylesMenu
                            readonly property int target: window.editIndex >= 0 ? window.editIndex : window.selection.length > 0 ? window.selection[0] : -1
                            MenuItem {
                                text: "Copy look and paint (Ctrl+Shift+C)"
                                enabled: stylesMenu.target >= 0
                                onTriggered: window.copyLook()
                            }
                            MenuItem {
                                text: "Paste look on the selection (Ctrl+Shift+V)"
                                enabled: !!window.copiedLook && window.selection.length > 0
                                onTriggered: window.applyLook(window.copiedLook, window.selection)
                            }
                            MenuItem {
                                text: "Select text that looks like this"
                                enabled: stylesMenu.target >= 0
                                onTriggered: window.selectSimilar()
                            }
                            MenuSeparator {}
                            MenuItem {
                                text: window.copiedLook ? "Save “" + window.copiedLook.label + "” as a style…" : "Save the copied look as a style…"
                                enabled: !!window.copiedLook
                                onTriggered: { styleNameField.text = ""; styleNameDialog.open() }
                            }
                            Instantiator {
                                model: window.savedStyles
                                delegate: MenuItem {
                                    text: "Apply " + modelData.name + "  (" + modelData.label + ")"
                                    enabled: window.selection.length > 0 || window.editIndex >= 0
                                    onTriggered: window.applyLook(modelData, window.selection.length > 0 ? window.selection : [window.editIndex])
                                }
                                onObjectAdded: (index, object) => stylesMenu.insertItem(5 + index, object)
                                onObjectRemoved: (index, object) => stylesMenu.removeItem(object)
                            }
                            Menu {
                                id: deleteStyleMenu
                                title: "Delete a style"
                                enabled: window.savedStyles.length > 0
                                Instantiator {
                                    model: window.savedStyles
                                    delegate: MenuItem { text: modelData.name; onTriggered: window.deleteStyle(modelData.name) }
                                    onObjectAdded: (index, object) => deleteStyleMenu.insertItem(index, object)
                                    onObjectRemoved: (index, object) => deleteStyleMenu.removeItem(object)
                                }
                            }
                        }
                    }
                    Button {
                        text: "Link…"
                        visible: window.selection.length > 0 || window.editIndex >= 0
                        enabled: !conv.editBusy
                        onClicked: {
                            var b = window.selectionBox()
                            if (!b) return
                            window.closeEditor(true)
                            linkDialog.annot = -1
                            linkDialog.box = b
                            linkDialog.current = ""
                            linkDialog.open()
                        }
                        ToolTip.text: "Make the selected text a link to a page or a web or e-mail address"
                        ToolTip.visible: hovered
                    }
                    Button {
                        id: commentButton
                        text: window.noteMode ? "Click for the note (Esc)" : "Comment ▾"
                        highlighted: window.noteMode
                        enabled: conv.editMode && !conv.editBusy && !conv.busy
                        onClicked: window.noteMode ? (window.noteMode = false) : commentMenu.popup(commentButton, 0, commentButton.height)
                        ToolTip.text: "Notes, highlights and other review comments"
                        ToolTip.visible: hovered
                        Menu {
                            id: commentMenu
                            readonly property bool hasText: window.selection.length > 0 || window.editIndex >= 0
                            MenuItem { text: "Add a note"; onTriggered: { window.noteMode = true; conv.status = "Click where the note goes — Esc cancels" } }
                            MenuSeparator {}
                            MenuItem { text: "Highlight the selection"; enabled: commentMenu.hasText; onTriggered: window.markSelection("highlight") }
                            MenuItem { text: "Underline the selection"; enabled: commentMenu.hasText; onTriggered: window.markSelection("underline") }
                            MenuItem { text: "Strike out the selection"; enabled: commentMenu.hasText; onTriggered: window.markSelection("strikeout") }
                            MenuItem { text: "Squiggle under the selection"; enabled: commentMenu.hasText; onTriggered: window.markSelection("squiggly") }
                            MenuSeparator {}
                            MenuItem { text: "Comments on this page (" + window.topComments.length + ")…"; onTriggered: commentsDialog.open() }
                            MenuItem { text: "Save a summary of all comments…"; onTriggered: commentExportDialog.open() }
                            MenuItem { text: "Your name: " + (conv.commentAuthor || "not set") + "…"; onTriggered: authorDialog.open() }
                        }
                    }
                    Button {
                        text: "Flow into a box…"
                        visible: window.paragraphMode && (window.selection.length === 1 || window.editIndex >= 0)
                        enabled: !conv.editBusy
                        onClicked: {
                            var i = window.editIndex >= 0 ? window.editIndex : window.selection[0]
                            window.closeEditor(true)
                            window.selection = []
                            window.startLinking(i)
                        }
                        ToolTip.text: "Let the paragraph go on in a box you draw next, on this page or another: what does not fit its own place flows there"
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Join paragraphs"
                        visible: window.paragraphMode && window.selection.length > 1
                        enabled: !conv.editBusy
                        onClicked: { conv.joinItems(JSON.stringify(window.selection), true); window.selection = [] }
                        ToolTip.text: "Make one paragraph of the selected ones, rewrapped together"
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Make a paragraph"
                        visible: !window.paragraphMode && window.selection.length > 1
                        enabled: !conv.editBusy
                        onClicked: { conv.joinItems(JSON.stringify(window.selection), false); window.selection = [] }
                        ToolTip.text: "Rewrap the selected lines as a paragraph of their own: splits them off the paragraph they are in, or joins lines the app took for separate paragraphs"
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Delete selected"
                        visible: window.selection.length > 0 && !window.paragraphMode
                        enabled: !conv.editBusy
                        onClicked: { conv.deleteItems(JSON.stringify(window.selection)); window.selection = [] }
                    }
                    Button {
                        text: "Find and replace…"
                        enabled: !conv.busy
                        onClicked: findDialog.open()
                    }
                    Button {
                        text: "Undo"
                        enabled: conv.editCount > 0 && !conv.editBusy && !conv.busy
                        onClicked: { window.closeEditor(false); conv.undoEdit() }
                    }
                    Button {
                        text: "Redo"
                        enabled: conv.redoCount > 0 && !conv.editBusy && !conv.busy
                        onClicked: { window.closeEditor(false); conv.redoEdit() }
                    }
                    Button {
                        id: historyButton
                        text: "History"
                        enabled: (conv.editCount > 0 || conv.redoCount > 0) && !conv.editBusy && !conv.busy
                        onClicked: historyPopup.open()
                        ToolTip.text: "Every edit of this file: go back to any of them"
                        ToolTip.visible: hovered
                    }
                    Button {
                        text: "Save PDF…"
                        enabled: conv.editCount > 0 && !conv.editBusy
                        onClicked: savePdfDialog.open()
                    }
                    CheckBox {
                        text: "Autosave"
                        checked: conv.autoSave
                        onToggled: { conv.autoSave = checked; conv.saveSettings() }
                        ToolTip.text: "After each edit, write the PDF again where it was last saved"
                        ToolTip.visible: hovered
                    }
                }
                Shortcut {
                    sequences: [StandardKey.Undo]
                    enabled: conv.editMode && window.editIndex < 0 && conv.editCount > 0
                    onActivated: conv.undoEdit()
                }
                Shortcut {
                    sequences: [StandardKey.Redo]
                    enabled: conv.editMode && window.editIndex < 0 && conv.redoCount > 0
                    onActivated: conv.redoEdit()
                }
                Shortcut {
                    sequences: [StandardKey.Copy]
                    enabled: conv.editMode && window.editIndex < 0 && window.selection.length > 0 && !window.paragraphMode
                    onActivated: window.copySelection(false)
                }
                Shortcut {
                    sequences: [StandardKey.Cut]
                    enabled: conv.editMode && window.editIndex < 0 && window.selection.length > 0 && !window.paragraphMode && !conv.editBusy
                    onActivated: window.copySelection(true)
                }
                Shortcut {
                    sequences: [StandardKey.Paste]
                    enabled: conv.editMode && window.editIndex < 0 && !conv.editBusy && !insertDialog.visible
                    onActivated: window.paste()
                }
                Shortcut {
                    sequences: [StandardKey.SelectAll]
                    enabled: conv.editMode && window.editIndex < 0 && !window.paragraphMode
                    onActivated: { var a = []; for (var i = 0; i < window.textItems.length; i++) if (!window.textItems[i].outlined) a.push(i); window.selection = a }
                }
                Shortcut {
                    sequences: [StandardKey.Find]
                    enabled: conv.editMode && conv.pageCount > 0
                    onActivated: findDialog.open()
                }
                Shortcut {
                    sequence: "Esc"
                    enabled: conv.editMode && window.editIndex < 0 && (window.selection.length > 0 || window.painting || window.linking || window.drawShape !== "" || window.drawField !== "" || window.cropIndex >= 0 || window.noteMode)
                    onActivated: {
                        window.selection = []; window.painting = false
                        window.drawShape = ""; window.drawField = ""; window.cropIndex = -1; window.noteMode = false
                        if (window.linking) { window.linking = false; window.linkPara = -1; conv.status = "No box linked" }
                    }
                }
                // Arrow keys move the selected lines by a point (Shift: ten).
                Shortcut {
                    sequence: "Left"
                    enabled: window.canNudge
                    onActivated: window.nudge(-1 / (window.pageText.w || 612), 0 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Shift+Left"
                    enabled: window.canNudge
                    onActivated: window.nudge(-10 / (window.pageText.w || 612), 0 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Right"
                    enabled: window.canNudge
                    onActivated: window.nudge(1 / (window.pageText.w || 612), 0 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Shift+Right"
                    enabled: window.canNudge
                    onActivated: window.nudge(10 / (window.pageText.w || 612), 0 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Up"
                    enabled: window.canNudge
                    onActivated: window.nudge(0 / (window.pageText.w || 612), -1 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Shift+Up"
                    enabled: window.canNudge
                    onActivated: window.nudge(0 / (window.pageText.w || 612), -10 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Down"
                    enabled: window.canNudge
                    onActivated: window.nudge(0 / (window.pageText.w || 612), 1 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequence: "Shift+Down"
                    enabled: window.canNudge
                    onActivated: window.nudge(0 / (window.pageText.w || 612), 10 / (window.pageText.h || 792))
                }
                Shortcut {
                    sequences: [StandardKey.Delete]
                    enabled: conv.editMode && window.editIndex < 0 && window.selection.length > 0 && !window.paragraphMode
                    onActivated: { conv.deleteItems(JSON.stringify(window.selection)); window.selection = [] }
                }

                // What editing keeps or breaks in this document.
                Label {
                    readonly property var st: JSON.parse(conv.docStatus)
                    readonly property bool signed: (st.signatures || []).length > 0
                    Layout.fillWidth: true
                    visible: conv.editMode && conv.pageCount > 0 && (signed || !!st.pdfa || st.tagged === true)
                    wrapMode: Text.WordWrap
                    font.pointSize: 9
                    color: signed ? "#c0392b" : window.subtle
                    text: {
                        var parts = []
                        if (signed) parts.push("⚠ Signed (" + st.signatures.join(", ") + "): the signatures will not cover your edits")
                        if (st.pdfa) parts.push(st.pdfa + ": edits keep the file conformant")
                        if (st.tagged) parts.push("Tagged PDF: edited text keeps its place in the structure")
                        return parts.join(" · ")
                    }
                }

                // Legend of the overlay.
                Flow {
                    Layout.fillWidth: true
                    spacing: 10
                    visible: conv.showStructure && !conv.editMode && conv.pageCount > 0
                    Repeater {
                        model: window.kindNames
                        delegate: Row {
                            required property var modelData
                            spacing: 4
                            Rectangle {
                                width: 12
                                height: 12
                                anchors.verticalCenter: parent.verticalCenter
                                color: "transparent"
                                border.width: 2
                                border.color: window.kindColors[modelData[0]]
                            }
                            Label {
                                text: modelData[1]
                                font.pointSize: 9
                                color: window.subtle
                            }
                        }
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    CheckBox {
                        text: "Show detected structure"
                        checked: conv.showStructure
                        enabled: conv.pageCount > 0 && !conv.editMode
                        onToggled: conv.setStructureVisible(checked)
                    }
                    CheckBox {
                        text: "Edit text"
                        checked: conv.editMode
                        enabled: conv.pageCount > 0
                        onToggled: conv.enableEditing(checked)
                    }
                    Item { Layout.fillWidth: true }
                    RowLayout {
                        enabled: conv.pageCount > 0
                        spacing: 6
                        Button {
                            text: "◀"
                            enabled: conv.previewPage > 1
                            onClicked: conv.showPage(conv.previewPage - 1)
                        }
                        SpinBox {
                            from: 1
                            to: Math.max(1, conv.pageCount)
                            value: conv.previewPage
                            editable: true
                            onValueModified: conv.showPage(value)
                        }
                        Label { text: "of " + conv.pageCount }
                        Button {
                            text: "▶"
                            enabled: conv.previewPage < conv.pageCount
                            onClicked: conv.showPage(conv.previewPage + 1)
                        }
                        Button {
                            id: pageMenuButton
                            text: "Page ▾"
                            enabled: !conv.editBusy && !conv.busy
                            onClicked: pageMenu.open()
                            Menu {
                                id: pageMenu
                                y: -implicitHeight
                                MenuItem { text: "Turn left"; onTriggered: conv.pageOp("rotate-left") }
                                MenuItem { text: "Turn right"; onTriggered: conv.pageOp("rotate-right") }
                                MenuSeparator {}
                                MenuItem { text: "Move earlier"; enabled: conv.previewPage > 1; onTriggered: conv.pageOp("move-earlier") }
                                MenuItem { text: "Move later"; enabled: conv.previewPage < conv.pageCount; onTriggered: conv.pageOp("move-later") }
                                MenuSeparator {}
                                MenuItem { text: "Insert blank page after"; onTriggered: conv.pageOp("insert-blank") }
                                MenuItem { text: "Insert PDF after…"; onTriggered: insertPdfDialog.open() }
                                MenuItem { text: "Delete page"; enabled: conv.pageCount > 1; onTriggered: conv.pageOp("delete") }
                                MenuSeparator {}
                                MenuItem { text: "Headers, footers and watermark…"; onTriggered: marksDialog.open() }
                                MenuSeparator {}
                                MenuItem { text: "Save pages as PDF…"; onTriggered: extractDialog.open() }
                                MenuItem { text: "Split into files…"; onTriggered: splitDialog.open() }
                            }
                        }
                        // The document as a whole: accessibility, signatures, comparing.
                        Button {
                            id: documentButton
                            text: conv.compareBusy ? "Comparing…" : "Document ▾"
                            enabled: !conv.busy
                            onClicked: documentMenu.open()
                            ToolTip.text: "Accessibility, digital signatures, and what changed against another PDF or the file as it was opened"
                            ToolTip.visible: hovered
                            Menu {
                                id: documentMenu
                                y: -implicitHeight
                                MenuItem { text: "Accessibility…"; onTriggered: accessPanel.visible ? accessPanel.close() : accessPanel.open() }
                                MenuItem { text: "Signatures…"; onTriggered: signPanel.visible ? signPanel.close() : signPanel.open() }
                                MenuItem { text: "Make smaller…"; enabled: !conv.editBusy; onTriggered: shrinkDialog.open() }
                                MenuSeparator {}
                                MenuItem { text: "Compare with the file as opened"; enabled: !conv.compareBusy && (conv.editCount > 0 || conv.redoCount > 0); onTriggered: conv.compareWithOriginal() }
                                MenuItem { text: "Compare with another PDF…"; enabled: !conv.compareBusy; onTriggered: compareFileDialog.open() }
                                MenuItem { text: "Show the changes"; enabled: window.comparing; onTriggered: comparePanel.open() }
                                MenuItem { text: "Clear the comparison"; enabled: window.comparing; onTriggered: conv.clearComparison() }
                            }
                        }
                    }
                    Item { Layout.fillWidth: true }
                }
            }
        }

        // ------------------------------------------------------------ options
        ScrollView {
            id: optionsView
            SplitView.preferredWidth: 420
            SplitView.minimumWidth: 340
            contentWidth: availableWidth
            background: Rectangle { color: window.palette.window }

            ColumnLayout {
                width: optionsView.availableWidth
                spacing: 12

                Item { Layout.preferredHeight: 4 }

                GroupBox {
                    title: window.queue.length > 1 ? "Files (" + window.queue.length + ")" : "Files"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    ColumnLayout {
                        anchors.fill: parent
                        spacing: 6

                        ListView {
                            id: queueView
                            Layout.fillWidth: true
                            Layout.preferredHeight: Math.min(Math.max(contentHeight, 36), 210)
                            clip: true
                            model: window.queue
                            ScrollBar.vertical: ScrollBar {}
                            delegate: ItemDelegate {
                                id: row
                                required property var modelData
                                required property int index
                                width: ListView.view.width
                                highlighted: index === conv.selected
                                onClicked: conv.selectItem(index)
                                ToolTip.visible: hovered && modelData.message.length > 0
                                ToolTip.text: modelData.message
                                ToolTip.delay: 500
                                contentItem: ColumnLayout {
                                    spacing: 2
                                    RowLayout {
                                        spacing: 6
                                        Label {
                                            text: row.modelData.name
                                            elide: Text.ElideMiddle
                                            Layout.fillWidth: true
                                        }
                                        Label {
                                            visible: row.modelData.edits > 0
                                            text: "✎ " + row.modelData.edits
                                            color: row.highlighted ? row.palette.highlightedText : window.accent
                                            font.pointSize: 9
                                        }
                                        Label {
                                            text: window.statusText(row.modelData.status)
                                            color: row.highlighted ? row.palette.highlightedText : window.statusColor(row.modelData.status)
                                            font.pointSize: 9
                                        }
                                        ToolButton {
                                            text: "✕"
                                            enabled: row.modelData.status !== "converting"
                                            implicitWidth: 26
                                            implicitHeight: 22
                                            onClicked: {
                                                var i = row.index
                                                if (row.modelData.edits > 0)
                                                    window.confirmDiscard("Removing " + row.modelData.name + " from the list discards its edits.", function() { conv.removeItem(i) })
                                                else
                                                    conv.removeItem(i)
                                            }
                                        }
                                    }
                                    ProgressBar {
                                        Layout.fillWidth: true
                                        visible: row.modelData.status === "converting"
                                        value: row.modelData.progress
                                    }
                                }
                            }
                        }
                        Label {
                            visible: window.queue.length === 0
                            text: "No files yet — open or drop PDFs; several files are converted one after the other."
                            wrapMode: Text.WordWrap
                            color: window.subtle
                            font.pointSize: 9
                            Layout.fillWidth: true
                        }
                        RowLayout {
                            Button {
                                text: "Add files…"
                                enabled: !conv.busy
                                onClicked: openDialog.open()
                            }
                            Button {
                                text: "Join files…"
                                visible: window.queue.length > 1
                                enabled: !conv.busy && !conv.editBusy
                                onClicked: mergeDialog.open()
                                ToolTip.text: "Join all listed files (with their edits) into one PDF"
                                ToolTip.visible: hovered
                            }
                            Button {
                                text: "Clear list"
                                enabled: window.queue.length > 0 && !conv.busy
                                onClicked: {
                                    var edited = window.queue.filter(function(q) { return q.edits > 0 }).length
                                    if (edited > 0)
                                        window.confirmDiscard("Clearing the list discards the edits of " + edited + (edited === 1 ? " file." : " files."), function() { conv.clearQueue() })
                                    else
                                        conv.clearQueue()
                                }
                            }
                            Button {
                                text: window.activeJobs > 0 ? "Jobs (" + window.activeJobs + ")…" : "Jobs…"
                                highlighted: conv.watching
                                onClicked: jobsPopup.open()
                                ToolTip.text: conv.watching ? "Watching " + conv.watchFolder : "Past conversions, and watching a folder for new PDFs"
                                ToolTip.visible: hovered
                            }
                            Button {
                                readonly property int count: window.recoverable.length
                                visible: count > 0
                                text: "Unsaved edits (" + count + ")…"
                                onClicked: recoverDialog.open()
                                ToolTip.text: "Files edited in earlier runs whose edits were not saved as PDFs"
                                ToolTip.visible: hovered
                            }
                        }
                    }
                }

                GroupBox {
                    title: "Output"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    enabled: !conv.busy
                    GridLayout {
                        anchors.fill: parent
                        columns: 3
                        columnSpacing: 8
                        Label { text: "Format" }
                        ComboBox {
                            id: formatBox
                            Layout.fillWidth: true
                            Layout.columnSpan: 2
                            model: window.formats.map(function(f) { return f.label })
                            currentIndex: conv.outputFormat
                            onActivated: (index) => conv.setFormat(index)
                            ToolTip.text: [
                                "Editable Word document, with the PDF's fonts",
                                "For LibreOffice and other office programs: styles, lists, tables, pictures, notes and equations",
                                "One web page with its pictures inside; equations as MathML",
                                "Plain text with markup; pictures go in a folder beside it",
                                "An e-book with a chapter at each top heading and a table of contents",
                                "Each table found in the PDF on a sheet of its own, numbers as numbers"
                            ][conv.outputFormat] || ""
                            ToolTip.visible: hovered
                        }
                        Label { text: "Document" }
                        TextField {
                            Layout.fillWidth: true
                            placeholderText: "document." + window.format.ext
                            text: conv.outputPath
                            enabled: conv.selected >= 0
                            onEditingFinished: conv.setOutputText(text)
                            selectByMouse: true
                        }
                        Button {
                            text: "Save as…"
                            enabled: conv.selected >= 0
                            onClicked: saveDialog.open()
                        }
                        Label { text: "Folder" }
                        TextField {
                            Layout.fillWidth: true
                            readOnly: true
                            text: conv.outputFolder
                            placeholderText: "next to each PDF"
                        }
                        RowLayout {
                            spacing: 2
                            Button {
                                text: "Choose…"
                                onClicked: folderDialog.open()
                            }
                            ToolButton {
                                text: "✕"
                                visible: conv.outputFolder.length > 0
                                onClicked: conv.setOutputFolderUrl("")
                            }
                        }
                    }
                }

                GroupBox {
                    title: "Layout"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    enabled: !conv.busy
                    ColumnLayout {
                        anchors.fill: parent
                        ComboBox {
                            Layout.fillWidth: true
                            enabled: conv.outputFormat === 0
                            model: ["Flowing text, page by page", "Continuous text (reflow)", "Exact positions (frames)"]
                            currentIndex: conv.layoutMode
                            onActivated: (index) => conv.layoutMode = index
                        }
                        Label {
                            Layout.fillWidth: true
                            wrapMode: Text.WordWrap
                            color: window.subtle
                            font.pointSize: 9
                            text: conv.outputFormat > 0 ? (conv.outputFormat === 5
                                ? "The workbook holds only the tables: each on a sheet, its header row bold and kept in view, numbers as numbers."
                                : "This format is flowing text: headings, lists, tables, pictures, notes and equations keep their structure; the layout choice applies to Word documents.") : [
                                "Paragraphs, columns, lists, tables and equations are rebuilt with the original fonts, indents and spacing; every PDF page stays a page. Best for editing.",
                                "One flowing document: page breaks are dropped, text columns become Word columns, and paragraphs and tables split across pages are joined. Best for reusing the text.",
                                "Every text block is placed in a frame at its exact position on the page. Best visual fidelity, harder to edit."
                            ][conv.layoutMode] || ""
                        }
                    }
                }

                GroupBox {
                    title: "Content"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    enabled: !conv.busy
                    ColumnLayout {
                        anchors.fill: parent
                        spacing: 0
                        CheckBox {
                            text: "Images"
                            checked: conv.extractImages
                            onToggled: conv.extractImages = checked
                        }
                        CheckBox {
                            text: "Charts and diagrams"
                            checked: conv.vectorFigures
                            enabled: conv.extractImages
                            onToggled: conv.vectorFigures = checked
                        }
                        CheckBox {
                            text: "Simple charts as editable shapes"
                            checked: conv.vectorShapes
                            enabled: conv.extractImages && conv.vectorFigures
                            onToggled: conv.vectorShapes = checked
                            leftPadding: 28
                        }
                        CheckBox {
                            text: "Detect tables"
                            checked: conv.detectTables
                            onToggled: conv.detectTables = checked
                        }
                        CheckBox {
                            text: "Embed the PDF's fonts (when their licence allows)"
                            enabled: conv.outputFormat === 0  // Word documents only
                            checked: conv.embedFonts
                            onToggled: conv.embedFonts = checked
                            ToolTip.visible: hovered
                            ToolTip.delay: 600
                            ToolTip.text: "Copies the fonts the PDF carries into the Word file, so it looks the same on computers that lack them. TrueType fonts go in as they are; Type 1 and CFF fonts (as LaTeX and many printers use) are rebuilt as TrueType first."
                        }
                        CheckBox {
                            text: "Keep text widths when fonts are substituted"
                            enabled: conv.outputFormat === 0  // Word documents only
                            checked: conv.keepWidths
                            onToggled: conv.keepWidths = checked
                        }
                    }
                }

                GroupBox {
                    title: "Document structure"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    enabled: !conv.busy
                    ColumnLayout {
                        anchors.fill: parent
                        spacing: 0
                        CheckBox {
                            text: "Headings (navigation pane)"
                            checked: conv.detectHeadings
                            onToggled: conv.detectHeadings = checked
                        }
                        CheckBox {
                            text: "Paragraph styles"
                            checked: conv.paragraphStyles
                            onToggled: conv.paragraphStyles = checked
                        }
                        CheckBox {
                            text: "Headers and footers with page numbers"
                            checked: conv.headersFooters
                            onToggled: conv.headersFooters = checked
                        }
                        CheckBox {
                            text: "Word lists and footnotes"
                            checked: conv.wordLists
                            onToggled: conv.wordLists = checked
                        }
                        CheckBox {
                            text: "Bookmarks, links and table of contents"
                            checked: conv.navigation
                            onToggled: conv.navigation = checked
                        }
                        CheckBox {
                            text: "Comments and form fields"
                            checked: conv.comments
                            onToggled: conv.comments = checked
                        }
                    }
                }

                GroupBox {
                    title: "OCR (scanned pages)"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    enabled: !conv.busy
                    GridLayout {
                        anchors.fill: parent
                        columns: 2
                        columnSpacing: 10
                        Label { text: "Mode" }
                        ComboBox {
                            Layout.fillWidth: true
                            model: ["Automatic", "Always", "Never"]
                            currentIndex: conv.ocrMode
                            onActivated: (index) => conv.ocrMode = index
                        }
                        Label { text: "Languages" }
                        TextField {
                            Layout.fillWidth: true
                            text: conv.ocrLanguage
                            placeholderText: "auto, eng or eng+deu"
                            onEditingFinished: conv.ocrLanguage = text
                            enabled: conv.ocrMode !== 2
                        }
                        Label { text: "Resolution" }
                        SpinBox {
                            Layout.fillWidth: true
                            from: 100
                            to: 600
                            stepSize: 50
                            value: conv.ocrDpi
                            editable: true
                            textFromValue: (v) => v + " dpi"
                            valueFromText: (t) => parseInt(t)
                            onValueModified: conv.ocrDpi = value
                            enabled: conv.ocrMode !== 2
                        }
                        CheckBox {
                            Layout.columnSpan: 2
                            text: "Straighten skewed or sideways scans"
                            checked: conv.straighten
                            enabled: conv.ocrMode !== 2
                            onToggled: conv.straighten = checked
                        }
                        CheckBox {
                            Layout.columnSpan: 2
                            text: "Read text in pictures (alternative text)"
                            checked: conv.pictureText
                            enabled: conv.ocrMode !== 2
                            onToggled: conv.pictureText = checked
                        }
                        Label {
                            Layout.columnSpan: 2
                            text: conv.ocrEngine
                            color: window.subtle
                            font.pointSize: 9
                        }
                    }
                }

                GroupBox {
                    title: "Pages & security"
                    Layout.fillWidth: true
                    Layout.leftMargin: 12
                    Layout.rightMargin: 12
                    enabled: !conv.busy
                    GridLayout {
                        anchors.fill: parent
                        columns: 2
                        columnSpacing: 10
                        Label { text: "Pages" }
                        TextField {
                            Layout.fillWidth: true
                            placeholderText: window.queue.length > 1 ? "all (one file only)" : "all  (e.g. 1-3, 7, 10-)"
                            text: conv.pageRange
                            onEditingFinished: conv.pageRange = text
                        }
                        Label { text: "Password" }
                        TextField {
                            Layout.fillWidth: true
                            echoMode: TextInput.Password
                            placeholderText: "only for encrypted PDFs"
                            text: conv.password
                            onEditingFinished: conv.password = text
                        }
                    }
                }

                Item { Layout.fillHeight: true }
            }
        }
    }

    footer: Pane {
        padding: 10
        ColumnLayout {
            anchors.fill: parent
            spacing: 6

            ProgressBar {
                Layout.fillWidth: true
                value: conv.progress
                indeterminate: conv.busy && conv.progress === 0
            }
            RowLayout {
                Layout.fillWidth: true
                Label {
                    text: conv.status
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Button {
                    text: "Open document"
                    visible: conv.lastOutput.length > 0 && !conv.busy
                    onClicked: Qt.openUrlExternally(conv.outputUrl())
                }
                Button {
                    text: "Show folder"
                    visible: conv.lastOutput.length > 0 && !conv.busy
                    onClicked: Qt.openUrlExternally(conv.outputFolderUrl())
                }
                ToolButton {
                    text: logView.visible ? "Hide log" : "Show log"
                    onClicked: logView.visible = !logView.visible
                }
            }
            ScrollView {
                id: logView
                visible: false
                Layout.fillWidth: true
                Layout.preferredHeight: 120
                TextArea {
                    readOnly: true
                    text: conv.log
                    font.family: "monospace"
                    font.pointSize: 9
                    wrapMode: TextEdit.NoWrap
                    onTextChanged: cursorPosition = length
                }
            }
        }
    }

    Popup {
        id: doneBanner
        x: (window.width - width) / 2
        y: window.height - height - 120
        padding: 14
        closePolicy: Popup.CloseOnPressOutside | Popup.CloseOnEscape
        background: Rectangle { color: window.accent; radius: 8 }
        Timer { running: doneBanner.visible; interval: 3500; onTriggered: doneBanner.close() }
        Label {
            id: doneLabel
            color: "white"
            text: "✔ Word document created"
            font.bold: true
        }
    }

    // Test hooks: PDF2WORD_SCREENSHOT=file.png saves the window and quits;
    // with PDF2WORD_AUTOCONVERT=1 the queue is converted first.
    Dialog {
        id: styleNameDialog
        title: "Save as a style"
        anchors.centerIn: parent
        modal: true
        standardButtons: Dialog.Ok | Dialog.Cancel
        onAccepted: window.saveStyle(styleNameField.text.trim())
        ColumnLayout {
            Label { text: window.copiedLook ? window.copiedLook.label + (window.copiedLook.format ? ", " + window.copiedLook.format.align : "") : "" }
            TextField { id: styleNameField; placeholderText: "Name, e.g. Heading"; Layout.preferredWidth: 280; onAccepted: styleNameDialog.accept() }
        }
    }
    Shortcut { sequence: "Ctrl+Shift+C"; enabled: conv.editMode; onActivated: window.copyLook() }
    Shortcut {
        sequence: "Ctrl+Shift+V"
        enabled: conv.editMode && !!window.copiedLook && window.selection.length > 0
        onActivated: window.applyLook(window.copiedLook, window.selection)
    }

    // Suggestions for a word underlined by SpellMarks.
    Popup {
        id: spellMenu
        property var marks: null
        property var mark: null
        property string word: ""
        property var words: []
        parent: Overlay.overlay
        padding: 4
        function show(marks, mark, at) {
            spellMenu.marks = marks
            spellMenu.mark = mark
            word = marks.plain.substring(mark[0], mark[1])
            words = JSON.parse(conv.spellSuggest(word))
            x = Math.min(at.x, window.width - 220)
            y = Math.min(at.y + 4, window.height - 40 - 30 * (words.length + 3))
            open()
        }
        function pick(w) { close(); marks.replace(mark, w) }
        function accept(remember) {
            close()
            conv.spellAccept(word, remember)
            window.spellingLearned++
        }
        ColumnLayout {
            spacing: 0
            Repeater {
                model: spellMenu.words
                ItemDelegate {
                    Layout.fillWidth: true
                    text: modelData
                    font.bold: true
                    onClicked: spellMenu.pick(modelData)
                }
            }
            Label {
                visible: spellMenu.words.length === 0
                text: "No suggestions"
                color: "#6b7280"
                padding: 8
            }
            MenuSeparator { Layout.fillWidth: true }
            ItemDelegate { Layout.fillWidth: true; text: "Ignore “" + spellMenu.word + "”"; onClicked: spellMenu.accept(false) }
            ItemDelegate { Layout.fillWidth: true; text: "Add to dictionary"; onClicked: spellMenu.accept(true) }
        }
    }

    function screenshot() {
        window.contentItem.parent.grabToImage(function(result) {
            result.saveToFile(conv.screenshotPath)
            window.quitting = true
            Qt.quit()
        })
    }
    // PDF2WORD_EDIT_DEMO="text": turns on editing, replaces the first text run
    // and opens the editor on the second.
    Timer {
        // Every demo but the structure view edits.
        running: conv.editDemo.length > 0 && conv.editDemo !== "structure"
        interval: 2500
        onTriggered: conv.enableEditing(true)
    }
    readonly property bool paraDemo: conv.editDemo.startsWith("para:") || conv.editDemo.startsWith("flow:")
    // "flow:text" adds text to the first long paragraph with Flow on ticked
    // and applies it: what follows moves around the table and onto the next page.
    readonly property bool flowDemo: conv.editDemo.startsWith("flow:")
    Timer {
        running: window.flowDemo
        interval: 5500
        onTriggered: editor.apply(-1)
    }
    readonly property bool ocrDemo: conv.editDemo === "ocr"
    // "findstop:N:word" searches for the word and stops after N pages, as Stop would.
    readonly property bool findDemo: conv.editDemo.startsWith("find:") || conv.editDemo.startsWith("findstop:")
    readonly property bool pageDemo: conv.editDemo.startsWith("page:")
    // "box:text" adds a text box; "narrow:" narrows the longest paragraph by its handle.
    readonly property bool boxDemo: conv.editDemo.startsWith("box:")
    readonly property bool narrowDemo: conv.editDemo.startsWith("narrow:")
    // "form:value" fills in the first text field and ticks the first check box.
    readonly property bool formDemo: conv.editDemo.startsWith("form:")
    Timer {
        running: window.formDemo
        interval: 4000
        onTriggered: {
            var a = window.pageText.annots || []
            for (var i = 0; i < a.length; i++)
                if (a[i].kind === "TextField") { conv.setAnnotation(a[i].i, conv.editDemo.substring(5)); break }
        }
    }
    Timer {
        running: window.formDemo
        interval: 7000
        onTriggered: {
            var a = window.pageText.annots || []
            for (var i = 0; i < a.length; i++)
                if (a[i].kind === "ComboBox") { fieldEditor.edit(a[i], { x: 300, y: 300, height: 20 }); break }
        }
    }
    // "join:" joins the first two paragraphs.
    readonly property bool joinDemo: conv.editDemo.startsWith("join:")
    Timer {
        running: window.joinDemo
        interval: 4000
        onTriggered: { window.paragraphMode = true; window.selection = [4, 5] }
    }
    Timer {
        running: window.joinDemo
        interval: 5000
        onTriggered: conv.joinItems(JSON.stringify(window.selection), true)
    }
    // "spell:" opens find and checks the spelling; "regex:pattern" finds bold text matching it.
    readonly property bool spellDemo: conv.editDemo.startsWith("spell:")
    readonly property bool regexDemo: conv.editDemo.startsWith("regex:")
    Timer {
        running: window.spellDemo || window.regexDemo
        interval: 4000
        onTriggered: {
            findDialog.open()
            if (window.spellDemo) conv.checkSpelling()
            else {
                findField.text = conv.editDemo.substring(6)
                regexBox.checked = true
                styleBox.currentIndex = 1
                replaceField.text = "<$0>"
                repItalic.checked = true
                findDialog.repColor = "#c00000"
                findDialog.search()
            }
        }
    }
    // "inplace:text" types over a line on the page; "inplace0:text" does it
    // just before the screenshot, to show the text before it is rendered.
    readonly property bool inplaceDemo: conv.editDemo.startsWith("inplace")
    Timer {
        running: window.inplaceDemo
        interval: 3500
        onTriggered: {
            // The "Revenue grew" line, or else the first right-to-left line
            // or column of vertical writing.
            var k = -1
            for (var i = 0; i < window.textItems.length; i++) {
                var it = window.textItems[i]
                if (it.text.indexOf("Revenue grew") === 0) { k = i; break }
                if (k < 0 && (it.rtl || it.vertical)) k = i
            }
            if (k >= 0) window.openEditor(k)
        }
    }
    Timer {
        running: window.inplaceDemo
        interval: conv.editDemo.startsWith("inplace0:") ? 9800 : 4500
        onTriggered: {
            var t = conv.editDemo.substring(conv.editDemo.indexOf(":") + 1)
            inPlaceInput.text = t
            inPlaceVField.text = t
            lineField.text = t
            inPlaceInput.cursorPosition = 12
            inPlaceInput.select(8, 14)
            editor.schedulePreview()
        }
    }
    // "vertical:text" opens the first paragraph of vertical writing in the
    // paragraph editor and types text in place of its own: the page shows
    // the new columns as they will be.
    readonly property bool verticalDemo: conv.editDemo.startsWith("vertical:")
    Timer {
        running: window.verticalDemo
        interval: 4000
        onTriggered: {
            window.paragraphMode = true
            for (var i = 0; i < window.paragraphs.length; i++) {
                var p = window.paragraphs[i], first = p.items.length > 0 ? window.textItems[p.items[0]] : null
                if (first && first.vertical) { window.openEditor(i); break }
            }
            paraField.selectAll()
            paraField.remove(0, paraField.length)
            paraField.insert(0, conv.editDemo.substring(9))
        }
    }
    // "typo:text" types text with mistakes into a paragraph, takes the first
    // suggestion for the first one and opens the suggestions for the next.
    readonly property bool typoDemo: conv.editDemo.startsWith("typo:")
    Timer {
        running: window.typoDemo
        interval: 4000
        onTriggered: {
            window.paragraphMode = true
            var k = 0
            for (var i = 0; i < window.paragraphs.length; i++)
                if (window.paragraphs[i].lines > window.paragraphs[k].lines) k = i
            window.openEditor(k)
            paraField.insert(0, conv.editDemo.substring(5) + " ")
        }
    }
    Timer {
        running: window.typoDemo
        interval: 6000
        onTriggered: {
            var sm = paraSpell
            if (sm.marks.length > 0) {
                var r = paraField.positionToRectangle(sm.marks[0][0] + 1)
                spellMenu.show(sm, sm.marks[0], paraField.mapToItem(Overlay.overlay, r.x, r.y + r.height))
            }
        }
    }
    Timer {
        running: window.typoDemo
        interval: 8000
        onTriggered: {
            spellMenu.pick(spellMenu.words[0])
            var sm = paraSpell
            sm.marks = JSON.parse(conv.spellMarks(sm.plain))
            if (sm.marks.length > 0) {
                var r = paraField.positionToRectangle(sm.marks[0][0] + 1)
                spellMenu.show(sm, sm.marks[0], paraField.mapToItem(Overlay.overlay, r.x, r.y + r.height))
            }
        }
    }
    // "look:" copies the look of the title line, saves it as a style and
    // paints it on the first two lines that look like the first bullet.
    readonly property bool lookDemo: conv.editDemo.startsWith("look:")
    Timer {
        running: window.lookDemo
        interval: 4000
        onTriggered: {
            if (conv.editDemo === "look:p") {
                // Paragraphs: the look of "1. Executive Summary" on "1.1 Key Points".
                window.paragraphMode = true
                var from = -1, to = -1
                for (var j = 0; j < window.paragraphs.length; j++) {
                    if (window.paragraphs[j].text.indexOf("1. Executive") === 0) from = j
                    if (window.paragraphs[j].text.indexOf("1.1 Key") === 0) to = j
                }
                window.selection = [from]
                window.copyLook()
                window.applyLook(window.copiedLook, [to])
                return
            }
            var k = 0
            for (var i = 0; i < window.textItems.length; i++) if (window.textItems[i].size > window.textItems[k].size) k = i
            window.selection = [k]
            window.copyLook()
            window.saveStyle("Title")
            for (i = 0; i < window.textItems.length; i++) if (window.textItems[i].text.indexOf("Revenue grew") === 0) { window.selection = [i]; break }
            window.selectSimilar()
            window.applyLook(window.copiedLook, window.selection.slice(0, 2))
        }
    }
    Timer {
        running: window.lookDemo
        interval: 8000
        onTriggered: stylesMenu.popup(stylesButton, 0, stylesButton.height)
    }
    // "clip:" copies two lines, pastes them lower down and nudges them right.
    readonly property bool clipDemo: conv.editDemo.startsWith("clip:")
    Timer {
        running: window.clipDemo
        interval: 4000
        onTriggered: {
            window.selection = [1, 2]
            window.copySelection(false)
            window.pastePoint = Qt.point(0.12, 0.78)
            window.paste()
        }
    }
    Timer {
        running: window.clipDemo
        interval: 7000
        onTriggered: { for (var i = 0; i < 5; i++) window.nudge(10 / window.pageText.w, 0) }
    }
    // "rich:" formats part of the longest paragraph and centres it.
    readonly property bool richDemo: conv.editDemo.startsWith("rich:")
    // The demos above; any other text is the plain replace-and-edit demo.
    // "feat:features" sets the title in small capitals with the features
    // and opens the features menu ("feat0:" leaves it closed).
    readonly property bool featDemo: /^feat0?:/.test(conv.editDemo)
    Timer {
        running: window.featDemo
        interval: 4000
        onTriggered: {
            var k = 0
            for (var i = 0; i < window.textItems.length; i++)
                if (window.textItems[i].text.indexOf("Quarterly Business") === 0) { k = i; break }
            window.openEditor(k)
            runFeatures.smallCaps = true
            runFeatures.features = conv.editDemo.substring(conv.editDemo.indexOf(":") + 1)
            editor.schedulePreview()
        }
    }
    Timer {
        running: window.featDemo
        interval: 8000
        onTriggered: if (conv.editDemo.startsWith("feat:")) runFeatures.clicked()
    }
    // "link:text" types text into a small box, links a second box and adds
    // it ("link0:" stops with the dialog open after linking).
    readonly property bool linkDemo: /^link0?:/.test(conv.editDemo)
    Timer {
        running: window.linkDemo
        interval: 4000
        onTriggered: {
            insertDialog.page = conv.previewPage - 1
            insertDialog.px = 0.08; insertDialog.py = 0.80; insertDialog.pw = 0.38; insertDialog.ph = 0.07
            insertDialog.frames = []
            insertDialog.open()
            insertField.text = conv.editDemo.substring(conv.editDemo.indexOf(":") + 1)
        }
    }
    Timer {
        running: window.linkDemo
        interval: 5500
        onTriggered: { insertDialog.keep = true; insertDialog.close(); window.startLinking(-1) }
    }
    Timer {
        running: window.linkDemo
        interval: 6500
        onTriggered: window.linkBox(Qt.rect(0.54, 0.80, 0.38, 0.1))
    }
    Timer {
        running: window.linkDemo && conv.editDemo.startsWith("link:")
        interval: 7500
        onTriggered: insertDialog.accept()
    }
    // "linkp:" lets the longest paragraph flow on into a box drawn below.
    Timer {
        running: conv.editDemo === "linkp:"
        interval: 4000
        onTriggered: {
            window.paragraphMode = true
            var k = 0
            for (var i = 0; i < window.paragraphs.length; i++)
                if (window.paragraphs[i].lines > window.paragraphs[k].lines) k = i
            window.startLinking(k)
            window.linkBox(Qt.rect(0.1, 0.8, 0.8, 0.1))
            insertField.text += " Added text that no longer fits the paragraph's own place goes on in the box drawn for it below, wrapped to that box's width."
        }
    }
    Timer {
        running: conv.editDemo === "linkp:"
        interval: 6000
        onTriggered: insertDialog.accept()
    }
    // "shape:" turns the picture, draws an arrow and an ellipse, shows the
    // page's shapes and opens the popup of the widest.
    readonly property bool shapeDemo: conv.editDemo === "shape:"
    Timer {
        running: window.shapeDemo
        interval: 3500
        onTriggered: {
            conv.changeImage(0, JSON.stringify({ rotate: 1 }))
        }
    }
    Timer {
        running: window.shapeDemo
        interval: 6000
        onTriggered: conv.insertShape("arrow", 0.62, 0.86, -0.18, -0.06, JSON.stringify({ stroke: "#c00000", width: 2 }))
    }
    Timer {
        running: window.shapeDemo
        interval: 8000
        onTriggered: conv.insertShape("ellipse", 0.66, 0.82, 0.22, 0.07, JSON.stringify({ stroke: "#1f4e79", fill: "#ffd966", width: 1.5 }))
    }
    Timer {
        running: window.shapeDemo
        interval: 10500
        onTriggered: {
            window.shapeMode = true
            var k = -1
            for (var i = 0; i < window.shapes.length; i++)
                if (window.shapes[i].fill && (k < 0 || window.shapes[i].w > window.shapes[k].w)) k = i
            if (k < 0) return
            shapePopup.index = k
            shapePopup.shape = window.shapes[k]
            shapePopup.x = 300; shapePopup.y = 120
            shapePopup.open()
        }
    }
    // "link-add:target" links the "Visit our website" line to the target
    // and opens the link's badge dialog.
    Timer {
        running: conv.editDemo.startsWith("link-add:")
        interval: 4000
        onTriggered: {
            for (var i = 0; i < window.textItems.length; i++)
                if (window.textItems[i].text.indexOf("Revenue grew") === 0) { window.selection = [i]; break }
            var b = window.selectionBox()
            conv.addLink(b.x, b.y, b.w, b.h, conv.editDemo.substring(9))
        }
    }
    Timer {
        running: conv.editDemo.startsWith("link-add:")
        interval: 8000
        onTriggered: {
            var l = window.links[window.links.length - 1]
            if (!l) return
            linkDialog.annot = l.annot; linkDialog.box = null; linkDialog.current = l.label; linkDialog.open()
        }
    }
    // "marks:WATERMARK" adds a page-number footer, a file-name header,
    // Bates numbers and a watermark through the dialog.
    Timer {
        running: conv.editDemo.startsWith("marks:")
        interval: 3500
        onTriggered: {
            marksDialog.open()
            hLeft.text = "{file}"
            fCentre.text = "Page {page} of {pages}"
            batesOn.checked = true
            batesPrefix.text = "ABC"
            wmText.text = conv.editDemo.substring(6)
            wmColor.currentIndex = 1
        }
    }
    Timer {
        running: conv.editDemo.startsWith("marks:")
        interval: 5500
        onTriggered: marksDialog.accept()
    }
    // "comment:TEXT" highlights the first heading, adds a note with TEXT,
    // answers and accepts it, then opens it.
    Timer {
        running: conv.editDemo.startsWith("comment:")
        interval: 3500
        onTriggered: {
            var k = 0
            for (var i = 0; i < window.textItems.length; i++) if (window.textItems[i].text.indexOf("Executive") >= 0) k = i
            window.selection = [k]
            window.markSelection("highlight")
        }
    }
    Timer {
        running: conv.editDemo.startsWith("comment:")
        interval: 6000
        onTriggered: conv.addNote(0.82, 0.24, conv.editDemo.substring(8), "#ffd966")
    }
    Timer {
        running: conv.editDemo.startsWith("comment:")
        interval: 8500
        onTriggered: {
            var n = window.topComments.filter(function (c) { return c.kind === "Note" })[0]
            if (n) conv.changeComment(n.annot, JSON.stringify({ reply: "Done — see the new figure." }))
        }
    }
    Timer {
        running: conv.editDemo.startsWith("comment:")
        interval: 11000
        onTriggered: {
            var n = window.topComments.filter(function (c) { return c.kind === "Note" })[0]
            if (n) conv.changeComment(n.annot, JSON.stringify({ state: "Accepted" }))
        }
    }
    Timer {
        running: conv.editDemo.startsWith("comment:")
        interval: 13500
        onTriggered: {
            var n = window.topComments.filter(function (c) { return c.kind === "Note" })[0]
            if (n) commentPopup.show(n)
        }
    }
    // "autosave:FILE": a note, saved as FILE, autosave on, a second note
    // (FILE then holds both).
    Timer {
        running: conv.editDemo.startsWith("autosave:")
        interval: 3000
        onTriggered: conv.addNote(0.80, 0.20, "Before saving", "#ffd966")
    }
    Timer {
        running: conv.editDemo.startsWith("autosave:")
        interval: 5000
        onTriggered: { conv.saveEditedPdf("file://" + conv.editDemo.substring(9)); conv.autoSave = true }
    }
    Timer {
        running: conv.editDemo.startsWith("autosave:")
        interval: 7000
        onTriggered: conv.addNote(0.80, 0.40, "Saved by itself", "#9fc5e8")
    }
    // "history": three edits, one undone, then the history panel.
    Timer {
        running: conv.editDemo === "history"
        interval: 3000
        onTriggered: conv.addNote(0.80, 0.20, "First note", "#ffd966")
    }
    Timer {
        running: conv.editDemo === "history"
        interval: 5000
        onTriggered: { window.selection = [0]; window.markSelection("underline") }
    }
    Timer {
        running: conv.editDemo === "history"
        interval: 7000
        onTriggered: conv.addNote(0.80, 0.40, "Second note", "#9fc5e8")
    }
    Timer {
        running: conv.editDemo === "history"
        interval: 9000
        onTriggered: conv.undoEdit()
    }
    Timer {
        running: conv.editDemo === "history"
        interval: 10200
        onTriggered: historyPopup.open()
    }
    // "access": tags the file, then gives its first picture alternative text.
    Timer {
        running: conv.editDemo === "access"
        interval: 2500
        onTriggered: accessPanel.open()
    }
    Timer {
        running: conv.editDemo === "access"
        interval: 4500
        onTriggered: conv.autoTag("en-US")
    }
    Timer {
        running: conv.editDemo === "access"
        interval: 8500
        onTriggered: {
            var els = window.access.elements || []
            for (var i = 0; i < els.length; i++)
                if (els[i].role === "Figure") { window.accessChange([{ elem: els[i].id, alt: "Company logo" }]); window.accessSel = els[i].id; break }
        }
    }
    // "pdfua": tags the file, describes its pictures, then marks it PDF/UA-1.
    Timer {
        running: conv.editDemo === "pdfua"
        interval: 2500
        onTriggered: { accessPanel.open(); uaCheck.checked = true }
    }
    Timer {
        running: conv.editDemo === "pdfua"
        interval: 4500
        onTriggered: conv.autoTag("en-US")
    }
    Timer {
        running: conv.editDemo === "pdfua"
        interval: 8500
        onTriggered: {
            var list = [{ title: "Quarterly Business Report" }]
            var els = window.access.elements || []
            var alts = ["Company logo", "Bar chart of revenue by quarter"]
            for (var i = 0, k = 0; i < els.length; i++)
                if (els[i].role === "Figure") list.push({ elem: els[i].id, alt: alts[Math.min(k++, alts.length - 1)] })
            window.accessChange(list)
        }
    }
    Timer {
        running: conv.editDemo === "pdfua"
        interval: 12500
        onTriggered: conv.markPdfua()
    }
    // "structure": the detected structure shown over the page.
    Timer {
        running: conv.editDemo === "structure"
        interval: 2500
        onTriggered: conv.setStructureVisible(true)
    }
    // "shrink": makes the file smaller (medium), the dialog showing how much.
    Timer {
        running: conv.editDemo === "shrink"
        interval: 2500
        onTriggered: shrinkDialog.open()
    }
    Timer {
        running: conv.editDemo === "shrink"
        interval: 4000
        onTriggered: conv.shrinkPdf("medium")
    }
    // "fields": a small form under the table: name, country, a check box
    // and a signature place, with the popup open on another.
    Timer {
        running: conv.editDemo === "fields"
        interval: 3000
        onTriggered: conv.addFormField(JSON.stringify({ kind: "text", name: "Name", tooltip: "Your full name", page: 1, x: 0.1, y: 0.8, w: 0.36, h: 0.03, value: "Ada Lovelace", required: true }))
    }
    Timer {
        running: conv.editDemo === "fields"
        interval: 5500
        onTriggered: conv.addFormField(JSON.stringify({ kind: "combo", name: "Country", page: 1, x: 0.5, y: 0.8, w: 0.2, h: 0.03, options: ["United Kingdom", "France", "Japan"], value: "France" }))
    }
    Timer {
        running: conv.editDemo === "fields"
        interval: 8000
        onTriggered: conv.addFormField(JSON.stringify({ kind: "check", name: "Agree", tooltip: "I agree to the terms", page: 1, x: 0.1, y: 0.845, w: 0.025, h: 0.018, value: "on" }))
    }
    Timer {
        running: conv.editDemo === "fields"
        interval: 10500
        onTriggered: conv.addFormField(JSON.stringify({ kind: "signature", name: "Approver", page: 1, x: 0.55, y: 0.845, w: 0.3, h: 0.06 }))
    }
    Timer {
        running: conv.editDemo === "fields"
        interval: 13000
        onTriggered: {
            window.drawField = "list"
            fieldPopup.kind = "list"
            fieldPopup.box = [0.1, 0.875, 0.2, 0.05]
            fieldPopup.x = editOverlay.x + 0.15 * editOverlay.width
            fieldPopup.y = editOverlay.y + 0.08 * editOverlay.height
            fieldPopup.open()
            fieldName.text = "Colour"
            fieldChoices.text = "Red\nGreen\nBlue"
        }
    }
    // "sign:P12": signs the file with P12 (password "test"), shown on the page.
    Timer {
        running: conv.editDemo.startsWith("sign:")
        interval: 2500
        onTriggered: {
            signPanel.open()
            signPanel.certificate = "file://" + conv.editDemo.slice(5)
            signPassword.text = "test"
            signReason.text = "Approved"
            signLocation.text = "London"
        }
    }
    Timer {
        running: conv.editDemo.startsWith("sign:")
        interval: 4500
        onTriggered: signPanel.sign()
    }
    // "searchable:WORD": makes the scan searchable, then finds WORD in it.
    Timer {
        running: conv.editDemo.startsWith("searchable:")
        interval: 3000
        onTriggered: conv.makeSearchable("eng")
    }
    Connections {
        target: conv
        enabled: conv.editDemo.startsWith("searchable:")
        // The new version is kept just after the edit finishes.
        function onEditBusyChanged() { if (!conv.editBusy) searchableFind.start() }
    }
    Timer {
        id: searchableFind
        interval: 1000
        onTriggered: {
            findDialog.open()
            findField.text = conv.editDemo.substring(11)
            findDialog.search()
        }
    }
    // "scanedit:FIND=>NEW": recognises the scanned page, rewrites the line
    // with FIND in it as NEW, then opens the editor on it. NEW written as
    // "/A/B/C/D" replaces A with B and C with D in the line instead.
    readonly property bool scanEditDemo: conv.editDemo.startsWith("scanedit:")
    property string scanDemoOld: ""
    function scanDemoLine() {
        var find = conv.editDemo.substring(9).split("=>")[0]
        for (var i = 0; i < window.textItems.length; i++)
            if (window.textItems[i].scan && window.textItems[i].text.indexOf(find) >= 0) return i
        return -1
    }
    Timer {
        running: window.scanEditDemo
        interval: 3500
        onTriggered: conv.recognizeOutlined()
    }
    Connections {
        target: conv
        enabled: window.scanEditDemo
        function onOcrBusyChanged() {
            var i = window.scanDemoLine()
            if (conv.ocrBusy || i < 0 || window.scanDemoOld !== "") return
            window.scanDemoOld = window.textItems[i].text
            var text = conv.editDemo.substring(9).split("=>")[1]
            if (text.startsWith("/")) {
                var parts = text.substring(1).split("/")
                text = window.scanDemoOld
                for (var k = 0; k + 1 < parts.length; k += 2) text = text.replace(parts[k], parts[k + 1])
            }
            conv.editRun(i, text, true, "{}")
        }
        // The page is recognised again after the edit: the editor opens on
        // the new line once it is there.
        function onPageTextJsonChanged() {
            var i = window.scanDemoLine()
            if (window.scanDemoOld !== "" && i >= 0 && window.textItems[i].text !== window.scanDemoOld && !conv.editBusy) scanEditOpen.start()
        }
    }
    Timer {
        id: scanEditOpen
        interval: 500
        onTriggered: { var i = window.scanDemoLine(); if (i >= 0) window.openEditor(i) }
    }
    // "compare:OLD": compares the file with OLD.
    Timer {
        running: conv.editDemo.startsWith("compare:")
        interval: 3000
        onTriggered: conv.compareWith(Qt.url("file://" + conv.editDemo.substring(8)))
    }
    // "jobs": watches the opened file's folder, then shows the jobs.
    Timer {
        running: conv.editDemo === "jobs"
        interval: 2000
        onTriggered: conv.setWatchFolderUrl("file://" + conv.inputPath.substring(0, conv.inputPath.lastIndexOf("/")))
    }
    Timer {
        running: conv.editDemo === "jobs"
        interval: 8000
        onTriggered: jobsPopup.open()
    }
    readonly property bool namedDemo: conv.editDemo === "ocr" || conv.editDemo === "history" || conv.editDemo === "access" || conv.editDemo === "pdfua" || conv.editDemo === "recover" || conv.editDemo.startsWith("autosave:") || /^(para|find|findstop|page|box|narrow|rich|clip|form|join|spell|regex|inplace0?|typo|look|feat0?|link0?|linkp|shape|link-add|marks|comment|compare|searchable|scanedit|sign|flow|vertical):/.test(conv.editDemo) || conv.editDemo === "fields" || conv.editDemo === "shrink" || conv.editDemo === "structure" || conv.editDemo === "jobs"
    Timer {
        running: window.richDemo
        interval: 4000
        onTriggered: {
            window.paragraphMode = true
            var k = 0
            for (var i = 0; i < window.paragraphs.length; i++)
                if (window.paragraphs[i].lines > window.paragraphs[k].lines) k = i
            window.openEditor(k)
            paraField.select(0, 18)
            editor.toggle("bold")
            editor.setStyle("color", "#c00000")
            paraField.select(30, 60)
            editor.toggle("underline")
            editor.toggle("italic")
            paraField.cursorPosition = paraField.length
            paraField.insert(paraField.length, "&nbsp;Typed at the end.")
            editor.setFmt("align", "center")
            editor.setFmt("spaceBefore", 12)
        }
    }
    Timer {
        running: window.boxDemo
        interval: 4000
        onTriggered: {
            insertDialog.px = 0.55; insertDialog.py = 0.12; insertDialog.pw = 0.3
            insertDialog.open()
            insertField.text = conv.editDemo.substring(4)
            insertAlign.currentIndex = 1
            insertBold.checked = true
            insertDialog.pickedColor = "#c00000"
        }
    }
    Timer {
        running: window.boxDemo
        interval: 6000
        onTriggered: insertDialog.accept()
    }
    Timer {
        running: window.narrowDemo
        interval: 4000
        onTriggered: {
            window.paragraphMode = true
            var k = 0
            for (var i = 0; i < window.paragraphs.length; i++)
                if (window.paragraphs[i].lines > window.paragraphs[k].lines) k = i
            window.openEditor(k)
            var t = window.paragraphs[k]
            editor.boxRight = t.x + t.w * 0.6
            editor.schedulePreview()
        }
    }
    Timer {
        running: window.pageDemo
        interval: 3000
        onTriggered: conv.pageOp(conv.editDemo.substring(5))
    }
    Timer {
        running: window.findDemo
        interval: 3500
        onTriggered: {
            findDialog.open()
            findField.text = conv.editDemo.startsWith("find:") ? conv.editDemo.substring(5) : conv.editDemo.replace(/^findstop:\d+:/, "")
            findDialog.search()
        }
    }
    Timer {
        running: window.ocrDemo
        interval: 4000
        onTriggered: conv.recognizeOutlined()
    }
    Timer {
        running: window.ocrDemo
        interval: 8000
        onTriggered: window.openEditor(window.textItems.length - 1)
    }
    Timer {
        running: conv.editDemo.length > 0 && !window.namedDemo
        interval: 4000
        onTriggered: conv.editRun(0, conv.editDemo, true, "{}")
    }
    Timer {
        running: window.paraDemo
        interval: 4000
        onTriggered: {
            window.paragraphMode = true
            var k = 0
            for (var i = 0; i < window.paragraphs.length; i++)
                if (window.paragraphs[i].lines > window.paragraphs[k].lines) k = i
            if (window.flowDemo)
                for (i = 0; i < window.paragraphs.length; i++)
                    if (window.paragraphs[i].lines >= 3) { k = i; break }
            window.openEditor(k)
            paraField.insert(paraField.length, " " + conv.editDemo.substring(5))
            if (window.flowDemo) flowBox.checked = true
            editor.schedulePreview()
        }
    }
    Timer {
        running: conv.editDemo.length > 0 && !window.namedDemo
        interval: 7500
        onTriggered: {
            if (window.textItems.length > 1) {
                window.openEditor(1)
                editor.sizeTouched = true
                sizeBox.value = sizeBox.value + 4
                boldBtn.checked = true
                editor.schedulePreview()
            }
        }
    }
    Timer {
        running: conv.screenshotPath.length > 0
        interval: conv.editDemo.startsWith("scanedit:") ? 22000 : conv.editDemo.startsWith("comment:") || conv.editDemo.startsWith("searchable:") ? 15000 : conv.editDemo === "history" ? 11500 : conv.editDemo === "access" ? 13000 : conv.editDemo === "pdfua" ? 18000 : conv.editDemo === "fields" ? 15500 : conv.editDemo.length > 0 ? 10500 : 6000
        onTriggered: conv.autoConvert ? conv.convert() : window.screenshot()
    }
    Connections {
        target: conv
        enabled: conv.autoConvert && conv.screenshotPath.length > 0
        function onFinished(success, message) { shotDelay.start() }
    }
    Timer {
        id: shotDelay
        interval: 1500
        onTriggered: window.screenshot()
    }
}
