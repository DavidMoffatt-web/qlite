//! Excel number formats: turns a cell's saved value and its format code into the text Excel
//! shows. Covers the common cases (General, fixed decimals, thousands separators, percent,
//! currency, scientific, fractions, dates, times, elapsed time, and section colours such as
//! `[Red]`); anything else falls back to General.

use crate::cut::Cut;
use super::super::Color;

/// The user's short date as an Excel format code and their date separator, as Excel takes
/// them from Windows. en-US until [`set_date_locale`] is called.
struct DateLocale {
    short: String,
    sep: char,
}

static DATE_LOCALE: std::sync::OnceLock<DateLocale> = std::sync::OnceLock::new();

/// Sets the short date from a Windows pattern (`yyyy-MM-dd`, `dd/MM/yyyy`...). Built-in
/// formats 14 and 22 use it and every `/` in a date format becomes its separator, as in
/// Excel. Only the first call counts.
pub fn set_date_locale(windows_pattern: &str) {
    let mut short = String::new();
    let mut quoted = false;
    for c in windows_pattern.chars() {
        match c {
            '\'' => {
                short.push('"');
                quoted = !quoted;
            }
            _ if quoted => short.push(c),
            'g' => {}
            c if c.is_ascii_alphabetic() => short.push(c.to_ascii_lowercase()),
            c => short.push(c),
        }
    }
    let sep = windows_pattern.chars().find(|c| !c.is_ascii_alphabetic() && *c != '\'').unwrap_or('/');
    if !short.trim().is_empty() {
        let _ = DATE_LOCALE.set(DateLocale { short: short.trim().to_string(), sep });
    }
}

fn date_sep() -> char {
    DATE_LOCALE.get().map_or('/', |l| l.sep)
}

/// [`builtin`], with ids 14 and 22 following the user's short date.
pub fn builtin_local(id: u32) -> Option<String> {
    match (id, DATE_LOCALE.get()) {
        (14, Some(l)) => Some(l.short.clone()),
        (22, Some(l)) => Some(format!("{} h:mm", l.short)),
        _ => builtin(id).map(str::to_string),
    }
}

/// Built-in format codes by id, as Excel defines them for en-US.
/// Ids 14 and 22 follow the system's short date in Excel: see [`builtin_local`].
pub fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => "\"$\"#,##0_);(\"$\"#,##0)",
        6 => "\"$\"#,##0_);[Red](\"$\"#,##0)",
        7 => "\"$\"#,##0.00_);(\"$\"#,##0.00)",
        8 => "\"$\"#,##0.00_);[Red](\"$\"#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0_);(#,##0)",
        38 => "#,##0_);[Red](#,##0)",
        39 => "#,##0.00_);(#,##0.00)",
        40 => "#,##0.00_);[Red](#,##0.00)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

/// A parsed format code, ready to format many values.
#[derive(Clone, Debug)]
pub struct NumFmt {
    sections: Vec<Section>,
}

#[derive(Clone, Debug, Default)]
struct Section {
    toks: Vec<Tok>,
    /// Shows a date or time rather than a number.
    date: bool,
    /// `[Red]` and the like.
    color: Option<Color>,
    /// The layout of a fraction (`# ?/?`), if the number is shown as one.
    frac: Option<Frac>,
}

/// A fraction's layout: an optional whole-number part, the numerator's width, and the
/// denominator's: either a most number of digits (`??`) or a fixed one (`/8`, `/100`).
#[derive(Clone, Debug, PartialEq)]
struct Frac {
    whole: bool,
    num_w: usize,
    den: Den,
}

