#!/usr/bin/env python3
"""Generates sample PDFs that exercise the converter's layout features.

Usage: python3 tools/make_test_pdfs.py OUTPUT_DIR

Requires `reportlab` (pip install reportlab). If `pdftoppm` (poppler) is
available, an image-only "scanned" PDF is produced as well for OCR testing.
"""
import os
import shutil
import subprocess
import sys

from reportlab.graphics.charts.barcharts import VerticalBarChart
from reportlab.graphics.shapes import Drawing
from reportlab.lib import colors
from reportlab.lib.enums import TA_CENTER, TA_JUSTIFY
from reportlab.lib.pagesizes import A4, letter
from reportlab.lib.styles import ParagraphStyle, getSampleStyleSheet
from reportlab.lib.units import inch
from reportlab.pdfgen import canvas
from pypdf.generic import ArrayObject, FloatObject, NameObject, TextStringObject
from reportlab.platypus import (BaseDocTemplate, Frame, Image, ListFlowable, ListItem, PageTemplate,
                                Paragraph, SimpleDocTemplate, Spacer, Table, TableStyle)

LOREM = (
    "Layout preservation means that paragraphs keep their alignment, indentation and spacing, "
    "that fonts keep their size and weight, and that tables, lists and images stay where the "
    "author put them. This paragraph is long enough to wrap over several lines so that the "
    "converter has to recognise it as a single justified paragraph rather than as separate lines."
)


def make_logo(path):
    from PIL import Image as PILImage, ImageDraw
    img = PILImage.new("RGB", (240, 120), (31, 78, 121))
    d = ImageDraw.Draw(img)
    d.ellipse((24, 24, 96, 96), fill=(244, 177, 131))
    d.rectangle((120, 50, 216, 70), fill=(255, 255, 255))
    img.save(path)


def chart():
    d = Drawing(300, 160)
    bc = VerticalBarChart()
    bc.x, bc.y, bc.height, bc.width = 40, 30, 110, 240
    bc.data = [(13, 25, 31, 22, 40), (9, 18, 27, 30, 35)]
    bc.categoryAxis.categoryNames = ["Q1", "Q2", "Q3", "Q4", "Q5"]
    bc.bars[0].fillColor = colors.HexColor("#4472c4")
    bc.bars[1].fillColor = colors.HexColor("#ed7d31")
    bc.valueAxis.valueMin = 0
    d.add(bc)
    return d


def report(path, logo):
    ss = getSampleStyleSheet()
    body = ParagraphStyle("body", parent=ss["BodyText"], fontName="Times-Roman", fontSize=11, leading=14,
                          alignment=TA_JUSTIFY, spaceAfter=8)
    indented = ParagraphStyle("ind", parent=body, firstLineIndent=24, spaceAfter=0)
    title = ParagraphStyle("title", parent=ss["Title"], fontName="Helvetica-Bold", fontSize=24, leading=28,
                           alignment=TA_CENTER, textColor=colors.HexColor("#1f4e79"))
    h1 = ParagraphStyle("h1", parent=ss["Heading1"], fontName="Helvetica-Bold", fontSize=16, leading=20,
                        spaceBefore=10, spaceAfter=6)
    h2 = ParagraphStyle("h2", parent=ss["Heading2"], fontName="Helvetica-Bold", fontSize=13, leading=16,
                        spaceBefore=8, spaceAfter=4, textColor=colors.HexColor("#c00000"))

    def footer(c, doc):
        c.saveState()
        c.setFont("Helvetica", 9)
        c.drawString(72, 40, "Quarterly Report - Confidential")
        c.drawRightString(A4[0] - 72, 40, f"Page {doc.page}")
        c.setStrokeColor(colors.grey)
        c.line(72, 52, A4[0] - 72, 52)
        c.restoreState()

    doc = SimpleDocTemplate(path, pagesize=A4, leftMargin=72, rightMargin=72, topMargin=72, bottomMargin=72,
                            title="Quarterly Report", author="pdf2word tests")
    story = [
        Image(logo, width=120, height=60),
        Paragraph("Quarterly Business Report", title),
        Paragraph("<i>Prepared for the board of directors</i>", ParagraphStyle("sub", parent=body, alignment=TA_CENTER)),
        Spacer(1, 12),
        Paragraph("1. Executive Summary", h1),
        Paragraph(LOREM, body),
        Paragraph("Text can be <b>bold</b>, <i>italic</i>, <font color='#c00000'>red</font>, "
                  "<u>underlined</u>, or contain E = mc<super>2</super> and H<sub>2</sub>O. Visit "
                  "<a href='https://example.com/report' color='blue'>our website</a> for details.", body),
        Paragraph("1.1 Key Points", h2),
        ListFlowable([
            ListItem(Paragraph("Revenue grew by 12% compared to the previous quarter, driven by new contracts.", body)),
            ListItem(Paragraph("Operating costs decreased thanks to the consolidation of two data centres.", body)),
            ListItem(Paragraph("Customer satisfaction reached an all-time high.", body)),
        ], bulletType="bullet", start="•", leftIndent=18),
        Paragraph("2. Financial Results", h1),
        Paragraph(LOREM, indented),
        Paragraph("A second paragraph with a first-line indent follows directly without extra spacing. "
                  "It continues for a while so that it wraps onto a second and third line in the output.", indented),
        Spacer(1, 10),
    ]
    data = [
        ["Region", "Q1", "Q2", "Q3", "Total"],
        ["North", "1,200", "1,350", "1,410", "3,960"],
        ["South", "980", "1,020", "1,100", "3,100"],
        ["East", "Not reported", "", "760", "760"],
        ["Total", "2,180", "2,370", "3,270", "7,820"],
    ]
    t = Table(data, colWidths=[110, 70, 70, 70, 80])
    t.setStyle(TableStyle([
        ("GRID", (0, 0), (-1, -1), 0.75, colors.black),
        ("BACKGROUND", (0, 0), (-1, 0), colors.HexColor("#d9e2f3")),
        ("FONTNAME", (0, 0), (-1, 0), "Helvetica-Bold"),
        ("FONTNAME", (0, 1), (-1, -1), "Helvetica"),
        ("FONTSIZE", (0, 0), (-1, -1), 10),
        ("ALIGN", (1, 0), (-1, -1), "RIGHT"),
        ("SPAN", (1, 3), (2, 3)),
        ("FONTNAME", (0, -1), (-1, -1), "Helvetica-Bold"),
    ]))
    story += [t, Spacer(1, 14), Paragraph("Figure 1: Revenue by quarter", ParagraphStyle("cap", parent=body, alignment=TA_CENTER, fontSize=9)), chart()]
    story += [Paragraph("3. Outlook", h1)] + [Paragraph(LOREM, body) for _ in range(3)]
    doc.build(story, onFirstPage=footer, onLaterPages=footer)


