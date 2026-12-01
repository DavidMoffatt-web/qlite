//! The budget bench.ps1 checks: under 150 ms to first pixel and under 40 MB peak working set
//! per Viewer, under 5 MB private for the idle Helper.

use qlite::bench::{Budget, Run, Verdict};

fn run(ttfp_ms: f64, peak_ws_mb: f64) -> Run {
    Run { file: "a.pdf".into(), ttfp_ms, peak_ws_mb, private_mb: 10.0 }
}

#[test]
fn a_file_inside_both_limits_passes() {
    let v = Verdict::for_runs(&Budget::DEFAULT, &[run(90.0, 20.0), run(110.0, 22.0), run(95.0, 21.0)]);
    assert_eq!(v.ttfp_ms, 95.0, "median of the runs");
    assert_eq!(v.peak_ws_mb, 22.0, "worst run");
    assert!(v.ttfp_pass && v.peak_ws_pass && v.pass());
}

#[test]
fn the_limits_are_strict_upper_bounds() {
    let v = Verdict::for_runs(&Budget::DEFAULT, &[run(150.0, 40.0)]);
    assert!(!v.ttfp_pass, "150 ms is not under 150 ms");
    assert!(!v.peak_ws_pass, "40 MB is not under 40 MB");
    assert!(!v.pass());
}

#[test]
fn one_slow_run_does_not_fail_a_file_but_one_fat_run_does() {
    let v = Verdict::for_runs(&Budget::DEFAULT, &[run(90.0, 20.0), run(400.0, 20.0), run(95.0, 45.0)]);
    assert!(v.ttfp_pass, "median 95 ms");
    assert!(!v.peak_ws_pass, "worst run 45 MB");
    assert!(!v.pass());
}

#[test]
fn a_bench_row_reads_back_as_the_same_run() {
    let r = Run { file: "q3, final.xlsx".into(), ttfp_ms: 81.26, peak_ws_mb: 18.5, private_mb: 9.0 };
    let row = r.csv_row();
    assert_eq!(row, "q3  final.xlsx,81.3,18.5,9.0\n", "commas in names would split the column");
    let back = Run::parse(&row).unwrap();
    assert_eq!(back.file, "q3  final.xlsx");
    assert_eq!((back.ttfp_ms, back.peak_ws_mb, back.private_mb), (81.3, 18.5, 9.0));
}

#[test]
fn the_idle_helper_must_stay_under_five_mb_private() {
    assert!(Budget::DEFAULT.helper_passes(4.9));
    assert!(!Budget::DEFAULT.helper_passes(5.0));
}

mod support;

#[test]
fn the_scroll_script_reaches_the_end_and_pages_back_up() {
    use qlite::documents::{self, FixedMeasure, OpenContext, Viewport};
    let dir = support::TempDir::new("bench-scroll");
    let p = dir.join("big.csv");
    let body: String = (0..20_000).map(|i| format!("{i},row {i},{}\n", i * 3)).collect();
    std::fs::write(&p, body).unwrap();
    let mut doc = documents::open(&p, &OpenContext::default());
    let t = qlite::bench::scroll_script(doc.as_mut(), Viewport::new(800, 600), &FixedMeasure);
    assert!(t.end_views >= 1 && t.end_views < 16, "settles at the end: {t:?}");
}

#[test]
fn a_scroll_row_has_six_columns() {
    let r = qlite::bench::ScrollRun {
        file: "a,b.csv".into(),
        end_ms: 12.34,
        page_up_ms: 5.0,
        end_views: 2,
        peak_ws_mb: 20.0,
        private_mb: 10.0,
    };
    assert_eq!(r.csv_row(), "a b.csv,12.3,5.0,2,20.0,10.0\n");
}
