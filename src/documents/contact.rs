//! Contact cards (.vcf, vCard 2.1, 3.0 and 4.0): one card per contact with name, job and
//! company, photo, phones, emails, addresses, websites, birthday and notes. An address book
//! export with many contacts shows the first [`CAP`] and says so, without reading the rest.
//!
//! Photos embedded in the file are decoded only when they scroll into view. Photos given as a
//! web link are never fetched.

use crate::cut::Cut;
use std::path::Path;

use super::{
    cards::{decode_base64, Cards, Parse, Source},
    codec::picture,
    theme::{self, Palette},
    vtext::{Prop, Props},
    Document, Format, OpenContext,
};

pub const EXTENSIONS: &[&str] = &["vcf", "vcard"];

pub const FORMAT: Format = Format { name: "vcf", extensions: EXTENSIONS, folders: false, open };

/// Most contacts shown; the rest are not read.
pub const CAP: usize = 500;
/// Most contacts shown after "Show all".
pub const ALL_CAP: usize = 100_000;
/// A photo is shown at most this big, at 96 dpi.
const PHOTO_PX: i32 = 96;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let src = Source::open(path, "contact file", ctx)?;
    let cards = parse_with(src.bytes(), &theme::palette(), ctx.show_all)?;
    let reparse: Parse = if ctx.show_all { |s, pal, _| parse_with(s, pal, true) } else { |s, pal, _| parse(s, pal) };
    Ok(cards.plain_document("vcf", src, reparse, ctx.host))
}

#[derive(Default)]
struct Contact {
    fn_: String,
    n: Vec<String>,
    org: Vec<String>,
    title: String,
    photo: Option<std::ops::Range<usize>>,
    phones: Vec<String>,
    emails: Vec<String>,
    addresses: Vec<String>,
    urls: Vec<String>,
    bday: String,
    note: String,
}

/// Builds the cards for a contact file.
pub fn parse(src: &[u8], pal: &Palette) -> Result<Cards, String> {
    parse_with(src, pal, false)
}

/// [`parse`], or with `show_all` up to [`ALL_CAP`] contacts. Cut short without it, the cards
/// offer "Show all".
pub fn parse_with(src: &[u8], pal: &Palette, show_all: bool) -> Result<Cards, String> {
    let cap = if show_all { ALL_CAP } else { CAP };
    let mut cards = Cards::for_all(pal, show_all);
    let mut cur: Option<Contact> = None;
    let mut shown = 0usize;
    let mut more = false;
    let mut seen = false;
    // Where reading stopped short of the end, with more contacts to come.
    let mut stopped = None;
    for p in Props::new(src) {
        if cards.spent() {
            stopped = Some(p.raw.start);
            break;
        }
        match p.name.as_str() {
            "BEGIN" if p.value(src).trim().eq_ignore_ascii_case("VCARD") => {
                seen = true;
                if shown == cap {
                    // Stop reading: the rest of a big address book is never touched.
                    more = true;
                    stopped = Some(p.raw.start);
                    break;
                }
                cur = Some(Contact::default());
            }
            "END" if p.value(src).trim().eq_ignore_ascii_case("VCARD") => {
                if let Some(c) = cur.take() {
                    card(&mut cards, &c, src);
                    shown += 1;
                }
            }
            _ => {
                if let Some(c) = cur.as_mut() {
                    field(c, &p, src);
                }
            }
        }
    }
    if !seen {
        return Err("This isn't a contact file, or it is damaged".to_string());
    }
    if more {
        cards.footer(&format!("Only the first {} contacts are shown", super::locale::thousands(cap as u64)));
    }
    if let Some(at) = stopped.filter(|_| !show_all) {
        cards.stopped_at(at, src.len());
    }
    Ok(cards)
}

/// The kind of a phone, email or address from its TYPE parameters: "Mobile", "Work"...
fn kind(p: &Prop) -> &'static str {
    const KINDS: [(&str, &str); 7] = [
        ("CELL", "Mobile"),
        ("FAX", "Fax"),
        ("PAGER", "Pager"),
        ("WORK", "Work"),
        ("HOME", "Home"),
        ("MAIN", "Main"),
        ("OTHER", "Other"),
    ];
    KINDS.iter().find(|(t, _)| p.has_type(t)).map_or("", |(_, label)| label)
}

fn labelled(p: &Prop, value: &str) -> String {
    match kind(p) {
        "" => value.to_string(),
        k => format!("{value}  ({k})"),
    }
}