def two_columns(path):
    ss = getSampleStyleSheet()
    body = ParagraphStyle("b", parent=ss["BodyText"], fontName="Times-Roman", fontSize=10, leading=12.5, alignment=TA_JUSTIFY, spaceAfter=6)
    head = ParagraphStyle("h", parent=ss["Title"], fontName="Times-Bold", fontSize=20, leading=24)
    doc = BaseDocTemplate(path, pagesize=letter, leftMargin=54, rightMargin=54, topMargin=54, bottomMargin=54)
    w, h = letter
    gutter = 18
    colw = (w - 108 - gutter) / 2
    title_frame = Frame(54, h - 54 - 60, w - 108, 60, id="title")
    left = Frame(54, 54, colw, h - 108 - 64, id="left")
    right = Frame(54 + colw + gutter, 54, colw, h - 108 - 64, id="right")
    doc.addPageTemplates([PageTemplate(id="two", frames=[title_frame, left, right])])
    story = [Paragraph("A Study of Two-Column Layouts", head)]
    for i in range(1, 15):
        story.append(Paragraph(f"<b>Section {i}.</b> " + LOREM, body))
    doc.build(story)


def invoice(path):
    c = canvas.Canvas(path, pagesize=letter)
    w, h = letter
    c.setFont("Helvetica-Bold", 22)
    c.drawString(72, h - 90, "INVOICE")
    c.setFont("Helvetica", 10)
    c.drawRightString(w - 72, h - 80, "Invoice #: 2024-0042")
    c.drawRightString(w - 72, h - 94, "Date: 18 November 2024")
    y = h - 140
    for line in ["Bill to:", "Jane Doe", "42 Example Street", "Springfield, 12345"]:
        c.drawString(72, y, line)
        y -= 14
    y -= 20
    c.setFont("Helvetica-Bold", 10)
    cols = [72, 300, 380, 470]
    for x, t in zip(cols, ["Description", "Qty", "Unit price", "Amount"]):
        c.drawString(x, y, t)
    c.line(72, y - 4, w - 72, y - 4)
    c.setFont("Helvetica", 10)
    rows = [("Consulting services", "10", "$120.00", "$1,200.00"),
            ("Software licence (annual)", "1", "$499.00", "$499.00"),
            ("Training workshop", "2", "$350.00", "$700.00"),
            ("Travel expenses", "1", "$180.50", "$180.50")]
    y -= 20
    for r in rows:
        for x, t in zip(cols, r):
            c.drawString(x, y, t)
        y -= 16
    c.line(72, y + 8, w - 72, y + 8)
    c.setFont("Helvetica-Bold", 11)
    c.drawString(380, y - 8, "Total")
    c.drawString(470, y - 8, "$2,579.50")
    c.setFont("Helvetica-Oblique", 9)
    c.drawCentredString(w / 2, 60, "Thank you for your business!")
    c.showPage()
    c.save()


def font_widths(path):
    """Text whose widths differ from Word's fonts (condensed, letter-spaced)."""
    c = canvas.Canvas(path, pagesize=letter)
    w, h = letter
    text = (LOREM + " ") * 2
    y = h - 72

    def para(font, size, leading, scale=100, charspace=0.0, width=w - 144):
        nonlocal y
        words = text.split()
        line = []
        for word in words + [None]:
            cand = " ".join(line + ([word] if word else []))
            tw = c.stringWidth(cand, font, size) * scale / 100 + charspace * len(cand)
            if word is None or (tw > width and line):
                t = c.beginText(72, y)
                t.setFont(font, size)
                t.setHorizScale(scale)
                t.setCharSpace(charspace)
                t.textOut(" ".join(line))
                c.drawText(t)
                y -= leading
                line = [word] if word else []
            else:
                line.append(word)
        y -= leading

    c.setFont("Helvetica-Bold", 13)
    c.drawString(72, y, "Condensed Helvetica (82% width)")
    y -= 20
    para("Helvetica", 10, 13, scale=82)
    c.setFont("Helvetica-Bold", 13)
    c.drawString(72, y, "Letter-spaced Times (+0.6 pt)")
    y -= 20
    para("Times-Roman", 10.5, 13.5, charspace=0.6)
    c.setFont("Helvetica-Bold", 13)
    c.drawString(72, y, "Regular Courier (control)")
    y -= 20
    para("Courier", 9, 12)
    c.showPage()
    c.save()


def embedded_font(path, workdir):
    """Text in a TrueType font that no system has ("Fixture Sans", a renamed Carlito)."""
    try:
        from fontTools.ttLib import TTFont as FTFont
    except ImportError:
        print("fontTools not installed; skipping embedded.pdf")
        return
    src = "/usr/share/fonts/truetype/crosextra/Carlito-Regular.ttf"
    if not os.path.exists(src):
        print("Carlito not installed; skipping embedded.pdf")
        return
    f = FTFont(src)
    for rec in f["name"].names:
        if rec.nameID in (1, 3, 4, 16):
            rec.string = "Fixture Sans"
        elif rec.nameID == 6:
            rec.string = "FixtureSans"
    ttf = os.path.join(workdir, "FixtureSans.ttf")
    f.save(ttf)
    from reportlab.pdfbase import pdfmetrics
    from reportlab.pdfbase.ttfonts import TTFont as RLTTFont
    pdfmetrics.registerFont(RLTTFont("FixtureSans", ttf))
    ss = getSampleStyleSheet()
    body = ParagraphStyle("fx", parent=ss["BodyText"], fontName="FixtureSans", fontSize=12, leading=15, alignment=TA_JUSTIFY)
    head = ParagraphStyle("fxh", parent=body, fontSize=20, leading=24, alignment=TA_CENTER)
    doc = SimpleDocTemplate(path, pagesize=letter)
    doc.build([Paragraph("Embedded Fixture Sans", head), Spacer(1, 12)] + [Paragraph(LOREM, body) for _ in range(3)])


def typography(path):
    """One line per font style, for OCR font/bold/italic detection."""
    c = canvas.Canvas(path, pagesize=letter)
    w, h = letter
    y = h - 90
    styles = [
        ("Times-Roman", "Times regular text for the classifier"),
        ("Times-Bold", "Times bold text for the classifier"),
        ("Times-Italic", "Times italic text for the classifier"),
        ("Helvetica", "Helvetica regular text for the classifier"),
        ("Helvetica-Bold", "Helvetica bold text for the classifier"),
        ("Helvetica-Oblique", "Helvetica oblique text for the classifier"),
        ("Courier", "Courier monospaced text for the classifier"),
        ("Courier-Bold", "Courier bold text for the classifier"),
    ]
    for font, text in styles:
        c.setFont(font, 14)
        c.drawString(72, y, text)
        y -= 40
    c.showPage()
    c.save()