#[derive(Clone, Debug, PartialEq)]
enum Den {
    Digits(usize),
    Fixed(u64),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Lit(String),
    General,
    /// The number, with its digit layout.
    Number(NumSpec),
    Year(usize),
    Month(usize),
    Day(usize),
    Hour(usize),
    Minute(usize),
    Second(usize),
    /// `[h]`, `[mm]`, `[ss]`: total elapsed hours, minutes or seconds.
    Elapsed(char, usize),
    /// Fractional seconds after `ss`: the number of digits.
    SubSecond(usize),
    /// `AM/PM` (true) or `A/P` (false), keeping the code's case for A/P.
    AmPm(bool, bool),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct NumSpec {
    /// Minimum integer digits (the `0`s before the point).
    int_zeros: usize,
    /// Decimal places shown, and how many of them always show (`0`s rather than `#`s).
    decimals: usize,
    dec_zeros: usize,
    thousands: bool,
    /// Divide by 1000 per trailing comma.
    scale: i32,
    percent: i32,
    /// Scientific: minimum exponent digits and whether `+` shows for positive exponents.
    exp: Option<(usize, bool)>,
    /// `# ?/?` and the like: see [`Section::frac`].
    fraction: bool,
    /// Literals between integer placeholders (`000-00-0000`): how many placeholders came
    /// before each, and the text.
    breaks: Vec<(usize, String)>,
    /// Integer placeholders in all.
    int_ph: usize,
}

/// The longest format code read: Excel allows 255 characters, and a longer one is a hostile file.
const MAX_CODE: usize = 255;

impl NumFmt {
    pub fn parse(code: &str) -> NumFmt {
        let sections = split_sections(code).into_iter().map(|s| parse_section(&s)).collect();
        NumFmt { sections }
    }

    /// The text Excel shows for `v` in this format. `date1904` picks the workbook's epoch.
    pub fn format(&self, v: f64, date1904: bool) -> String {
        self.format_colored(v, date1904).0
    }

