//! Writes the large files bench.ps1 -Scroll uses, so no sample file is ever committed:
//!
//!   make_bench_data <dir>   ->  <dir>\big.pdf, <dir>\big.csv, <dir>\big.log
//!
//! The output is deterministic, so the same build of this tool gives the same bytes on every
//! PC. Sizes are chosen to stress the scroll path while staying inside the Viewer's caps:
//! - big.pdf: 2,000 A4 pages, each with text, vector shapes and one shared photo-like image.
//! - big.csv: 4,000,000 records (~290 MB), under the grid's 5M-row cap, with some quoted
//!   fields holding commas and line breaks.
//! - big.log: ~500 MB of lines of mixed length, some long enough to wrap and a few tabs.

use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

fn main() -> std::io::Result<()> {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir)?;
    pdf(&dir.join("big.pdf"), 2_000)?;
    csv(&dir.join("big.csv"), 4_000_000)?;
    log(&dir.join("big.log"), 500 << 20)?;
    Ok(())
}

/// A tiny deterministic generator (xorshift), so the files are the same everywhere.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const WORDS: &[&str] = &[
    "preview", "window", "memory", "page", "render", "index", "scroll", "budget", "tile", "cache", "row",
    "column", "explorer", "file", "helper", "viewer", "paint", "frame", "document", "quick", "light",
];

fn sentence(r: &mut Rng, words: usize) -> String {
    let mut s = String::new();
    for i in 0..words {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(WORDS[r.below(WORDS.len() as u64) as usize]);
    }
    s
}

fn pdf(path: &Path, pages: usize) -> std::io::Result<()> {
    let mut out = BufWriter::new(File::create(path)?);
    let mut offsets: Vec<usize> = Vec::new();
    let mut pos = 0usize;
    let write = |out: &mut BufWriter<File>, bytes: &[u8], pos: &mut usize| -> std::io::Result<()> {
        out.write_all(bytes)?;
        *pos += bytes.len();
        Ok(())
    };
    write(&mut out, b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n", &mut pos)?;
    // Objects: 1 catalog, 2 pages, 3 font, 4 image, then (page, content) pairs.
    let page_id = |i: usize| 5 + 2 * i;
    let mut obj = |out: &mut BufWriter<File>, pos: &mut usize, id: usize, body: &[u8]| -> std::io::Result<()> {
        if offsets.len() < id {
            offsets.resize(id, 0);
        }
        offsets[id - 1] = *pos;
        write(out, format!("{id} 0 obj\n").as_bytes(), pos)?;
        write(out, body, pos)?;
        write(out, b"\nendobj\n", pos)
    };
    obj(&mut out, &mut pos, 1, b"<< /Type /Catalog /Pages 2 0 R >>")?;
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", page_id(i))).collect();
    obj(&mut out, &mut pos, 2, format!("<< /Type /Pages /Count {pages} /Kids [{kids}] >>").as_bytes())?;
    obj(&mut out, &mut pos, 3, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")?;
    // A 256x256 RGB gradient with noise, stored raw: pdfium decodes it on every render.
    let (iw, ih) = (256usize, 256usize);
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut px = Vec::with_capacity(iw * ih * 3);
    for y in 0..ih {
        for x in 0..iw {
            let n = r.below(32) as usize;
            px.extend([(x + n).min(255) as u8, (y + n).min(255) as u8, ((x + y) / 2) as u8]);
        }
    }
    let mut img = format!(
        "<< /Type /XObject /Subtype /Image /Width {iw} /Height {ih} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        px.len()
    )
    .into_bytes();
    img.extend(&px);
    img.extend(b"\nendstream");
    obj(&mut out, &mut pos, 4, &img)?;

    let mut r = Rng(0x1234_5678_9ABC_DEF1);
    for i in 0..pages {
        let mut c = String::new();
        // Vector shapes: a header band, a few boxes and lines.
        c.push_str("0.2 0.35 0.6 rg 36 790 523 30 re f\n");
        for _ in 0..6 {
            let (x, y, w, h) = (36 + r.below(400), 80 + r.below(600), 40 + r.below(120), 20 + r.below(80));
            c.push_str(&format!(
                "{:.2} {:.2} {:.2} rg {x} {y} {w} {h} re f\n",
                r.below(100) as f32 / 100.0,
                r.below(100) as f32 / 100.0,
                r.below(100) as f32 / 100.0
            ));
        }
        c.push_str("0 0 0 RG 0.5 w ");
        for k in 0..10 {
            c.push_str(&format!("36 {} m 559 {} l ", 100 + k * 60, 110 + k * 55));
        }
        c.push_str("S\n");
        // The shared image, every page.
        c.push_str("q 160 0 0 160 400 600 cm /Im0 Do Q\n");
        // Text: a title and ~45 lines of body.
        c.push_str(&format!("BT /F1 18 Tf 1 1 1 rg 44 798 Td (Page {} of {pages}) Tj ET\n", i + 1));
        c.push_str("BT /F1 10 Tf 0 0 0 rg 44 760 Td 13 TL\n");
        for _ in 0..45 {
            c.push_str(&format!("({}) '\n", sentence(&mut r, 12)));
        }
        c.push_str("ET\n");
        let content = page_id(i) + 1;
        obj(
            &mut out,
            &mut pos,
            page_id(i),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> /XObject << /Im0 4 0 R >> >> /Contents {content} 0 R >>"
            )
            .as_bytes(),
        )?;
        let mut body = format!("<< /Length {} >>\nstream\n", c.len()).into_bytes();
        body.extend(c.as_bytes());
        body.extend(b"\nendstream");
        obj(&mut out, &mut pos, content, &body)?;
    }
    let xref = pos;
    let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
    for o in &offsets {
        x.push_str(&format!("{o:010} 00000 n \n"));
    }
    x.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1));
    write(&mut out, x.as_bytes(), &mut pos)?;
    out.flush()
}