def rtl(path):
    """Hebrew and Arabic paragraphs drawn in visual order (as many generators do)."""
    try:
        from bidi.algorithm import get_display
        import arabic_reshaper
    except ImportError:
        print("python-bidi / arabic-reshaper not installed; skipping rtl.pdf")
        return
    from reportlab.pdfbase import pdfmetrics
    from reportlab.pdfbase.ttfonts import TTFont as RLTTFont
    font_path = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
    if not os.path.exists(font_path):
        print("DejaVu Sans not installed; skipping rtl.pdf")
        return
    pdfmetrics.registerFont(RLTTFont("DejaVuSans", font_path))
    c = canvas.Canvas(path, pagesize=A4)
    w, h = A4
    right, width = w - 72, w - 144
    y = h - 90

    def lines_of(text, size):
        out, line = [], []
        for word in text.split():
            cand = " ".join(line + [word])
            if c.stringWidth(get_display(arabic_reshaper.reshape(cand)), "DejaVuSans", size) > width and line:
                out.append(" ".join(line))
                line = [word]
            else:
                line.append(word)
        out.append(" ".join(line))
        return out

    def para(text, size=12, leading=17, align="right"):
        nonlocal y
        for ln in lines_of(text, size):
            vis = get_display(arabic_reshaper.reshape(ln))
            c.setFont("DejaVuSans", size)
            if align == "center":
                c.drawCentredString(w / 2, y, vis)
            else:
                c.drawRightString(right, y, vis)
            y -= leading
        y -= 10

    para("מסמך לדוגמה בעברית", 20, 26, "center")
    para("זוהי פסקה ארוכה בעברית שנועדה לבדוק את ההמרה של טקסט מימין לשמאל. היא כוללת את המספר 2024 "
         "ואת המילה English באמצע המשפט, וממשיכה מספיק זמן כדי לעבור לשורה הבאה ולבדוק את סדר המילים.")
    para("نص عربي تجريبي", 20, 26, "center")
    para("هذه فقرة طويلة باللغة العربية لاختبار تحويل النص من اليمين إلى اليسار. تحتوي على الرقم 2024 "
         "وكلمة English في منتصف الجملة، وتستمر لفترة كافية للانتقال إلى السطر التالي.")
    c.showPage()
    c.save()


def rtl_office(path, workdir):
    """The same kind of content exported by LibreOffice (real shaping and bidi)."""
    if not shutil.which("soffice"):
        print("LibreOffice not installed; skipping rtl-office.pdf")
        return
    html = os.path.join(workdir, "rtl-office.html")
    with open(html, "w", encoding="utf-8") as f:
        f.write("""<html><head><meta charset="utf-8"></head><body style="font-family:'DejaVu Sans'">
<h1 dir="rtl" style="text-align:center">מסמך לדוגמה בעברית</h1>
<p dir="rtl" style="text-align:justify">זוהי פסקה ארוכה בעברית שנועדה לבדוק את ההמרה של טקסט מימין לשמאל. היא כוללת את המספר 2024
ואת המילה English באמצע המשפט (בסוגריים), וממשיכה מספיק זמן כדי לעבור לשורה הבאה ולבדוק את סדר המילים.</p>
<p dir="rtl">هذه فقرة طويلة باللغة العربية لاختبار تحويل النص من اليمين إلى اليسار. تحتوي على الرقم 2024
وكلمة English في منتصف الجملة، وتستمر لفترة كافية للانتقال إلى السطر التالي.</p>
<p>An English paragraph with a Hebrew word שלום in the middle stays left to right.</p>
</body></html>""")
    subprocess.run(["soffice", "--headless", "--convert-to", "pdf:writer_web_pdf_Export", "--outdir", workdir, html],
                   check=True, capture_output=True)
    os.replace(os.path.join(workdir, "rtl-office.pdf"), path)


def rotated(path):
    """Rotated sidebar, angled watermark and vertical Japanese text."""
    c = canvas.Canvas(path, pagesize=letter)
    w, h = letter
    c.setFont("Helvetica-Bold", 18)
    c.drawString(72, h - 80, "Rotated and vertical text")
    c.setFont("Times-Roman", 11)
    t = c.beginText(72, h - 110)
    for line in ["Body text stays horizontal. The sidebar on the left edge is rotated by ninety",
                 "degrees, the watermark is drawn at thirty degrees and the column on the right",
                 "uses vertical Japanese writing."]:
        t.textLine(line)
    c.drawText(t)
    # Sidebar reading bottom to top.
    c.saveState()
    c.translate(40, 300)
    c.rotate(90)
    c.setFont("Helvetica", 12)
    c.setFillColor(colors.HexColor("#1f4e79"))
    c.drawString(0, 0, "Confidential sidebar label")
    c.restoreState()
    # Watermark.
    c.saveState()
    c.translate(300, 400)
    c.rotate(30)
    c.setFont("Helvetica-Bold", 60)
    c.setFillColor(colors.HexColor("#d0d0d0"))
    c.drawCentredString(0, 0, "DRAFT")
    c.restoreState()
    # Vertical Japanese (one character per row, top to bottom).
    try:
        from reportlab.pdfbase import pdfmetrics
        from reportlab.pdfbase.cidfonts import UnicodeCIDFont
        pdfmetrics.registerFont(UnicodeCIDFont("HeiseiMin-W3"))
        c.setFont("HeiseiMin-W3", 16)
        y = h - 160
        for ch in "縦書きの日本語":
            c.drawString(w - 90, y, ch)
            y -= 18
    except Exception as e:  # pragma: no cover
        print("CID font unavailable:", e)
    c.showPage()
    c.save()


def structure(path):
    """Header (not on the first page), "Page N of M" footer, nested numbered
    list and footnotes: exercises Word headers/footers, lists and footnotes."""
    ss = getSampleStyleSheet()
    body = ParagraphStyle("sbody", parent=ss["BodyText"], fontName="Times-Roman", fontSize=11, leading=14,
                          alignment=TA_JUSTIFY)
    c = canvas.Canvas(path, pagesize=letter)
    w, h = letter
    pages = 3
    for n in range(1, pages + 1):
        if n > 1:
            c.setFont("Helvetica", 9)
            c.drawString(72, h - 42, "Annual Review 2025")
            c.drawRightString(w - 72, h - 42, "Structure sample")
            c.setLineWidth(0.5)
            c.line(72, h - 48, w - 72, h - 48)
        c.setFont("Helvetica", 9)
        c.drawCentredString(w / 2, 36, f"Page {n} of {pages}")
        y = h - 90
        if n == 1:
            c.setFont("Helvetica-Bold", 20)
            c.drawString(72, y, "Document structure test")
            y -= 36
        text = (f"This is body paragraph one on page {n}. It mentions a fact that needs a source<super>{2 * n - 1}</super> "
                "and continues with enough words to wrap over more than one line so that it is recognised as a "
                f"paragraph. A second claim follows here<super>{2 * n}</super> and the sentence ends normally.")
        p = Paragraph(text, body)
        _, ph = p.wrap(w - 144, 200)
        p.drawOn(c, 72, y - ph)
        y -= ph + 18
        c.setFont("Times-Roman", 11)
        items = [(0, f"{k}.", t) for k, t in enumerate(["First numbered item", "Second numbered item"], 1)]
        items += [(1, "a)", "Nested letter item"), (1, "b)", "Another nested item"), (0, "3.", "Third numbered item")]
        for level, marker, t in items:
            x = 90 + level * 24
            c.drawString(x, y, marker)
            c.drawString(x + 18, y, t + f" on page {n}")
            y -= 16
        y -= 12
        p = Paragraph("A closing paragraph without notes keeps the page balanced and gives the layout analysis "
                      "a regular body paragraph after the list.", body)
        _, ph = p.wrap(w - 144, 200)
        p.drawOn(c, 72, y - ph)
        # Footnotes above the footer, under a short separator.
        c.setLineWidth(0.5)
        c.line(72, 112, 216, 112)
        for k, note in enumerate([f"Source for the first fact on page {n}.", f"Explanation of the second claim on page {n}."]):
            by = 100 - k * 12
            c.setFont("Times-Roman", 6)
            c.drawString(72, by + 3, str(2 * n - 1 + k))
            c.setFont("Times-Roman", 9)
            c.drawString(78, by, note)
        c.showPage()
    c.save()