    /// [`format`](Self::format), and the colour the format gives it (`[Red]`), if any.
    pub fn format_colored(&self, v: f64, date1904: bool) -> (String, Option<Color>) {
        if !v.is_finite() {
            return ("#NUM!".to_string(), None);
        }
        let n = self.sections.len();
        let (sec, abs) = match n {
            0 => return (general(v), None),
            1 => (&self.sections[0], false),
            2 => {
                if v < 0.0 {
                    (&self.sections[1], true)
                } else {
                    (&self.sections[0], false)
                }
            }
            _ => {
                if v > 0.0 {
                    (&self.sections[0], false)
                } else if v < 0.0 {
                    (&self.sections[1], true)
                } else {
                    (&self.sections[2], false)
                }
            }
        };
        let text = if sec.date {
            if v < 0.0 {
                "#".repeat(8)
            } else {
                format_date(sec, v, date1904)
            }
        } else {
            format_number(sec, if abs { v.abs() } else { v }, !abs)
        };
        (text, sec.color)
    }
}

/// Splits on `;` outside quotes, escapes and brackets.
fn split_sections(code: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = code.chars();
    let (mut quote, mut bracket) = (false, false);
    while let Some(c) = chars.next() {
        let cur = out.last_mut().unwrap();
        match c {
            '"' => quote = !quote,
            '[' if !quote => bracket = true,
            ']' if !quote => bracket = false,
            '\\' | '_' | '*' if !quote => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
                continue;
            }
            ';' if !quote && !bracket => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out
}

fn is_placeholder(c: char) -> bool {
    matches!(c, '0' | '#' | '?')
}

fn parse_section(s: &str) -> Section {
    let chars: Vec<char> = s.chars().take(MAX_CODE).collect();
    let mut sec = Section::default();
    let mut toks: Vec<Tok> = Vec::new();
    let mut num: Option<NumSpec> = None;
    let mut num_at: Option<usize> = None;
    let mut after_point = false;
    let mut i = 0;
    let lower = |c: char| c.to_ascii_lowercase();
    let run = |i: usize, c: char| chars[i..].iter().take_while(|&&x| lower(x) == c).count();
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                let end = chars[i + 1..].iter().position(|&x| x == '"').map_or(chars.len(), |p| i + 1 + p);
                toks.push(Tok::Lit(chars[i + 1..end].iter().collect()));
                i = end + 1;
                continue;
            }
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    toks.push(Tok::Lit(n.to_string()));
                }
                i += 2;
                continue;
            }
            '_' => {
                toks.push(Tok::Lit(" ".into()));
                i += 2;
                continue;
            }
            '*' => {
                i += 2;
                continue;
            }
            '[' => {
                let end = chars[i..].iter().position(|&x| x == ']').map_or(chars.len(), |p| i + p);
                let inner: String = chars[i + 1..end.min(chars.len())].iter().collect();
                let li = inner.to_ascii_lowercase();
                if let Some(cur) = inner.strip_prefix('$') {
                    // [$€-407]: a currency symbol and a locale.
                    let sym = cur.split('-').next().unwrap_or("");
                    toks.push(Tok::Lit(sym.to_string()));
                } else if li.starts_with(['h', 'm', 's']) && li.bytes().all(|x| x == li.as_bytes()[0]) {
                    toks.push(Tok::Elapsed(li.as_bytes()[0] as char, li.len()));
                    sec.date = true;
                } else if let Some(c) = named_color(&li) {
                    sec.color = Some(c);
                }
                // Conditions ([>100]) are not applied.
                i = end + 1;
                continue;
            }
            '@' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let starts = |word: &str| word.chars().enumerate().all(|(k, w)| chars.get(i + k).is_some_and(|&x| lower(x) == w));
        if starts("general") {
            toks.push(Tok::General);
            i += 7;
            continue;
        }
        if starts("am/pm") {
            toks.push(Tok::AmPm(true, false));
            sec.date = true;
            i += 5;
            continue;
        }
        if starts("a/p") {
            toks.push(Tok::AmPm(false, c.is_ascii_lowercase()));
            sec.date = true;
            i += 3;
            continue;
        }
        match lower(c) {
            l @ ('y' | 'm' | 'd' | 'h' | 's') => {
                let n = run(i, l);
                toks.push(match l {
                    'y' => Tok::Year(n),
                    'm' => Tok::Month(n),
                    'd' => Tok::Day(n),
                    'h' => Tok::Hour(n),
                    _ => Tok::Second(n),
                });
                sec.date = true;
                i += n;
                continue;
            }
            'e' if num.is_some() && matches!(chars.get(i + 1), Some('+') | Some('-')) => {
                let plus = chars[i + 1] == '+';
                let digits = chars[i + 2..].iter().take_while(|&&x| is_placeholder(x)).count();
                if let Some(spec) = num.as_mut() {
                    spec.exp = Some((digits.max(1), plus));
                }
                i += 2 + digits;
                continue;
            }
            _ => {}
        }
        if sec.date && c == '.' && chars.get(i + 1) == Some(&'0') {
            let n = chars[i + 1..].iter().take_while(|&&x| x == '0').count();
            toks.push(Tok::SubSecond(n));
            i += 1 + n;
            continue;
        }
        let starts_number = is_placeholder(c) || (c == '.' && chars.get(i + 1).is_some_and(|&n| is_placeholder(n)));
        if starts_number || (c == '.' && num.is_some()) {
            let spec = num.get_or_insert_with(NumSpec::default);
            num_at.get_or_insert(toks.len());
            if c == '.' {
                after_point = true;
            } else if after_point {
                spec.decimals += 1;
                if c == '0' {
                    spec.dec_zeros = spec.decimals;
                }
            } else {
                spec.int_ph += 1;
                if c == '0' {
                    spec.int_zeros += 1;
                }
            }
            i += 1;
            continue;
        }
        if c == '%' {
            num.get_or_insert_with(NumSpec::default).percent += 1;
            toks.push(Tok::Lit("%".into()));
            i += 1;
            continue;
        }
        if let Some(spec) = num.as_mut() {
            if c == ',' {
                // Between digits: thousands separators. Trailing: divide by 1000.
                if chars.get(i + 1).is_some_and(|&n| is_placeholder(n)) && !after_point {
                    spec.thousands = true;
                } else {
                    spec.scale += 1;
                }
                i += 1;
                continue;
            }
            if c == '/' {
                spec.fraction = true;
                i += 1;
                continue;
            }
        }
        // Between integer placeholders the text goes into the digits, not around them.
        match num.as_mut() {
            Some(spec) if !after_point && !spec.fraction && spec.exp.is_none() && chars[i + 1..].iter().any(|&x| is_placeholder(x)) => {
                spec.breaks.push((spec.int_ph, c.to_string()));
            }
            _ => toks.push(Tok::Lit(c.to_string())),
        }
        i += 1;
    }
    if let Some(spec) = num {
        toks.insert(num_at.unwrap_or(toks.len()), Tok::Number(spec));
    }
    if sec.date {
        resolve_minutes(&mut toks);
    }
    if toks.iter().any(|t| matches!(t, Tok::Number(n) if n.fraction)) {
        sec.frac = parse_frac(&chars);
    }
    sec.toks = toks;
    sec
}