fn field(c: &mut Contact, p: &Prop, src: &[u8]) {
    match p.name.as_str() {
        "FN" => c.fn_ = p.text(src).trim().to_string(),
        "N" => c.n = p.fields(src),
        "ORG" => c.org = p.fields(src),
        "TITLE" => c.title = p.text(src).trim().to_string(),
        "TEL" => {
            let v = p.text(src);
            let v = v.trim().trim_start_matches("tel:");
            if !v.is_empty() {
                c.phones.push(labelled(p, v));
            }
        }
        "EMAIL" => {
            let v = p.text(src);
            if !v.trim().is_empty() {
                c.emails.push(labelled(p, v.trim()));
            }
        }
        "ADR" => {
            let f = p.fields(src);
            let get = |i: usize| f.get(i).map(|s| s.trim()).unwrap_or("");
            // PO box, extended, street, locality, region, postal code, country.
            let mut lines: Vec<String> = Vec::new();
            for l in [get(0), get(1), get(2)] {
                lines.extend(l.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
            }
            let town = [get(3), get(4), get(5)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
            for l in [town.as_str(), get(6)] {
                if !l.is_empty() {
                    lines.push(l.to_string());
                }
            }
            if !lines.is_empty() {
                let k = kind(p);
                if !k.is_empty() {
                    lines[0] = format!("{}  ({k})", lines[0]);
                }
                c.addresses.push(lines.join("\n"));
            }
        }
        "URL" => {
            let v = p.text(src);
            if !v.trim().is_empty() {
                c.urls.push(v.trim().to_string());
            }
        }
        "BDAY" => c.bday = birthday(p.value(src).trim()),
        "NOTE" => c.note = p.text(src),
        "PHOTO" => {
            let inline = p.param("ENCODING").is_some_and(|e| e.eq_ignore_ascii_case("b") || e.eq_ignore_ascii_case("BASE64"))
                || src.get(p.raw.start..p.raw.start + 5) == Some(b"data:".as_slice());
            if inline && c.photo.is_none() {
                c.photo = Some(p.raw.clone());
            }
        }
        _ => {}
    }
}

/// "1985-04-12" or "19850412" as "12 Apr 1985"; "--0412" (no year) as "12 Apr".
fn birthday(v: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let digits: String = v.split('T').next().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).collect();
    let (year, rest) = match (v.starts_with("--"), digits.len()) {
        (true, 4) => (None, digits.cut(..)),
        (false, 8) => (Some(digits.cut(..4)), digits.cut(4..)),
        _ => return v.to_string(),
    };
    let (m, d) = (rest.cut(..2).parse::<usize>().unwrap_or(0), rest.cut(2..).parse::<u32>().unwrap_or(0));
    if !(1..=12).contains(&m) || d == 0 {
        return v.to_string();
    }
    match year {
        Some(y) => format!("{d} {} {y}", MONTHS[m - 1]),
        None => format!("{d} {}", MONTHS[m - 1]),
    }
}

fn card(cards: &mut Cards, c: &Contact, src: &[u8]) {
    let from_n = || {
        // Family; given; additional; prefix; suffix.
        let g = |i: usize| c.n.get(i).map(|s| s.trim()).unwrap_or("");
        [g(3), g(1), g(2), g(0), g(4)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ")
    };
    let org = c.org.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let name = if !c.fn_.is_empty() { c.fn_.clone() } else { from_n() };
    let name = if name.is_empty() { org.clone() } else { name };
    cards.start(None, if name.is_empty() { "(No name)" } else { &name });
    let sub = [c.title.as_str(), org.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>();
    if name != org || !c.title.is_empty() {
        cards.subtitle(&sub.join(", "));
    }
    if let Some(range) = &c.photo {
        // The size comes from the picture's header, decoded from its first 6 KB of base64 only
        // (4.5 KB of picture); past that, the photo is drawn in a square.
        let head_end = (range.start + 6 * 1024).min(range.end);
        let head = decode_base64(src, range.start..head_end);
        let (w, h) = picture::size(&head).unwrap_or((PHOTO_PX, PHOTO_PX));
        let scale = (PHOTO_PX as f64 / w.max(h) as f64).min(1.0);
        let px = |v: i32| ((v as f64 * scale).round() as i32).max(1);
        cards.photo(range.clone(), px(w), px(h));
    }
    let plural = |n: usize, one: &'static str, many: &'static str| if n == 1 { one } else { many };
    cards.row(plural(c.phones.len(), "Phone", "Phones"), &c.phones.join("\n"));
    cards.row(plural(c.emails.len(), "Email", "Emails"), &c.emails.join("\n"));
    for a in &c.addresses {
        cards.row("Address", a);
    }
    cards.row(plural(c.urls.len(), "Website", "Websites"), &c.urls.join("\n"));
    cards.row("Birthday", &c.bday);
    cards.note(&c.note);
}

#[cfg(test)]
mod tests {
    use super::birthday;

    #[test]
    fn birthdays() {
        assert_eq!(birthday("1985-04-12"), "12 Apr 1985");
        assert_eq!(birthday("19850412"), "12 Apr 1985");
        assert_eq!(birthday("--0412"), "12 Apr");
        assert_eq!(birthday("circa 1900"), "circa 1900");
    }
}
