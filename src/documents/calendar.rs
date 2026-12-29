//! Calendar files (.ics): one card per event or task with its title, when, where, organiser,
//! attendees and description. A meeting invitation or cancellation says so above its title.
//!
//! Times written in UTC are shown in local time. Times tied to a named time zone are shown as
//! written, followed by the zone's name, since converting them needs a time zone database
//! qlite doesn't carry. All-day events show their dates only.

use crate::cut::Cut;
use std::path::Path;

use super::{
    cards::{Cards, Parse, Source},
    locale::{self, CivilTime},
    theme::{self, Palette},
    vtext::{Prop, Props},
    Document, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["ics", "ical", "ifb", "vcs"];

pub const FORMAT: Format = Format { name: "ics", extensions: EXTENSIONS, folders: false, open };

/// Most events shown; the rest are not read.
pub const CAP: usize = 200;

/// Most events shown after "Show all".
pub const ALL_CAP: usize = 100_000;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let src = Source::open(path, "calendar file", ctx)?;
    let cards = parse_with(src.bytes(), &theme::palette(), ctx.show_all)?;
    let reparse: Parse = if ctx.show_all { |s, pal, _| parse_with(s, pal, true) } else { |s, pal, _| parse(s, pal) };
    Ok(cards.plain_document("ics", src, reparse, ctx.host))
}

#[derive(Default)]
struct Event {
    task: bool,
    summary: String,
    start: Option<When>,
    end: Option<When>,
    due: Option<When>,
    location: String,
    organizer: String,
    attendees: Vec<String>,
    description: String,
    rrule: String,
    status: String,
    url: String,
}

/// Builds the cards for a calendar file.
pub fn parse(src: &[u8], pal: &Palette) -> Result<Cards, String> {
    parse_with(src, pal, false)
}

/// [`parse`], or with `show_all` up to [`ALL_CAP`] events. Cut short without it, the cards
/// offer "Show all".
pub fn parse_with(src: &[u8], pal: &Palette, show_all: bool) -> Result<Cards, String> {
    let cap = if show_all { ALL_CAP } else { CAP };
    let mut cards = Cards::for_all(pal, show_all);
    let mut method = String::new();
    let mut ev: Option<Event> = None;
    let mut depth_in_event = 0usize; // nested components (alarms) inside the event
    let mut shown = 0usize;
    let mut more = false;
    let mut seen_calendar = false;
    // Where reading stopped short of the end, with more events to come.
    let mut stopped = None;
    for p in Props::new(src) {
        if cards.spent() {
            stopped = Some(p.raw.start);
            break;
        }
        match p.name.as_str() {
            "BEGIN" => {
                let what = p.value(src).trim().to_ascii_uppercase();
                if what == "VCALENDAR" {
                    seen_calendar = true;
                }
                if ev.is_some() {
                    depth_in_event += 1;
                } else if what == "VEVENT" || what == "VTODO" {
                    if shown == cap {
                        // Stop reading: the rest of a big calendar is never touched.
                        more = true;
                        stopped = Some(p.raw.start);
                        break;
                    }
                    ev = Some(Event { task: what == "VTODO", ..Event::default() });
                }
            }
            "END" => {
                if depth_in_event > 0 {
                    depth_in_event -= 1;
                } else if let Some(e) = ev.take() {
                    card(&mut cards, &e, &method);
                    shown += 1;
                }
            }
            "METHOD" if ev.is_none() => method = p.value(src).trim().to_ascii_uppercase(),
            _ if depth_in_event > 0 => {}
            _ => {
                if let Some(e) = ev.as_mut() {
                    field(e, &p, src);
                }
            }
        }
    }
    if !seen_calendar {
        return Err("This isn't a calendar file, or it is damaged".to_string());
    }
    if shown == 0 {
        cards.start(None, "No events");
        cards.subtitle("This calendar file has no events or tasks in it.");
    }
    if more {
        cards.footer(&format!("Only the first {} events are shown", locale::thousands(cap as u64)));
    }
    if let Some(at) = stopped.filter(|_| !show_all) {
        cards.stopped_at(at, src.len());
    }
    Ok(cards)
}

fn field(e: &mut Event, p: &Prop, src: &[u8]) {
    match p.name.as_str() {
        "SUMMARY" => e.summary = p.text(src),
        "DTSTART" => e.start = When::parse(p, src),
        "DTEND" => e.end = When::parse(p, src),
        "DUE" => e.due = When::parse(p, src),
        "LOCATION" => e.location = p.text(src),
        "ORGANIZER" => e.organizer = person(p, src),
        "ATTENDEE" => {
            let mut who = person(p, src);
            let status = match p.param("PARTSTAT").map(str::to_ascii_uppercase).as_deref() {
                Some("ACCEPTED") => "accepted",
                Some("DECLINED") => "declined",
                Some("TENTATIVE") => "tentative",
                _ => "",
            };
            if p.param("ROLE").is_some_and(|r| r.eq_ignore_ascii_case("OPT-PARTICIPANT")) {
                who.push_str(" (optional)");
            }
            if !status.is_empty() {
                who.push_str(&format!(" \u{2013} {status}"));
            }
            e.attendees.push(who);
        }
        "DESCRIPTION" => e.description = p.text(src),
        "RRULE" => e.rrule = p.value(src),
        "STATUS" => e.status = p.value(src).trim().to_ascii_uppercase(),
        "URL" => e.url = p.text(src),
        _ => {}
    }
}