/// Excel's format colours: the eight names and `[ColorN]` from the default 56-colour palette.
fn named_color(name: &str) -> Option<Color> {
    const PALETTE: [u32; 8] = [0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF];
    Some(Color::hex(match name {
        "black" => PALETTE[0],
        "white" => PALETTE[1],
        "red" => PALETTE[2],
        "green" => PALETTE[3],
        "blue" => PALETTE[4],
        "yellow" => PALETTE[5],
        "magenta" => PALETTE[6],
        "cyan" => PALETTE[7],
        _ => *PALETTE.get(name.strip_prefix("color")?.parse::<usize>().ok()?.checked_sub(1)?)?,
    }))
}

/// The fraction layout of a section's code: placeholders and spaces around the `/`, with
/// quoted text, escapes and brackets left out.
fn parse_frac(chars: &[char]) -> Option<Frac> {
    let mut skel = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '"' => i += chars[i + 1..].iter().position(|&x| x == '"').map_or(chars.len(), |p| p + 2),
            '[' => i += chars[i..].iter().position(|&x| x == ']').map_or(chars.len(), |p| p + 1),
            '\\' | '_' | '*' => i += 2,
            c @ ('#' | '0' | '?' | '/' | ' ' | '1'..='9') => {
                skel.push(c);
                i += 1;
            }
            _ => i += 1,
        }
    }
    let (left, right) = skel.split_once('/')?;
    let groups: Vec<&str> = left.split(' ').filter(|g| !g.is_empty()).collect();
    let num_w = groups.last()?.chars().filter(|&c| is_placeholder(c)).count().max(1);
    let right = right.trim_start();
    let den = if right.starts_with(|c: char| ('1'..='9').contains(&c)) {
        Den::Fixed(right.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()?)
    } else {
        Den::Digits(right.chars().take_while(|&c| is_placeholder(c)).count().clamp(1, 5))
    };
    Some(Frac { whole: groups.len() > 1, num_w, den })
}

/// `a` (not negative) as a fraction in layout `f`, Excel-style: `1 1/2`, ` 3/4`, `5    `.
/// `?` positions with nothing to show become spaces so fractions line up.
fn format_frac(a: f64, f: &Frac) -> String {
    let (mut whole, part) = if f.whole { (a.trunc(), a.fract()) } else { (0.0, a) };
    let (mut num, den) = match f.den {
        Den::Fixed(d) => ((part * d as f64).round() as u64, d),
        Den::Digits(n) => best_fraction(part, 10u64.pow(n as u32) - 1),
    };
    if f.whole && num == den {
        whole += 1.0;
        num = 0;
    }
    let den_w = match f.den {
        Den::Fixed(d) => d.to_string().len(),
        Den::Digits(n) => n,
    };
    let blank = " ".repeat(f.num_w + 1 + den_w);
    let frac = if num == 0 && f.whole {
        blank.clone()
    } else {
        format!("{num:>nw$}/{den:<dw$}", nw = f.num_w, dw = den_w)
    };
    if !f.whole {
        return frac;
    }
    if whole == 0.0 && num != 0 {
        // Excel leaves the whole part out below 1.
        return format!(" {frac}");
    }
    format!("{} {frac}", whole as u64)
}

/// The fraction nearest to `x` (0 <= x < 1, or any `x` when there is no whole part) with a
/// denominator of at most `max_den`.
fn best_fraction(x: f64, max_den: u64) -> (u64, u64) {
    let mut best = (x.round() as u64, 1u64);
    let mut best_err = (x - best.0 as f64).abs();
    for d in 2..=max_den.max(1) {
        let n = (x * d as f64).round();
        let err = (x - n / d as f64).abs();
        if err < best_err - 1e-12 {
            best = (n as u64, d);
            best_err = err;
            if err == 0.0 {
                break;
            }
        }
    }
    best
}

