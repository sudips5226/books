//! Makes a scan-like copy of a PDF: pictures of its pages, without text.
//!
//!     cargo run -p pdf2word-core --example scan -- in.pdf out.pdf
//!         [--dpi 150] [--skew DEGREES] [--turn PAGE=QUARTERS]… [--pages 1-3]
//!
//! `--skew` turns every page a little (counter-clockwise), as a crooked
//! scan; `--turn 2=1` scans page 2 sideways (quarter turns counter-clockwise).
//! For trying OCR features (searchable scans, editing scans).

use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut dpi, mut skew, mut turns, mut spec) = (150.0f32, 0.0f32, Vec::new(), None);
    let mut files = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--dpi" => dpi = args.next().and_then(|v| v.parse().ok()).expect("--dpi N"),
            "--skew" => skew = args.next().and_then(|v| v.parse().ok()).expect("--skew DEGREES"),
            "--turn" => {
                let v = args.next().expect("--turn PAGE=QUARTERS");
                let (p, q) = v.split_once('=').expect("--turn PAGE=QUARTERS");
                turns.push((p.parse::<usize>()?, q.parse::<u8>()?));
            }
            "--pages" => spec = args.next(),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let [input, output] = files.as_slice() else { anyhow::bail!("scan IN.pdf OUT.pdf [--dpi N] [--skew DEGREES] [--turn PAGE=QUARTERS] [--pages SPEC]") };
    let pdfium_path = std::env::var_os("PDFIUM_DYNAMIC_LIB_PATH").map(PathBuf::from);
    let pdfium = pdf2word_core::load_pdfium(pdfium_path.as_deref())?;
    let doc = pdfium.load_pdf_from_file(input, None).map_err(|e| anyhow::anyhow!("{e}"))?;
    let n = doc.pages().len() as usize;
    let pages = match &spec {
        Some(s) => pdf2word_core::parse_page_range(s, n)?,
        None => (0..n).collect(),
    };
    let mut images = Vec::new();
    for i in pages {
        let mut img = pdf2word_core::extract::render_page(&doc.pages().get(i as i32)?, dpi)?;
        if let Some((_, q)) = turns.iter().find(|(p, _)| *p == i + 1) {
            img = pdf2word_core::scan::quarter_turn(&img, *q);
        }
        if skew != 0.0 {
            img = pdf2word_core::scan::rotate(&img, skew);
        }
        images.push((img, dpi));
    }
    pdf2word_core::scan::image_pdf(&images, output)?;
    println!("{} page(s) written to {}", images.len(), output.display());
    Ok(())
}
