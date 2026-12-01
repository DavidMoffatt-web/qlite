//! Bench mode: the budget and the CSV rows `--bench` appends (see dist/bench.ps1).

use crate::documents::{Document, Measure, Nav, Viewport};

/// The limits from the spec. dist/bench.ps1 applies the same numbers and rules.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budget {
    /// Time to first pixel for a typical local file, median of the runs.
    pub ttfp_ms: f64,
    /// Peak working set of one Viewer, worst run.
    pub peak_ws_mb: f64,
    /// Private bytes of the idle Helper.
    pub helper_private_mb: f64,
}

impl Budget {
    pub const DEFAULT: Budget = Budget { ttfp_ms: 150.0, peak_ws_mb: 40.0, helper_private_mb: 5.0 };

    pub fn helper_passes(&self, private_mb: f64) -> bool {
        private_mb < self.helper_private_mb
    }
}

impl Run {
    /// `file,ttfp_ms,peak_ws_mb,private_mb` with one decimal; commas in the name become spaces.
    pub fn csv_row(&self) -> String {
        format!("{},{:.1},{:.1},{:.1}\n", self.file.replace(',', " "), self.ttfp_ms, self.peak_ws_mb, self.private_mb)
    }

    pub fn parse(row: &str) -> Option<Run> {
        let mut f = row.trim_end().split(',');
        let file = f.next()?.to_string();
        let mut num = || f.next()?.trim().parse::<f64>().ok();
        let (ttfp_ms, peak_ws_mb, private_mb) = (num()?, num()?, num()?);
        Some(Run { file, ttfp_ms, peak_ws_mb, private_mb })
    }
}

/// One `--bench` run of a Viewer: one CSV row.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub file: String,
    pub ttfp_ms: f64,
    pub peak_ws_mb: f64,
    pub private_mb: f64,
}

/// A file's runs judged against the budget.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    /// Median time to first pixel.
    pub ttfp_ms: f64,
    /// Worst peak working set.
    pub peak_ws_mb: f64,
    pub ttfp_pass: bool,
    pub peak_ws_pass: bool,
}

impl Verdict {
    /// `runs` must not be empty. The median is the upper one for an even count, as in bench.ps1.
    pub fn for_runs(budget: &Budget, runs: &[Run]) -> Verdict {
        let mut t: Vec<f64> = runs.iter().map(|r| r.ttfp_ms).collect();
        t.sort_by(f64::total_cmp);
        let ttfp_ms = t[t.len() / 2];
        let peak_ws_mb = runs.iter().map(|r| r.peak_ws_mb).fold(0.0, f64::max);
        Verdict {
            ttfp_ms,
            peak_ws_mb,
            ttfp_pass: ttfp_ms < budget.ttfp_ms,
            peak_ws_pass: peak_ws_mb < budget.peak_ws_mb,
        }
    }

    pub fn pass(&self) -> bool {
        self.ttfp_pass && self.peak_ws_pass
    }
}

/// What `--bench-scroll` measures after the first paint: the scroll path a big file stresses.
/// Times are for the document layer only (`Document::view`), not for GDI drawing, so they
/// compare the index and render code across builds without the paint's noise.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollRun {
    pub file: String,
    /// End key from the top, until the extent stops changing (an estimated row count
    /// settles once the index reaches the end).
    pub end_ms: f64,
    /// [`PAGE_UPS`] Page Up presses from the end, in total.
    pub page_up_ms: f64,
    /// Views it took to settle at the end.
    pub end_views: u32,
    pub peak_ws_mb: f64,
    pub private_mb: f64,
}

/// Page Up presses timed after reaching the end.
pub const PAGE_UPS: u32 = 20;

/// Most views to settle at the end; a document whose extent keeps changing stops here.
const MAX_END_VIEWS: u32 = 16;

/// Timings of the scroll script, before the process numbers are added.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollTimes {
    pub end_ms: f64,
    pub page_up_ms: f64,
    pub end_views: u32,
}

/// The `--bench-scroll` script: from the top of `doc` in `vp`, press End until the view
/// settles, then Page Up [`PAGE_UPS`] times, viewing after each, as the window would.
pub fn scroll_script(doc: &mut dyn Document, vp: Viewport, m: &dyn Measure) -> ScrollTimes {
    use std::time::Instant;
    let mut frame = doc.view(&vp, m);
    let start = Instant::now();
    let mut vp = vp;
    let mut end_views = 0;
    loop {
        let next = vp.navigate(Nav::End, &frame.steps, frame.extent);
        let extent = frame.extent;
        frame = doc.view(&next, m);
        end_views += 1;
        vp = next;
        if (frame.extent == extent && vp.clamped(frame.extent) == vp) || end_views >= MAX_END_VIEWS {
            break;
        }
    }
    let end_ms = start.elapsed().as_secs_f64() * 1000.0;
    let start = Instant::now();
    for _ in 0..PAGE_UPS {
        vp = vp.navigate(Nav::PageUp, &frame.steps, frame.extent);
        frame = doc.view(&vp, m);
    }
    ScrollTimes { end_ms, page_up_ms: start.elapsed().as_secs_f64() * 1000.0, end_views }
}

impl ScrollRun {
    /// `file,end_ms,page_up_ms,end_views,peak_ws_mb,private_mb`; commas in the name become spaces.
    pub fn csv_row(&self) -> String {
        format!(
            "{},{:.1},{:.1},{},{:.1},{:.1}\n",
            self.file.replace(',', " "),
            self.end_ms,
            self.page_up_ms,
            self.end_views,
            self.peak_ws_mb,
            self.private_mb
        )
    }
}