/// `m` means minutes right after an hour or right before a second, months otherwise.
fn resolve_minutes(toks: &mut [Tok]) {
    let date_idx: Vec<usize> = toks.iter().enumerate().filter(|(_, t)| !matches!(t, Tok::Lit(_))).map(|(i, _)| i).collect();
    for (k, &i) in date_idx.iter().enumerate() {
        if let Tok::Month(n) = toks[i] {
            let prev = k.checked_sub(1).map(|p| &toks[date_idx[p]]);
            let next = date_idx.get(k + 1).map(|&p| &toks[p]);
            let after_hour = matches!(prev, Some(Tok::Hour(_)) | Some(Tok::Elapsed('h', _)));
            let before_sec = matches!(next, Some(Tok::Second(_)) | Some(Tok::Elapsed('s', _)));
            if n <= 2 && (after_hour || before_sec) {
                toks[i] = Tok::Minute(n);
            }
        }
    }
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

fn format_date(sec: &Section, v: f64, date1904: bool) -> String {
    let sub_digits = sec.toks.iter().find_map(|t| if let Tok::SubSecond(n) = t { Some(*n) } else { None }).unwrap_or(0);
    // Round to what is shown: whole seconds, or the shown fraction of a second.
    let unit = 10f64.powi(sub_digits as i32);
    let ticks = (v * 86_400.0 * unit).round() as i64;
    let per_day = 86_400 * unit as i64;
    let days = ticks.div_euclid(per_day);
    let rem = ticks.rem_euclid(per_day);
    let secs_total = rem / unit as i64;
    let sub = rem % unit as i64;
    let (hh, mm, ss) = (secs_total / 3600, secs_total / 60 % 60, secs_total % 60);
    let (y, mo, d) = serial_to_ymd(days, date1904);
    let weekday = if date1904 { (days + 5).rem_euclid(7) } else { (days + 6).rem_euclid(7) } as usize;
    let twelve = sec.toks.iter().any(|t| matches!(t, Tok::AmPm(..)));
    let elapsed_secs = ticks / unit as i64;

    let mut out = String::new();
    for t in &sec.toks {
        match t {
            Tok::Lit(s) if s == "/" => out.push(date_sep()),
            Tok::Lit(s) => out.push_str(s),
            Tok::Year(n) if *n <= 2 => out.push_str(&format!("{:02}", y.rem_euclid(100))),
            Tok::Year(_) => out.push_str(&format!("{y:04}")),
            Tok::Month(1) => out.push_str(&mo.to_string()),
            Tok::Month(2) => out.push_str(&format!("{mo:02}")),
            Tok::Month(3) => out.push_str(MONTHS[(mo - 1) as usize].cut(..3)),
            Tok::Month(5) => out.push_str(MONTHS[(mo - 1) as usize].cut(..1)),
            Tok::Month(_) => out.push_str(MONTHS[(mo - 1) as usize]),
            Tok::Day(1) => out.push_str(&d.to_string()),
            Tok::Day(2) => out.push_str(&format!("{d:02}")),
            Tok::Day(3) => out.push_str(DAYS[weekday].cut(..3)),
            Tok::Day(_) => out.push_str(DAYS[weekday]),
            Tok::Hour(n) => {
                let h = if twelve { (hh + 11) % 12 + 1 } else { hh };
                out.push_str(&if *n >= 2 { format!("{h:02}") } else { h.to_string() });
            }
            Tok::Minute(n) => out.push_str(&if *n >= 2 { format!("{mm:02}") } else { mm.to_string() }),
            Tok::Second(n) => out.push_str(&if *n >= 2 { format!("{ss:02}") } else { ss.to_string() }),
            Tok::Elapsed(c, n) => {
                let total = match c {
                    'h' => elapsed_secs / 3600,
                    'm' => elapsed_secs / 60,
                    _ => elapsed_secs,
                };
                out.push_str(&format!("{total:0n$}", n = *n));
            }
            Tok::SubSecond(n) => out.push_str(&format!(".{sub:0n$}", n = *n)),
            Tok::AmPm(full, lower) => {
                let pm = hh >= 12;
                out.push_str(match (full, pm, lower) {
                    (true, false, _) => "AM",
                    (true, true, _) => "PM",
                    (false, false, false) => "A",
                    (false, true, false) => "P",
                    (false, false, true) => "a",
                    (false, true, true) => "p",
                });
            }
            Tok::General | Tok::Number(_) => {}
        }
    }
    out
}

/// Year, month, day for a day serial, with Excel's 1900 quirks: day 0 is January 0 and
/// day 60 is the 29th of February 1900, which never existed.
fn serial_to_ymd(days: i64, date1904: bool) -> (i64, i64, i64) {
    if date1904 {
        return civil_from_days(days_from_civil(1904, 1, 1) + days);
    }
    match days {
        0 => (1900, 1, 0),
        60 => (1900, 2, 29),
        1..=59 => civil_from_days(days_from_civil(1899, 12, 31) + days),
        _ => civil_from_days(days_from_civil(1899, 12, 30) + days),
    }
}

// Howard Hinnant's civil calendar algorithms, days relative to 1970-01-01.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn format_number(sec: &Section, v: f64, auto_minus: bool) -> String {
    let spec = sec.toks.iter().find_map(|t| if let Tok::Number(s) = t { Some(s) } else { None });
    let has_general = sec.toks.iter().any(|t| matches!(t, Tok::General));
    let mut body = match spec {
        Some(s) if s.fraction => match &sec.frac {
            Some(f) => format_frac(v.abs(), f),
            None => general(v.abs()),
        },
        Some(s) => {
            let scaled = v.abs() * 100f64.powi(s.percent) / 1000f64.powi(s.scale);
            if s.exp.is_some() {
                scientific(scaled, s)
            } else {
                fixed(scaled, s)
            }
        }
        None if has_general => general(v.abs()),
        None => String::new(),
    };
    // Like Excel, a negative value keeps its minus sign even when it rounds to zero ("-0.00").
    let neg = v < 0.0 && auto_minus && !body.is_empty();
    let mut out = String::new();
    let mut past_number = false;
    for t in &sec.toks {
        match t {
            // A fraction's own spaces and fixed denominator are already in `body`.
            Tok::Lit(s) if past_number && sec.frac.is_some() && s.chars().all(|c| c == ' ' || c.is_ascii_digit()) => {}
            Tok::Lit(s) => out.push_str(s),
            Tok::Number(_) | Tok::General => {
                out.push_str(&std::mem::take(&mut body));
                past_number = true;
            }
            _ => {}
        }
    }
    if neg {
        out.insert(0, '-');
    }
    out
}