def tables(path):
    """A booktabs table (horizontal rules only) and a long ruled table that
    breaks across pages and repeats its header row."""
    ss = getSampleStyleSheet()
    body = ParagraphStyle("tbody", parent=ss["BodyText"], fontName="Times-Roman", fontSize=11, leading=14)
    head = ParagraphStyle("thead", parent=ss["Heading2"], fontName="Helvetica-Bold", fontSize=14, leading=18)
    doc = SimpleDocTemplate(path, pagesize=letter, leftMargin=72, rightMargin=72, topMargin=72, bottomMargin=72)
    story = [Paragraph("Results", head),
             Paragraph("Table 1 summarises the measurements. It uses the booktabs style with three horizontal "
                       "rules and no vertical lines.", body), Spacer(1, 10)]
    data = [["Method", "Accuracy", "Recall", "F1", "Time (s)"],
            ["Baseline", "0.812", "0.774", "0.792", "12.4"],
            ["Variant A", "0.845", "0.801", "0.822", "14.9"],
            ["Variant B", "0.861", "0.836", "0.848", "18.2"],
            ["Ours", "0.903", "0.889", "0.896", "16.7"]]
    t = Table(data, colWidths=[110, 70, 70, 70, 70])
    t.setStyle(TableStyle([
        ("FONT", (0, 0), (-1, 0), "Times-Bold", 10.5),
        ("FONT", (0, 1), (-1, -1), "Times-Roman", 10.5),
        ("ALIGN", (1, 0), (-1, -1), "RIGHT"),
        ("LINEABOVE", (0, 0), (-1, 0), 1.0, colors.black),
        ("LINEBELOW", (0, 0), (-1, 0), 0.5, colors.black),
        ("LINEBELOW", (0, -1), (-1, -1), 1.0, colors.black),
    ]))
    story += [t, Spacer(1, 18),
              Paragraph("The inventory below is long enough to continue on the next page, where its header row is "
                        "repeated.", body), Spacer(1, 10)]
    rows = [["Item", "Description", "Qty", "Price"]]
    for i in range(1, 46):
        rows.append([f"A-{i:03d}", f"Component number {i}", str((i * 7) % 23 + 1), f"{(i * 3.25):.2f}"])
    t = Table(rows, colWidths=[70, 220, 50, 70], repeatRows=1)
    t.setStyle(TableStyle([
        ("FONT", (0, 0), (-1, 0), "Helvetica-Bold", 10),
        ("FONT", (0, 1), (-1, -1), "Helvetica", 10),
        ("BACKGROUND", (0, 0), (-1, 0), colors.HexColor("#D9E2F3")),
        ("GRID", (0, 0), (-1, -1), 0.5, colors.grey),
        ("ALIGN", (2, 0), (-1, -1), "RIGHT"),
    ]))
    story += [t, Spacer(1, 12), Paragraph("End of the inventory.", body)]
    doc.build(story)


def annotated(path, workdir):
    """Outline, a table of contents with dot leaders and internal links,
    review annotations (note, highlight, rectangle), form fields and a simple
    vector bar chart."""
    w, h = letter
    tmp = os.path.join(workdir, "annotated-base.pdf")
    c = canvas.Canvas(tmp, pagesize=letter)
    sections = [("1 Introduction", 0, 2), ("2 Methods", 0, 2), ("2.1 Data collection", 1, 3), ("3 Results", 0, 3)]
    # Page 1: table of contents.
    c.setFont("Helvetica-Bold", 20)
    c.drawString(72, h - 90, "Contents")
    y = h - 130
    for i, (title, level, page) in enumerate(sections):
        x = 72 + 18 * level
        c.setFont("Times-Roman", 12)
        c.drawString(x, y, title)
        tw = c.stringWidth(title, "Times-Roman", 12)
        c.drawRightString(w - 72, y, str(page))
        dots_x0, dots_x1 = x + tw + 6, w - 72 - c.stringWidth(str(page), "Times-Roman", 12) - 6
        dot = c.stringWidth(". ", "Times-Roman", 12)
        c.drawString(dots_x0, y, ". " * int((dots_x1 - dots_x0) / dot))
        c.linkRect("", f"sec{i}", (x, y - 3, w - 72, y + 12), relative=0)
        y -= 22
    c.setFont("Times-Roman", 11)
    c.drawString(72, y - 20, "This report shows how review features of a PDF are carried into Word.")
    c.showPage()

    def heading(i, y):
        title, level, _ = sections[i]
        c.bookmarkHorizontal(f"sec{i}", 0, y + 20)
        c.addOutlineEntry(title, f"sec{i}", level=level)
        c.setFont("Helvetica-Bold", 16 if level == 0 else 13)
        c.drawString(72, y, title)

    def para(lines, y, size=11):
        c.setFont("Times-Roman", size)
        for line in lines:
            c.drawString(72, y, line)
            y -= size * 1.3
        return y

    # Page 2: two sections, a highlighted phrase and a sticky note.
    heading(0, h - 90)
    lines = ["The introduction explains the purpose of the study and the questions it answers.",
             "An important finding is highlighted by the reviewer in this sentence of the text.",
             "The remaining lines give context for the methods that follow in the next section."]
    para(lines, h - 120)
    phrase = "important finding"
    x0 = 72 + c.stringWidth("An ", "Times-Roman", 11)
    x1 = x0 + c.stringWidth(phrase, "Times-Roman", 11)
    yb = h - 120 - 11 * 1.3
    c.highlightAnnotation("Is this supported by the data?", (x0, yb - 3, x1, yb + 10),
                          QuadPoints=[x0, yb + 10, x1, yb + 10, x0, yb - 3, x1, yb - 3], Color=[1, 1, 0], T="(Reviewer)")
    heading(1, h - 220)
    para(["Measurements were taken every hour over a period of four weeks in three locations.",
          "Each location used the same instruments, calibrated before the start of the study."], h - 250)
    c.textAnnotation("Please add the instrument model.", Rect=(w - 100, h - 262, w - 80, h - 242), relative=0, T="(Editor)")
    c.showPage()

    # Page 3: data section with a bar chart, results and a form.
    heading(2, h - 90)
    para(["The chart summarises the number of samples collected in each week of the study."], h - 120)
    ox, oy = 110, h - 330
    c.setStrokeColorRGB(0, 0, 0)
    c.setLineWidth(1)
    c.line(ox, oy, ox + 300, oy)
    c.line(ox, oy, ox, oy + 170)
    for k, (val, col) in enumerate([(120, (0.27, 0.45, 0.77)), (150, (0.93, 0.49, 0.19)), (90, (0.44, 0.68, 0.28)), (160, (0.6, 0.6, 0.6))]):
        c.setFillColorRGB(*col)
        c.rect(ox + 20 + k * 70, oy, 45, val, stroke=0, fill=1)
        c.setFillColorRGB(0, 0, 0)
        c.setFont("Helvetica", 9)
        c.drawCentredString(ox + 42 + k * 70, oy - 12, f"Week {k + 1}")
    c.setFont("Helvetica", 9)
    for v in (0, 50, 100, 150):
        c.drawRightString(ox - 4, oy + v - 3, str(v))
    heading(3, h - 400)
    para(["Please fill in the form below to receive the full data set."], h - 430)
    c.setFont("Times-Roman", 11)
    c.drawString(72, h - 470, "Name:")
    c.acroForm.textfield(name="name", value="Ada Lovelace", x=130, y=h - 476, width=200, height=18, borderWidth=0.5, fontSize=10)
    c.drawString(72, h - 500, "Subscribe:")
    c.acroForm.checkbox(name="subscribe", checked=True, x=130, y=h - 504, size=12)
    c.drawString(72, h - 530, "Country:")
    c.acroForm.choice(name="country", value="Norway", options=["Denmark", "Norway", "Sweden"], x=130, y=h - 536, width=120, height=18, fontSize=10)
    c.showPage()
    c.save()

    # A rectangle drawn by the reviewer (graphic annotation) on page 3.
    from pypdf import PdfReader, PdfWriter
    from pypdf.annotations import Rectangle
    reader = PdfReader(tmp)
    writer = PdfWriter(clone_from=reader)
    rect = Rectangle(rect=(100, h - 345, 430, h - 140))
    rect[NameObject("/C")] = ArrayObject([FloatObject(1), FloatObject(0), FloatObject(0)])
    rect[NameObject("/Contents")] = TextStringObject("Check the week 3 value.")
    rect[NameObject("/T")] = TextStringObject("Reviewer")
    writer.add_annotation(page_number=2, annotation=rect)
    with open(path, "wb") as f:
        writer.write(f)
    os.remove(tmp)