fn csv(path: &Path, records: usize) -> std::io::Result<()> {
    let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
    writeln!(out, "id,date,customer,city,amount,quantity,note")?;
    let mut r = Rng(0xC5C5_C5C5_1234_0001);
    let cities = ["London", "Leeds", "Glasgow", "Cardiff", "Belfast", "York", "Bristol"];
    for i in 1..records {
        let note = match r.below(50) {
            0 => format!("\"{}, with a comma\"", sentence(&mut r, 3)),
            1 => format!("\"two\nlines {}\"", r.below(1000)),
            2 => "\"said \"\"hello\"\"\"".to_string(),
            _ => {
                let n = 1 + r.below(6) as usize;
                sentence(&mut r, n)
            }
        };
        writeln!(
            out,
            "{i},2026-{:02}-{:02},{} {},{},{}.{:02},{},{note}",
            1 + r.below(12),
            1 + r.below(28),
            WORDS[r.below(WORDS.len() as u64) as usize],
            r.below(100_000),
            cities[r.below(cities.len() as u64) as usize],
            r.below(10_000),
            r.below(100),
            r.below(500),
        )?;
    }
    out.flush()
}

fn log(path: &Path, bytes: u64) -> std::io::Result<()> {
    let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
    let mut r = Rng(0x10C1_10C1_10C1_0001);
    let mut written = 0u64;
    let mut n = 0u64;
    while written < bytes {
        n += 1;
        // Mostly short lines; one in 20 long enough to wrap several rows; a few with tabs.
        let words = match r.below(20) {
            0 => 60 + r.below(200) as usize,
            _ => 4 + r.below(14) as usize,
        };
        let tab = if r.below(10) == 0 { "\t" } else { "" };
        let line = format!(
            "2026-11-30T{:02}:{:02}:{:02}.{:03} [{}] {tab}{} #{n}\r\n",
            r.below(24),
            r.below(60),
            r.below(60),
            r.below(1000),
            ["INFO", "WARN", "DEBUG", "ERROR"][r.below(4) as usize],
            sentence(&mut r, words)
        );
        out.write_all(line.as_bytes())?;
        written += line.len() as u64;
    }
    out.flush()
}
