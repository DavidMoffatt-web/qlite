//! The `--bench-scroll` script without a window, for comparing builds on any OS:
//!
//!   scroll_bench <file>... [--runs N] [--min]
//!
//! Prints the median (or with --min, the fastest) End and 20-Page-Up times per file, measured with the platform-free
//! fixed-width text measure (on Windows, `qlite.exe <file> --bench-scroll` uses GDI's).

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};

fn main() {
    let mut files = Vec::new();
    let mut runs = 5;
    let mut fastest = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--min" {
            fastest = true;
        } else if a == "--runs" {
            runs = args.next().and_then(|n| n.parse().ok()).unwrap_or(runs);
        } else {
            files.push(a);
        }
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        if fastest { v[0] } else { v[v.len() / 2] }
    };
    for f in files {
        let (mut open, mut end, mut up) = (Vec::new(), Vec::new(), Vec::new());
        let mut views = 0;
        for _ in 0..runs {
            let t = std::time::Instant::now();
            let mut doc = documents::open(std::path::Path::new(&f), &OpenContext::default());
            open.push(t.elapsed().as_secs_f64() * 1000.0);
            let s = qlite::bench::scroll_script(doc.as_mut(), Viewport::new(1200, 900), &FixedMeasure);
            end.push(s.end_ms);
            up.push(s.page_up_ms);
            views = s.end_views;
        }
        println!(
            "{f}: open {:.1} ms, End {:.1} ms ({views} views), 20 Page Up {:.2} ms",
            median(open),
            median(end),
            median(up)
        );
    }
}