def markup(path, workdir):
    """Review marks in four colours over a paragraph (a green highlight with
    a comment, a red underline, a blue squiggly line, a red strike-out) and a
    free-text box (blue text on pale yellow with a blue border), each with an
    appearance stream so every viewer draws it."""
    from pypdf import PdfReader, PdfWriter
    from pypdf.annotations import FreeText
    from pypdf.generic import DecodedStreamObject, DictionaryObject, NumberObject
    w, h = letter
    tmp = os.path.join(workdir, "markup-base.pdf")
    c = canvas.Canvas(tmp, pagesize=letter)
    c.setTitle("Review marks")
    c.setFont("Helvetica-Bold", 16)
    c.drawString(72, h - 90, "Quarterly note")
    lines = ["Revenue grew by twelve percent this quarter.",
             "Costs were flat compared with last year.",
             "The forecast assumes stable exchange rates.",
             "Hiring will pause until the autumn."]
    size, y0 = 12, h - 130
    c.setFont("Helvetica", size)
    for i, line in enumerate(lines):
        c.drawString(72, y0 - 22 * i, line)
    c.showPage()
    c.save()

    reader = PdfReader(tmp)
    writer = PdfWriter(clone_from=reader)

    def span(i, words):
        line = lines[i]
        x0 = 72 + c.stringWidth(line[:line.index(words)], "Helvetica", size)
        x1 = x0 + c.stringWidth(words, "Helvetica", size)
        y = y0 - 22 * i
        return x0, y - 3, x1, y + size - 1

    def appearance(box, ops, blend=False):
        x0, y0_, x1, y1 = box
        s = DecodedStreamObject()
        s.set_data(ops.encode())
        res = DictionaryObject()
        if blend:
            res[NameObject("/ExtGState")] = DictionaryObject({NameObject("/M"): DictionaryObject({NameObject("/BM"): NameObject("/Multiply")})})
        s.update({NameObject("/Type"): NameObject("/XObject"), NameObject("/Subtype"): NameObject("/Form"),
                  NameObject("/BBox"): ArrayObject([FloatObject(v) for v in (x0, y0_, x1, y1)]), NameObject("/Resources"): res})
        return DictionaryObject({NameObject("/N"): writer._add_object(s)})

    def mark(kind, box, color, ops, contents=None, blend=False):
        x0, y0_, x1, y1 = box
        a = DictionaryObject({
            NameObject("/Type"): NameObject("/Annot"), NameObject("/Subtype"): NameObject(kind),
            NameObject("/Rect"): ArrayObject([FloatObject(v) for v in box]),
            NameObject("/QuadPoints"): ArrayObject([FloatObject(v) for v in (x0, y1, x1, y1, x0, y0_, x1, y0_)]),
            NameObject("/C"): ArrayObject([FloatObject(v) for v in color]),
            NameObject("/F"): NumberObject(4), NameObject("/T"): TextStringObject("Reviewer"),
            NameObject("/AP"): appearance(box, ops, blend)})
        if contents:
            a[NameObject("/Contents")] = TextStringObject(contents)
        writer.add_annotation(page_number=0, annotation=a)

    rgb = lambda col: " ".join(f"{v:g}" for v in col)
    green, red, blue = (0.55, 0.9, 0.45), (0.85, 0.1, 0.1), (0.1, 0.3, 0.85)
    b = span(0, "twelve percent")
    mark("/Highlight", b, green, f"/M gs {rgb(green)} rg {b[0]:.2f} {b[1]:.2f} {b[2] - b[0]:.2f} {b[3] - b[1]:.2f} re f", "Which markets?", blend=True)
    b = span(1, "flat")
    mark("/Underline", b, red, f"{rgb(red)} RG 1 w {b[0]:.2f} {b[1] + 1.5:.2f} m {b[2]:.2f} {b[1] + 1.5:.2f} l S")
    b = span(2, "stable exchange rates")
    wave = " ".join(f"{b[0] + 2 * k:.2f} {b[1] + (2 if k % 2 else 0.5):.2f} l" for k in range(1, int((b[2] - b[0]) / 2) + 1))
    mark("/Squiggly", b, blue, f"{rgb(blue)} RG 0.8 w {b[0]:.2f} {b[1] + 0.5:.2f} m {wave} S")
    b = span(3, "pause")
    mid = (b[1] + b[3]) / 2
    mark("/StrikeOut", b, red, f"{rgb(red)} RG 1 w {b[0]:.2f} {mid:.2f} m {b[2]:.2f} {mid:.2f} l S")

    # The free-text box as pypdf writes it (text style in /DS, background in
    # /C), with a drawn appearance.
    box = (340, h - 205, 530, h - 160)
    note = FreeText(text="Check these figures with the finance team.", rect=box, font="Helvetica", font_size="11pt",
                    font_color="1f3a93", border_color="1f3a93", background_color="fff7cc")
    note[NameObject("/BS")] = DictionaryObject({NameObject("/W"): NumberObject(1)})
    note[NameObject("/T")] = TextStringObject("Reviewer")
    font = DictionaryObject({NameObject("/Type"): NameObject("/Font"), NameObject("/Subtype"): NameObject("/Type1"),
                             NameObject("/BaseFont"): NameObject("/Helvetica"), NameObject("/Encoding"): NameObject("/WinAnsiEncoding")})
    ap = DecodedStreamObject()
    ap.set_data((f"1 0.969 0.8 rg 0.122 0.227 0.576 RG 1 w {box[0] + 0.5} {box[1] + 0.5} {box[2] - box[0] - 1} {box[3] - box[1] - 1} re B "
                 f"BT /Helv 11 Tf 0.122 0.227 0.576 rg {box[0] + 4} {box[3] - 15} Td (Check these figures with the) Tj 0 -13 Td (finance team.) Tj ET").encode())
    ap.update({NameObject("/Type"): NameObject("/XObject"), NameObject("/Subtype"): NameObject("/Form"),
               NameObject("/BBox"): ArrayObject([FloatObject(v) for v in box]),
               NameObject("/Resources"): DictionaryObject({NameObject("/Font"): DictionaryObject({NameObject("/Helv"): writer._add_object(font)})})})
    note[NameObject("/AP")] = DictionaryObject({NameObject("/N"): writer._add_object(ap)})
    writer.add_annotation(page_number=0, annotation=note)
    with open(path, "wb") as f:
        writer.write(f)
    os.remove(tmp)


