//! Illustrator and EPS files: where each goes (a PDF-compatible .ai to the PDF reader, an EPS
//! to the preview picture saved in it) and the parts read in plain Rust (the DOS EPS header,
//! an EPSI preview). Decoding a TIFF preview and drawing a PDF are Windows' job.

mod support;

use qlite::documents::{
    self,
    eps::{DosHeader, Epsi},
    image::Source,
    Color, Document, FixedMeasure, Item, OpenContext, Size, Viewport,
};
use support::TempDir;

fn open(p: &std::path::Path) -> Box<dyn Document> {
    documents::open(p, &OpenContext::default())
}

/// A 4 by 2 EPSI preview, 1 bit deep: top row black, white, black, white; bottom row white.
const EPSI: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 4 2\n%%EndComments\n%%BeginPreview: 4 2 1 2\n% A0\n% 00\n%%EndPreview\nshowpage\n";

#[test]
fn ai_and_eps_files_have_their_format() {
    for name in ["logo.ai", "logo.eps", "LOGO.EPS", "logo.epsf", "logo.epsi"] {
        assert_eq!(documents::format_for(std::path::Path::new(name)).map(|f| f.name), Some("eps"), "{name}");
    }
}

#[test]
fn a_dos_eps_header_says_where_the_tiff_preview_is() {
    let mut h = vec![0xC5, 0xD0, 0xD3, 0xC6];
    for v in [30u32, 1000, 0, 0, 1030, 5000] {
        h.extend_from_slice(&v.to_le_bytes());
    }
    h.extend_from_slice(&[0xFF, 0xFF]);
    assert_eq!(DosHeader::parse(&h), Some(DosHeader { ps: (30, 1000), wmf: (0, 0), tiff: (1030, 5000) }));
    assert_eq!(DosHeader::parse(b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 1 1\n"), None);
}

#[test]
fn an_epsi_preview_is_read_with_zero_as_white() {
    let mut e = Epsi::find(EPSI.as_bytes()).expect("preview");
    assert_eq!(e.size(), Size { width: 4, height: 2 });
    let b = e.decode(Size { width: 4, height: 2 }, Color::WHITE).unwrap();
    let grey: Vec<u8> = b.bgrx.chunks_exact(4).map(|p| p[0]).collect();
    assert_eq!(grey, vec![0, 255, 0, 255, 255, 255, 255, 255]);
}

#[test]
fn an_epsi_preview_cut_short_is_not_shown() {
    assert!(Epsi::find(b"%%BeginPreview: 100 100 1 100\n% FF\n%%EndPreview\n").is_none());
    assert!(Epsi::find(b"%%BeginPreview: 100000 100000 1 1\n").is_none(), "absurd sizes are refused");
}

#[test]
fn an_eps_with_an_epsi_preview_shows_it_filling_the_window() {
    let dir = TempDir::new("eps-epsi");
    let p = dir.join("chart.eps");
    std::fs::write(&p, EPSI).unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "image");
    let f = doc.view(&Viewport::new(800, 600), &FixedMeasure);
    let shown = f.items.iter().find_map(|i| match i {
        Item::Bitmap { rect, .. } => Some(*rect),
        _ => None,
    });
    let r = shown.expect("a picture");
    assert!(r.w > 400, "enlarged to the window like a drawing: {r:?}");
}

#[test]
fn an_eps_without_a_preview_says_why() {
    let dir = TempDir::new("eps-none");
    let p = dir.join("plain.eps");
    std::fs::write(&p, "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\nnewpath 0 0 moveto 10 10 lineto stroke\n").unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.kind(), "file-card");
    let t = doc.view(&Viewport::new(800, 600), &FixedMeasure).texts().join(" ");
    assert!(t.contains("no preview picture"), "{t}");
}

#[cfg(not(windows))]
#[test]
fn a_pdf_compatible_ai_goes_to_the_pdf_reader() {
    let dir = TempDir::new("ai-pdf");
    let p = dir.join("logo.ai");
    std::fs::write(&p, "%PDF-1.6\n%\u{e2}\u{e3}\n1 0 obj\n<<>>\nendobj\n").unwrap();
    let mut doc = open(&p);
    let t = doc.view(&Viewport::new(800, 600), &FixedMeasure).texts().join(" ");
    assert!(t.contains("pdfium"), "{t}");
}