/// "Name <address>" from a CN parameter and a mailto: value.
fn person(p: &Prop, src: &[u8]) -> String {
    let v = p.text(src);
    let addr = v.trim();
    let addr = addr.strip_prefix("mailto:").or_else(|| addr.strip_prefix("MAILTO:")).unwrap_or(addr);
    match p.param("CN").map(str::trim).filter(|c| !c.is_empty()) {
        Some(cn) if !addr.is_empty() && cn != addr => format!("{cn} <{addr}>"),
        Some(cn) => cn.to_string(),
        None => addr.to_string(),
    }
}

fn card(cards: &mut Cards, e: &Event, method: &str) {
    let cancelled = e.status == "CANCELLED" || method == "CANCEL";
    let kicker = match (cancelled, method, e.task) {
        (true, _, _) => Some("CANCELLED"),
        (_, "REQUEST", false) => Some("MEETING INVITATION"),
        (_, "REPLY", _) => Some("REPLY"),
        (_, _, true) => Some("TASK"),
        _ => None,
    };
    let title = if e.summary.trim().is_empty() { "(No title)" } else { e.summary.trim() };
    cards.start(kicker, title);
    if let Some(start) = &e.start {
        cards.row("When", &when_text(start, e.end.as_ref()));
    }
    if let Some(due) = &e.due {
        cards.row("Due", &due.text(true));
    }
    cards.row("Repeats", &repeats(&e.rrule));
    cards.row("Where", &e.location);
    cards.row("Organiser", &e.organizer);
    cards.row(if e.attendees.len() == 1 { "Attendee" } else { "Attendees" }, &e.attendees.join("\n"));
    cards.row("Link", &e.url);
    cards.note(&e.description);
}

// ---------------------------------------------------------------------------------------------
// Dates and times.

#[derive(Clone, Debug, PartialEq)]
struct When {
    /// Wall-clock time to show (already local when the file gave UTC).
    at: CivilTime,
    all_day: bool,
    /// The named zone the time is in, when it isn't UTC or floating.
    zone: Option<String>,
}