def book(path):
    """A small two-sided book (A5, seven pages, two chapters) whose running
    heads change: even pages carry the page number outside and the chapter
    title in capitals, odd pages the current section and the page number;
    chapter openings have no head. The outline gives the heading levels."""
    from reportlab.lib.pagesizes import A5
    from reportlab.lib.utils import simpleSplit
    w, h = A5
    left, right = 54, w - 54
    words = ("survey station tide gauge reading benchmark level datum record season crew instrument "
             "coast river valley ridge line error margin method value table chart week month").split()

    def sentences(seed, n):
        out = []
        for k in range(n):
            a = [words[(seed * 7 + k * 5 + j * 3) % len(words)] for j in range(9)]
            out.append(f"The {a[0]} {a[1]} was checked against the {a[2]} {a[3]}, and each {a[4]} "
                       f"of the {a[5]} kept its {a[6]} within the {a[7]} {a[8]}.")
        return " ".join(out)

    # (page, kind, text): kind 1 = chapter, 2 = section, 0 = paragraph.
    content = {
        1: [(1, "Early Measurements"), (0, sentences(1, 3)), (2, "Instruments"), (0, sentences(2, 5))],
        2: [(0, sentences(3, 4)), (2, "Field Work"), (0, sentences(4, 5))],
        3: [(0, sentences(5, 3)), (2, "Calibration"), (0, sentences(6, 5))],
        4: [(0, sentences(7, 9))],
        5: [(1, "Later Surveys"), (0, sentences(8, 3)), (2, "Coastal Sites"), (0, sentences(9, 5))],
        6: [(0, sentences(10, 9))],
        7: [(0, sentences(11, 3)), (2, "Inland Sites"), (0, sentences(12, 5))],
    }
    c = canvas.Canvas(path, pagesize=A5)
    c.setTitle("Survey notes")
    chapter, section = None, None
    for n in range(1, 8):
        items = content[n]
        # Marks as LaTeX's book class sets them: the chapter (in capitals) on
        # even pages, the first section started on the page (or the current
        # one) on odd pages.
        if any(k == 1 for k, _ in items):
            chapter = next(t for k, t in items if k == 1)
        first_section = next((t for k, t in items if k == 2), None)
        head_section = first_section or section
        if not any(k == 1 for k, _ in items):
            c.setLineWidth(0.4)
            c.line(left, h - 48, right, h - 48)
            if n % 2 == 0:
                c.setFont("Times-Roman", 9)
                c.drawString(left, h - 42, str(n))
                c.setFont("Times-Italic", 9)
                c.drawRightString(right, h - 42, chapter.upper())
            else:
                c.setFont("Times-Italic", 9)
                c.drawString(left, h - 42, head_section)
                c.setFont("Times-Roman", 9)
                c.drawRightString(right, h - 42, str(n))
        y = h - 80
        for kind, text in items:
            if kind == 1:
                y -= 30
                c.setFont("Times-Bold", 20)
                c.drawString(left, y, text)
                c.bookmarkPage(f"ch{n}", fit="XYZ", top=y + 24)
                c.addOutlineEntry(text, f"ch{n}", level=0)
                y -= 30
            elif kind == 2:
                y -= 8
                c.setFont("Times-Bold", 13)
                c.drawString(left, y, text)
                key = f"s{n}{text[:3]}"
                c.bookmarkPage(key, fit="XYZ", top=y + 16)
                c.addOutlineEntry(text, key, level=1)
                section = text
                y -= 20
            else:
                c.setFont("Times-Roman", 10.5)
                for line in simpleSplit(text, "Times-Roman", 10.5, right - left):
                    c.drawString(left, y, line)
                    y -= 13.5
                y -= 6
        c.showPage()
    c.save()


def rtl_lists(path):
    """Right-to-left lists drawn as such documents are: the marker at the
    right margin, the item text indented from it (wrapped lines too). A
    Hebrew numbered list with a nested Hebrew-letter list, an Arabic bullet
    list and an Arabic-letter list, between ordinary paragraphs."""
    try:
        from bidi.algorithm import get_display
        import arabic_reshaper
    except ImportError:
        print("python-bidi / arabic-reshaper not installed; skipping rtl-lists.pdf")
        return
    from reportlab.pdfbase import pdfmetrics
    from reportlab.pdfbase.ttfonts import TTFont as RLTTFont
    font_path = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
    if not os.path.exists(font_path):
        print("DejaVu Sans not installed; skipping rtl-lists.pdf")
        return
    pdfmetrics.registerFont(RLTTFont("DejaVuSans", font_path))
    c = canvas.Canvas(path, pagesize=A4)
    c.setTitle("RTL lists")
    w, h = A4
    right, left = w - 72, 72
    size, leading = 12, 17
    y = h - 90

    def visual(text):
        return get_display(arabic_reshaper.reshape(text), base_dir="R")

    def lines_of(text, width):
        out, line = [], []
        for word in text.split():
            cand = " ".join(line + [word])
            if c.stringWidth(visual(cand), "DejaVuSans", size) > width and line:
                out.append(" ".join(line))
                line = [word]
            else:
                line.append(word)
        out.append(" ".join(line))
        return out

    def para(text, fsize=size):
        nonlocal y
        c.setFont("DejaVuSans", fsize)
        for ln in lines_of(text, right - left):
            c.drawRightString(right, y, visual(ln))
            y -= leading
        y -= 8

    def item(marker, text, level=0):
        nonlocal y
        indent = 22 + 22 * level
        c.setFont("DejaVuSans", size)
        c.drawRightString(right - 22 * level, y, visual(marker))
        for ln in lines_of(text, right - indent - left):
            c.drawRightString(right - indent, y, visual(ln))
            y -= leading

    para("רשימות בעברית", 18)
    para("לפני היציאה לסקר יש להכין את הציוד הבא ולבדוק אותו.")
    item("1.", "מכשיר מדידה מכויל")
    item("2.", "מפות של האזור כולו, מודפסות בקנה מידה גדול כדי שאפשר יהיה לסמן עליהן את הנקודות")
    item("א.", "מפה של החוף", 1)
    item("ב.", "מפה של העמק", 1)
    item("3.", "יומן שדה ועפרונות")
    y -= 8
    para("אחרי הסקר יש להחזיר את הציוד למחסן.")
    para("قوائم بالعربية", 18)
    item("•", "جهاز قياس")
    item("•", "خرائط المنطقة")
    item("•", "دفتر ملاحظات")
    y -= 8
    para("ثم نتبع الخطوات التالية بالترتيب.")
    item("أ.", "نقيس الارتفاع")
    item("ب.", "نسجل القراءة")
    item("ت.", "نراجع النتائج مع الفريق")
    c.showPage()
    c.save()


