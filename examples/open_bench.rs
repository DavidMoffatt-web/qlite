//! Time to first frame and memory for opening files, without a window, for comparing formats
//! and builds on any OS:
//!
//!   open_bench <file>... [--runs N]
//!
//! Each run is a fresh process that opens the file and lays out its first 1200x900 frame with
//! the fixed-width text measure. Prints the median time and, on Linux, the worst peak resident
//! memory (VmHWM) above what the process held before opening. On Windows, bench.ps1 measures
//! the real Viewer instead.

use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};

/// Peak resident set in KB, where the OS tells us cheaply (Linux).
fn peak_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

fn one(file: &str) {
    let before = peak_kb().unwrap_or(0);
    let t = std::time::Instant::now();
    let mut doc = documents::open(std::path::Path::new(file), &OpenContext::default());
    let frame = doc.view(&Viewport::new(1200, 900), &FixedMeasure);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let peak = peak_kb().unwrap_or(0).saturating_sub(before);
    println!("{ms:.2} {peak} {} {}", doc.kind(), frame.items.len());
}

fn main() {
    let mut files = Vec::new();
    let mut runs = 5;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--one" => return one(&args.next().expect("--one <file>")),
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).unwrap_or(runs),
            _ => files.push(a),
        }
    }
    let exe = std::env::current_exe().expect("own path");
    for f in files {
        let mut times = Vec::new();
        let mut peak = 0u64;
        let mut kind = String::new();
        for _ in 0..runs {
            let out = std::process::Command::new(&exe).arg("--one").arg(&f).output().expect("run");
            let line = String::from_utf8_lossy(&out.stdout).to_string();
            let mut p = line.split_whitespace();
            times.push(p.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::NAN));
            peak = peak.max(p.next().and_then(|v| v.parse().ok()).unwrap_or(0));
            kind = p.next().unwrap_or("?").to_string();
        }
        times.sort_by(f64::total_cmp);
        println!("{f} [{kind}]: first frame {:.1} ms (median of {runs}), peak +{:.1} MB", times[times.len() / 2], peak as f64 / 1024.0);
    }
}