/// `a` (non-negative) rounded half away from zero to `dec` places, Excel-style: first to the
/// 15 significant digits Excel keeps, so 1.005 rounds to 1.01. Returns (integer, fraction).
fn round_digits(a: f64, dec: usize) -> (String, String) {
    if a == 0.0 {
        return ("0".into(), "0".repeat(dec));
    }
    let s = format!("{a:.14e}");
    // Not a number, or too big for one: nothing to round.
    let Some((mant, exp)) = s.split_once('e').and_then(|(m, e)| Some((m, e.parse::<i64>().ok()?))) else {
        return ("0".into(), "0".repeat(dec));
    };
    let mut digits: Vec<u8> = mant.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    // `digits` reads d.ddd × 10^exp; the point sits after `point` digits.
    let mut point = exp + 1;
    let keep = point + dec as i64;
    if keep < 0 {
        return ("0".into(), "0".repeat(dec));
    }
    let keep = keep as usize;
    if keep < digits.len() {
        let up = digits[keep] >= 5;
        digits.truncate(keep);
        if up {
            let mut i = keep;
            loop {
                if i == 0 {
                    digits.insert(0, 1);
                    point += 1;
                    break;
                }
                i -= 1;
                if digits[i] == 9 {
                    digits[i] = 0;
                } else {
                    digits[i] += 1;
                    break;
                }
            }
        }
    }
    // Lay the digits out around the point, padding with zeros on either side.
    let mut int = String::new();
    let mut frac = String::new();
    // k counts output positions from the first integer digit (or the point, if below 1).
    for k in 0..(point.max(0) as usize + dec) {
        let idx = k as i64 + point.min(0);
        let d = if idx >= 0 { digits.get(idx as usize).copied().unwrap_or(0) } else { 0 };
        let ch = (b'0' + d) as char;
        if (k as i64) < point {
            int.push(ch);
        } else {
            frac.push(ch);
        }
    }
    let int = int.trim_start_matches('0').to_string();
    (if int.is_empty() { "0".into() } else { int }, frac)
}