impl When {
    fn parse(p: &Prop, src: &[u8]) -> Option<When> {
        let v = p.value(src);
        let v = v.trim();
        let digits = |s: &str| s.parse::<u32>().ok();
        // ASCII only, so the slices below fall on character boundaries.
        let date = v.get(..8).filter(|d| d.is_ascii())?;
        let (year, month, day) = (digits(date.cut(..4))? as i64, digits(date.cut(4..6))?, digits(date.cut(6..8))?);
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let all_day = v.len() == 8 || p.param("VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE"));
        let mut at = CivilTime { year, month, day, hour: 0, minute: 0 };
        let mut zone = None;
        if !all_day {
            let t = v.get(9..13).filter(|t| t.is_ascii())?;
            at.hour = digits(t.cut(..2))?.min(23);
            at.minute = digits(t.cut(2..4))?.min(59);
            if v.ends_with('Z') || v.ends_with('z') {
                at = (locale::get().local_time)(at);
            } else {
                zone = p.param("TZID").map(|z| z.trim_matches('/').to_string()).filter(|z| !z.is_empty());
            }
        }
        Some(When { at, all_day, zone })
    }

    /// "Tue 1 Dec 2026" plus ", 09:00" when `with_time` and it has a time.
    fn text(&self, with_time: bool) -> String {
        let mut s = date_text(self.at);
        if with_time && !self.all_day {
            s.push_str(&format!(", {}", time_text(self.at)));
            if let Some(z) = &self.zone {
                s.push_str(&format!(" ({z})"));
            }
        }
        s
    }
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days(c: CivilTime) -> i64 {
    let y = c.year - i64::from(c.month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = c.month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + c.day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn date_text(c: CivilTime) -> String {
    let weekday = DAYS[(days(c) + 3).rem_euclid(7) as usize];
    format!("{weekday} {} {} {}", c.day, MONTHS[(c.month as usize - 1).min(11)], c.year)
}

fn time_text(c: CivilTime) -> String {
    format!("{:02}:{:02}", c.hour, c.minute)
}

/// The day before `c` (all-day events end on the day after their last day).
fn day_before(c: CivilTime) -> CivilTime {
    let d = days(c) - 1;
    let secs = d * 86_400;
    let mut out = super::file_card::civil(secs);
    out.hour = c.hour;
    out.minute = c.minute;
    out
}

fn same_day(a: CivilTime, b: CivilTime) -> bool {
    (a.year, a.month, a.day) == (b.year, b.month, b.day)
}

/// "Tue 1 Dec 2026, 09:00 – 10:00", "Tue 1 Dec 2026 (all day)", or a range over several days.
fn when_text(start: &When, end: Option<&When>) -> String {
    if start.all_day {
        let last = end.filter(|e| e.all_day).map(|e| day_before(e.at)).filter(|l| days(*l) > days(start.at));
        return match last {
            Some(l) => format!("{} \u{2013} {} (all day)", date_text(start.at), date_text(l)),
            None => format!("{} (all day)", date_text(start.at)),
        };
    }
    let zone = start.zone.as_ref().map(|z| format!(" ({z})")).unwrap_or_default();
    match end.filter(|e| !e.all_day) {
        Some(e) if same_day(start.at, e.at) => {
            format!("{}, {} \u{2013} {}{zone}", date_text(start.at), time_text(start.at), time_text(e.at))
        }
        Some(e) => format!(
            "{}, {} \u{2013} {}, {}{zone}",
            date_text(start.at),
            time_text(start.at),
            date_text(e.at),
            time_text(e.at)
        ),
        None => format!("{}, {}{zone}", date_text(start.at), time_text(start.at)),
    }
}

/// A plain reading of the common recurrence rules: "Every 2 weeks, 10 times".
fn repeats(rrule: &str) -> String {
    if rrule.trim().is_empty() {
        return String::new();
    }
    let mut freq = "";
    let mut interval = 1u32;
    let mut count = None;
    let mut until = None;
    let mut byday = "";
    for part in rrule.split(';') {
        let Some((k, v)) = part.split_once('=') else { continue };
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => freq = v.trim(),
            "INTERVAL" => interval = v.trim().parse().unwrap_or(1).max(1),
            "COUNT" => count = v.trim().parse::<u32>().ok(),
            "UNTIL" => until = v.get(..8).map(str::to_string),
            "BYDAY" => byday = v.trim(),
            _ => {}
        }
    }
    let unit = match freq.to_ascii_uppercase().as_str() {
        "DAILY" => "day",
        "WEEKLY" => "week",
        "MONTHLY" => "month",
        "YEARLY" => "year",
        _ => return "Yes".to_string(),
    };
    let mut s = if interval == 1 {
        match unit {
            "day" => "Daily".to_string(),
            u => format!("{}ly", capitalise(u)),
        }
    } else {
        format!("Every {interval} {unit}s")
    };
    if !byday.is_empty() && unit == "week" {
        let names: Vec<&str> = byday
            .split(',')
            .filter_map(|d| {
                let d = d.trim().trim_start_matches(|c: char| c == '-' || c == '+' || c.is_ascii_digit());
                ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].iter().position(|x| d.eq_ignore_ascii_case(x)).map(|i| DAYS[i])
            })
            .collect();
        if !names.is_empty() {
            s.push_str(&format!(" on {}", names.join(", ")));
        }
    }
    if let Some(n) = count {
        s.push_str(&format!(", {n} times"));
    } else if let Some(u) = until {
        let d = |a: usize, b: usize| u.get(a..b).and_then(|x| x.parse::<u32>().ok());
        if let (Some(y), Some(m), Some(day)) = (d(0, 4), d(4, 6), d(6, 8)) {
            if (1..=12).contains(&m) {
                let c = CivilTime { year: y as i64, month: m, day, hour: 0, minute: 0 };
                s.push_str(&format!(", until {}", date_text(c)));
            }
        }
    }
    s
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_are_right() {
        assert_eq!(date_text(CivilTime { year: 2026, month: 12, day: 1, hour: 0, minute: 0 }), "Tue 1 Dec 2026");
        assert_eq!(date_text(CivilTime { year: 2000, month: 2, day: 29, hour: 0, minute: 0 }), "Tue 29 Feb 2000");
        assert_eq!(date_text(CivilTime { year: 1970, month: 1, day: 1, hour: 0, minute: 0 }), "Thu 1 Jan 1970");
    }

    #[test]
    fn recurrence_in_words() {
        assert_eq!(repeats("FREQ=WEEKLY;BYDAY=MO,WE"), "Weekly on Mon, Wed");
        assert_eq!(repeats("FREQ=DAILY;INTERVAL=2;COUNT=10"), "Every 2 days, 10 times");
        assert_eq!(repeats("FREQ=MONTHLY;UNTIL=20271231T000000Z"), "Monthly, until Fri 31 Dec 2027");
        assert_eq!(repeats(""), "");
    }
}