def vertical(path):
    """Japanese written vertically: a page of two paragraphs set down
    columns from the right (IPA Gothic, Identity-V, punctuation in its
    vertical forms) under a heading written across. The font is a subset
    embedded with the vertical forms it has."""
    try:
        from fontTools import subset
        from fontTools.ttLib import TTFont
    except ImportError:
        print("fonttools not installed; skipping vertical.pdf")
        return
    import io
    import zlib
    font_path = "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf"
    if not os.path.exists(font_path):
        print("IPA Gothic not installed; skipping vertical.pdf")
        return
    heading = "川沿いの四季"
    paragraphs = [
        "\u3000春になると、川沿いの桜が一斉に咲き始める。朝早く散歩に出ると、花びらが水面に浮かび、ゆっくりと下流へ流れていく。町の人々はその景色を楽しみに、毎年この季節を待っている。",
        "\u3000夏には祭りがあり、夜遅くまで太鼓の音が聞こえる。子どもたちは浴衣を着て、屋台の明かりの間を走り回る。",
    ]
    per, size, pitch = 26, 14, 24
    no_start = "、。」）ー"

    def columns(text):
        out, i = [], 0
        while i < len(text):
            end = min(i + per, len(text))
            while end < len(text) and text[end] in no_start:
                end += 1
            out.append(text[i:end])
            i = end
        return out

    used = set(heading + "".join(paragraphs))
    opts = subset.Options()
    opts.layout_features = ["vert", "vrt2"]
    opts.name_IDs = ["*"]
    opts.notdef_outline = True
    sub = subset.Subsetter(opts)
    font = TTFont(font_path)
    sub.populate(unicodes=[ord(c) for c in used])
    sub.subset(font)
    cmap = font.getBestCmap()
    vert = {}
    gsub = font["GSUB"].table if "GSUB" in font else None
    if gsub:
        for rec in gsub.FeatureList.FeatureRecord:
            if rec.FeatureTag in ("vert", "vrt2"):
                for li in rec.Feature.LookupListIndex:
                    for st in gsub.LookupList.Lookup[li].SubTable:
                        vert.update(getattr(st, "mapping", {}) or {})
    gid = font.getGlyphID
    buf = io.BytesIO()
    font.save(buf)
    data = buf.getvalue()
    upem = font["head"].unitsPerEm
    hmtx = font["hmtx"]

    def codes(text, vertical):
        out, uni = "", {}
        for c in text:
            name = cmap[ord(c)]
            if vertical:
                name = vert.get(name, name)
            g = gid(name)
            uni[g] = c
            out += "%04X" % g
        return out, uni

    content, tounicode = [], {}
    w, h = 595, 842
    t, u = codes(heading, False)
    tounicode.update(u)
    content.append("BT /FH 20 Tf 72 780 Td <%s> Tj ET" % t)
    x, top = w - 72 - size / 2, 720
    for para in paragraphs:
        for col in columns(para):
            t, u = codes(col, True)
            tounicode.update(u)
            content.append("BT /FV %d Tf %.2f %d Td <%s> Tj ET" % (size, x, top, t))
            x -= pitch
    stream = "\n".join(content).encode()
    widths = " ".join("%d [%d]" % (g, round(hmtx[font.getGlyphOrder()[g]][0] * 1000 / upem)) for g in sorted(tounicode))
    cmap_text = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /U def 1 begincodespacerange <0000> <FFFF> endcodespacerange\n"
    cmap_text += "%d beginbfchar\n" % len(tounicode)
    cmap_text += "".join("<%04X> <%04X>\n" % (g, ord(c)) for g, c in sorted(tounicode.items()))
    cmap_text += "endbfchar endcmap CMapName currentdict /CMap defineresource pop end end"
    objs = []

    def add(body):
        objs.append(body)
        return len(objs)

    def stream_obj(raw, extra=""):
        z = zlib.compress(raw)
        return b"<< /Length %d /Filter /FlateDecode %s >>\nstream\n" % (len(z), extra.encode()) + z + b"\nendstream"

    ff = add(stream_obj(data, "/Length1 %d" % len(data)))
    fd = add(b"<< /Type /FontDescriptor /FontName /AAAAAA+IPAGothic /Flags 4 /FontBBox [0 -141 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 /FontFile2 %d 0 R >>" % ff)
    cid = add(b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /AAAAAA+IPAGothic /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor %d 0 R /CIDToGIDMap /Identity /DW 1000 /W [%s] >>" % (fd, widths.encode()))
    tu = add(stream_obj(cmap_text.encode()))
    fv = add(b"<< /Type /Font /Subtype /Type0 /BaseFont /AAAAAA+IPAGothic /Encoding /Identity-V /DescendantFonts [%d 0 R] /ToUnicode %d 0 R >>" % (cid, tu))
    fh = add(b"<< /Type /Font /Subtype /Type0 /BaseFont /AAAAAA+IPAGothic /Encoding /Identity-H /DescendantFonts [%d 0 R] /ToUnicode %d 0 R >>" % (cid, tu))
    cs = add(stream_obj(stream))
    pages = len(objs) + 2
    page = add(b"<< /Type /Page /Parent %d 0 R /MediaBox [0 0 %d %d] /Contents %d 0 R /Resources << /Font << /FV %d 0 R /FH %d 0 R >> >> >>" % (pages, w, h, cs, fv, fh))
    add(b"<< /Type /Pages /Kids [%d 0 R] /Count 1 >>" % page)
    catalog = add(b"<< /Type /Catalog /Pages %d 0 R /Lang (ja) >>" % pages)
    info = add(b"<< /Title (Vertical writing) /Producer (make_test_pdfs.py) >>")
    out = io.BytesIO()
    out.write(b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, body in enumerate(objs, 1):
        offsets.append(out.tell())
        out.write(b"%d 0 obj\n" % i + body + b"\nendobj\n")
    xref = out.tell()
    out.write(b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1))
    for o in offsets:
        out.write(b"%010d 00000 n \n" % o)
    out.write(b"trailer\n<< /Size %d /Root %d 0 R /Info %d 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, catalog, info, xref))
    with open(path, "wb") as f:
        f.write(out.getvalue())


def scanned(src_pdf, path, workdir):
    if not shutil.which("pdftoppm"):
        print("pdftoppm not found; skipping scanned.pdf")
        return
    stem = "scan-" + os.path.splitext(os.path.basename(src_pdf))[0]
    prefix = os.path.join(workdir, stem)
    subprocess.run(["pdftoppm", "-r", "200", "-f", "1", "-l", "1", "-png", src_pdf, prefix], check=True)
    png = [f for f in os.listdir(workdir) if f.startswith(stem) and f.endswith(".png")][0]
    c = canvas.Canvas(path, pagesize=A4)
    c.drawImage(os.path.join(workdir, png), 0, 0, width=A4[0], height=A4[1])
    c.showPage()
    c.save()


def scanned_bw(src_pdf, path, workdir):
    """A black-and-white scan: one 1-bit picture (CCITT G4, as office
    scanners make them), whose PDFium rendering can differ from its stored
    size by a pixel or two."""
    if not shutil.which("pdftoppm"):
        print("pdftoppm not found; skipping scanned-bw.pdf")
        return
    from PIL import Image
    prefix = os.path.join(workdir, "scan-bw")
    subprocess.run(["pdftoppm", "-r", "200", "-f", "1", "-l", "1", "-singlefile", "-gray", "-png", src_pdf, prefix], check=True)
    img = Image.open(prefix + ".png").convert("L")
    img.point(lambda v: 255 if v > 150 else 0).convert("1").save(path, "PDF", resolution=200.0)


def signed(path, workdir):
    """A letter with a pen signature, a handwritten margin note and a red
    rubber stamp: scanned, these stay pictures, not text."""
    import math
    import random
    src = os.path.join(workdir, "signed-src.pdf")
    c = canvas.Canvas(src, pagesize=A4)
    w, h = A4
    c.setFont("Times-Roman", 12)
    y = h - 90
    for line in ["Northwind Trading Ltd", "14 Harbour Street", "Bristol BS1 4QA", "", "3 March 2025", "",
                 "Dear Ms Patel,", "",
                 "Thank you for your order of 28 February. We confirm that the goods will be",
                 "delivered to your warehouse on 12 March, and that the invoice will follow",
                 "by post. Please do not hesitate to contact us with any questions.", "",
                 "Yours sincerely,"]:
        c.drawString(72, y, line)
        y -= 17
    # The signature: one stroke of loops in blue-black ink.
    rnd = random.Random(7)
    c.setStrokeColorRGB(0.08, 0.12, 0.45)
    c.setLineWidth(1.6)
    c.setLineCap(1)
    c.setLineJoin(1)
    p = c.beginPath()
    x0, y0 = 80, y - 30
    p.moveTo(x0, y0)
    x = x0
    for k in range(9):
        a = rnd.uniform(10, 22)
        p.curveTo(x + 4, y0 + a, x + 14, y0 + a, x + 12, y0 - 2)
        p.curveTo(x + 10, y0 - rnd.uniform(4, 12), x + 16, y0 - 6, x + 19, y0 + 1)
        x += 17
    p.curveTo(x + 20, y0 + 10, x + 40, y0 - 8, x0 - 6, y0 - 14)
    c.drawPath(p, stroke=1, fill=0)
    c.setFillColorRGB(0, 0, 0)
    c.setFont("Times-Roman", 12)
    c.drawString(72, y - 62, "James Whitfield, Sales Director")
    # A note in the margin, in pencil-grey loops.
    c.setStrokeColorRGB(0.25, 0.25, 0.3)
    c.setLineWidth(1.1)
    for row in range(2):
        p = c.beginPath()
        bx, by = 400, h - 130 - row * 22
        p.moveTo(bx, by)
        for k in range(8):
            t = rnd.uniform(6, 11)
            p.curveTo(bx + 2, by + t, bx + 8, by + t, bx + 7, by)
            p.curveTo(bx + 6, by - 3, bx + 10, by - 3, bx + 12, by + 1)
            bx += 12
        c.drawPath(p, stroke=1, fill=0)
    # The stamp: a red frame, turned, with its words.
    c.saveState()
    c.translate(400, y - 40)
    c.rotate(14)
    c.setStrokeColorRGB(0.8, 0.1, 0.12)
    c.setFillColorRGB(0.8, 0.1, 0.12)
    c.setLineWidth(2.5)
    c.roundRect(-70, -26, 140, 52, 6, stroke=1, fill=0)
    c.setLineWidth(1)
    c.roundRect(-65, -21, 130, 42, 4, stroke=1, fill=0)
    c.setFont("Helvetica-Bold", 16)
    c.drawCentredString(0, 2, "RECEIVED")
    c.setFont("Helvetica-Bold", 9)
    c.drawCentredString(0, -13, "05 MAR 2025")
    c.restoreState()
    c.setFillColorRGB(0, 0, 0)
    c.setFont("Times-Roman", 12)
    y -= 110
    for line in ["Enclosure: delivery schedule", "cc: Accounts department"]:
        c.drawString(72, y, line)
        y -= 17
    c.showPage()
    c.save()
    scanned(src, path, workdir)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "."
    os.makedirs(out, exist_ok=True)
    logo = os.path.join(out, "logo.png")
    make_logo(logo)
    report(os.path.join(out, "report.pdf"), logo)
    two_columns(os.path.join(out, "twocol.pdf"))
    invoice(os.path.join(out, "invoice.pdf"))
    font_widths(os.path.join(out, "fonts.pdf"))
    embedded_font(os.path.join(out, "embedded.pdf"), out)
    scanned(os.path.join(out, "report.pdf"), os.path.join(out, "scanned.pdf"), out)
    typography(os.path.join(out, "typography.pdf"))
    rtl(os.path.join(out, "rtl.pdf"))
    rotated(os.path.join(out, "rotated.pdf"))
    structure(os.path.join(out, "structure.pdf"))
    tables(os.path.join(out, "tables.pdf"))
    annotated(os.path.join(out, "annotated.pdf"), out)
    markup(os.path.join(out, "markup.pdf"), out)
    book(os.path.join(out, "book.pdf"))
    rtl_office(os.path.join(out, "rtl-office.pdf"), out)
    rtl_lists(os.path.join(out, "rtl-lists.pdf"))
    vertical(os.path.join(out, "vertical.pdf"))
    scanned(os.path.join(out, "typography.pdf"), os.path.join(out, "typography-scan.pdf"), out)
    signed(os.path.join(out, "signed.pdf"), out)
    scanned_bw(os.path.join(out, "report.pdf"), os.path.join(out, "scanned-bw.pdf"), out)
    print("written to", out)


if __name__ == "__main__":
    main()