fn group_thousands(int: &str) -> String {
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `int` with the literals of a format like `000-00-0000` put in among its digits.
fn with_breaks(int: &str, s: &NumSpec) -> String {
    let len = int.chars().count();
    let mut out = String::new();
    for (k, d) in int.chars().enumerate() {
        for (seen, lit) in &s.breaks {
            let from_right = s.int_ph.saturating_sub(*seen);
            if from_right == len - k || (k == 0 && from_right > len) {
                out.push_str(lit);
            }
        }
        out.push(d);
    }
    if len == 0 {
        for (_, lit) in &s.breaks {
            out.push_str(lit);
        }
    }
    out
}

fn fixed(a: f64, s: &NumSpec) -> String {
    let (int, frac) = round_digits(a, s.decimals);
    let mut int = if int == "0" { String::new() } else { int };
    while int.len() < s.int_zeros {
        int.insert(0, '0');
    }
    if !s.breaks.is_empty() {
        int = with_breaks(&int, s);
    } else if s.thousands {
        int = group_thousands(&int);
    }
    let mut frac = frac;
    while frac.len() > s.dec_zeros && frac.ends_with('0') {
        frac.pop();
    }
    // Like Excel, `#.##` keeps the point even when no decimals are left ("3.").
    if s.decimals > 0 {
        format!("{int}.{frac}")
    } else {
        int
    }
}

fn scientific(a: f64, s: &NumSpec) -> String {
    let (exp_digits, plus) = s.exp.unwrap_or((2, true));
    let mut e = if a == 0.0 { 0 } else { a.log10().floor() as i32 };
    // In two steps: for the smallest numbers 10^e alone is too small for a double (it is 0).
    let scaled = |e: i32| a / 10f64.powi(e / 2) / 10f64.powi(e - e / 2);
    let (mut int, mut frac) = round_digits(scaled(e), s.decimals);
    if int.len() > 1 {
        // Rounding carried to 10.0.
        e += 1;
        (int, frac) = round_digits(scaled(e), s.decimals);
    }
    while frac.len() > s.dec_zeros && frac.ends_with('0') {
        frac.pop();
    }
    let mant = if frac.is_empty() { int } else { format!("{int}.{frac}") };
    let sign = if e < 0 { "-" } else if plus { "+" } else { "" };
    format!("{mant}E{sign}{:0w$}", e.abs(), w = exp_digits)
}

/// Excel's General format as it shows in a standard-width column: at most 11 characters,
/// switching to scientific notation for very large or very small numbers.
pub fn general(v: f64) -> String {
    // A value too big for a double ("1E+309" reads as infinity) or not a number.
    if !v.is_finite() {
        return "#NUM!".into();
    }
    if v == 0.0 {
        return "0".into();
    }
    const WIDTH: usize = 11;
    let neg = v < 0.0;
    let a = v.abs();
    let room = WIDTH - usize::from(neg);
    let sign = if neg { "-" } else { "" };
    if (1e-9..1e11).contains(&a) {
        let int_len = if a < 1.0 { 1 } else { a.log10().floor() as usize + 1 };
        let dec = room.saturating_sub(int_len + 1);
        let (int, mut frac) = round_digits(a, dec);
        while frac.ends_with('0') {
            frac.pop();
        }
        let s = if frac.is_empty() { int } else { format!("{int}.{frac}") };
        if s.len() <= room && s != "0" {
            return format!("{sign}{s}");
        }
    }
    let spec = NumSpec { decimals: 5, dec_zeros: 0, exp: Some((2, true)), ..NumSpec::default() };
    format!("{sign}{}", scientific(a, &spec))
}

#[cfg(test)]
mod tests {
    use super::NumFmt;

    fn show(code: &str, v: f64) -> String {
        NumFmt::parse(code).format(v, false)
    }

    #[test]
    fn text_between_digit_placeholders_goes_among_the_digits() {
        assert_eq!(show("000-00-0000", 123456789.0), "123-45-6789");
        assert_eq!(show("000-00-0000", 12345.0), "000-01-2345");
        assert_eq!(show("(###) ###-####", 5551234567.0), "(555) 123-4567");
        assert_eq!(show("0.0", 1.25), "1.3");
        assert_eq!(show("0 \"kg\"", 5.0), "5 kg");
    }

    #[test]
    fn a_huge_format_code_is_cut_and_parses_quickly() {
        let code = "a".repeat(200_000);
        let start = std::time::Instant::now();
        let out = show(&code, 1.0);
        assert!(start.elapsed().as_secs() < 2 && out.len() <= 300, "{}", out.len());
    }
}
