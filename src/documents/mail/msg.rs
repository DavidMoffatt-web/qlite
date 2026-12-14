//! Outlook items (.msg): an OLE compound file holding MAPI properties ([MS-OXMSG]). Each
//! variable-size property is a stream named `__substg1.0_<id><type>`; fixed-size ones (times,
//! numbers, flags) sit in the storage's `__properties_version1.0` stream. Recipients and
//! attachments are sub-storages, an attached email is a nested message storage, and named
//! properties (a meeting's location, a task's due date) are mapped through `__nameid_version1.0`.
//!
//! Only what the Preview shows is read at open; attachment streams are copied out on demand.

use std::{
    cell::RefCell,
    collections::HashMap,
    io::{self, Cursor, Read, Seek},
    path::Path,
    rc::Rc,
};

use cfb::CompoundFile;

use super::{mime, rtf, Attachment, Body, Content, Copier, Message, MAX_DEPTH};
use crate::documents::{
    codec::charset,
    locale::{self, CivilTime},
};

// Property ids.
const MESSAGE_CLASS: u16 = 0x001A;
const SUBJECT: u16 = 0x0037;
const CLIENT_SUBMIT_TIME: u16 = 0x0039;
const SENT_REPRESENTING_NAME: u16 = 0x0042;
const START_DATE: u16 = 0x0060;
const END_DATE: u16 = 0x0061;
const SENT_REPRESENTING_EMAIL: u16 = 0x0065;
const SENDER_NAME: u16 = 0x0C1A;
const SENDER_EMAIL: u16 = 0x0C1F;
const RECIPIENT_TYPE: u16 = 0x0C15;
const DISPLAY_CC: u16 = 0x0E03;
const DISPLAY_TO: u16 = 0x0E04;
const DELIVERY_TIME: u16 = 0x0E06;
const BODY: u16 = 0x1000;
const RTF_COMPRESSED: u16 = 0x1009;
const BODY_HTML: u16 = 0x1013;
const DISPLAY_NAME: u16 = 0x3001;
const EMAIL_ADDRESS: u16 = 0x3003;
const CREATION_TIME: u16 = 0x3007;
const ATTACH_DATA: u16 = 0x3701;
const ATTACH_FILENAME: u16 = 0x3704;
const ATTACH_METHOD: u16 = 0x3705;
const ATTACH_LONG_FILENAME: u16 = 0x3707;
const ATTACH_CONTENT_ID: u16 = 0x3712;
const SMTP_ADDRESS: u16 = 0x39FE;
const BUSINESS_PHONE: u16 = 0x3A08;
const HOME_PHONE: u16 = 0x3A09;
const COMPANY: u16 = 0x3A16;
const JOB_TITLE: u16 = 0x3A17;
const MOBILE_PHONE: u16 = 0x3A1C;
const INTERNET_CPID: u16 = 0x3FDE;
const MESSAGE_CODEPAGE: u16 = 0x3FFD;
const SENDER_SMTP: u16 = 0x5D01;
const SENT_REPRESENTING_SMTP: u16 = 0x5D02;
const ATTACHMENT_HIDDEN: u16 = 0x7FFE;

const ATTACH_EMBEDDED_MSG: i64 = 5;

// Property types.
const PT_LONG: u16 = 0x0003;
const PT_BOOLEAN: u16 = 0x000B;
const PT_STRING8: u16 = 0x001E;
const PT_UNICODE: u16 = 0x001F;
const PT_SYSTIME: u16 = 0x0040;
const PT_BINARY: u16 = 0x0102;

/// Named property sets, as their GUIDs are stored (little-endian fields).
const PSETID_APPOINTMENT: [u8; 16] = guid(0x0006_2002);
const PSETID_TASK: [u8; 16] = guid(0x0006_2003);
const PSETID_ADDRESS: [u8; 16] = guid(0x0006_2004);

const fn guid(data1: u32) -> [u8; 16] {
    let d = data1.to_le_bytes();
    [d[0], d[1], d[2], d[3], 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46]
}

// Named property ids within their sets.
const LID_LOCATION: u32 = 0x8208;
const LID_APPT_START: u32 = 0x820D;
const LID_APPT_END: u32 = 0x820E;
const LID_TASK_STATUS: u32 = 0x8101;
const LID_TASK_START: u32 = 0x8104;
const LID_TASK_DUE: u32 = 0x8105;
const LID_EMAIL1: u32 = 0x8083;

type Shared<F> = Rc<RefCell<CompoundFile<F>>>;

pub fn read(path: &Path, depth: usize) -> Result<Message, String> {
    let file = crate::documents::file_access::open(path).map_err(|e| e.to_string())?;
    let cf = CompoundFile::open(file).map_err(|_| "This isn't an Outlook item (not a compound file)".to_string())?;
    Reader::new(cf).message("/", true, depth)
}

/// A .msg file held in memory (an attached .msg file).
pub fn read_bytes(bytes: Vec<u8>, depth: usize) -> Result<Message, String> {
    let cf = CompoundFile::open(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    Reader::new(cf).message("/", true, depth)
}

struct Reader<F> {
    cf: Shared<F>,
    /// (property set GUID, LID) to the property id used in this file.
    named: HashMap<([u8; 16], u32), u16>,
}

/// One storage's fixed-size properties: id to (type, 8 raw bytes).
type Fixed = HashMap<u16, (u16, [u8; 8])>;

impl<F: Read + Seek + 'static> Reader<F> {
    fn new(cf: CompoundFile<F>) -> Self {
        let mut r = Reader { cf: Rc::new(RefCell::new(cf)), named: HashMap::new() };
        r.named = r.read_named();
        r
    }

    fn stream(&self, path: &str) -> Option<Vec<u8>> {
        let mut cf = self.cf.borrow_mut();
        let mut s = cf.open_stream(path).ok()?;
        // The length is the file's claim: don't reserve more than a sane amount up front.
        let mut v = Vec::with_capacity((s.len() as usize).min(16 << 20));
        s.read_to_end(&mut v).ok()?;
        Some(v)
    }

    fn stream_len(&self, path: &str) -> Option<u64> {
        self.cf.borrow().entry(path).ok().filter(|e| e.is_stream()).map(|e| e.len())
    }

    fn exists(&self, path: &str) -> bool {
        self.cf.borrow().exists(path)
    }

    fn children(&self, base: &str, prefix: &str) -> Vec<String> {
        let cf = self.cf.borrow();
        let Ok(dir) = cf.read_storage(base) else { return Vec::new() };
        let mut v: Vec<String> =
            dir.filter(|e| e.is_storage() && e.name().starts_with(prefix)).map(|e| join(base, e.name())).collect();
        v.sort();
        v
    }

    fn read_named(&self) -> HashMap<([u8; 16], u32), u16> {
        let mut map = HashMap::new();
        let (Some(guids), Some(entries)) = (
            self.stream("/__nameid_version1.0/__substg1.0_00020102"),
            self.stream("/__nameid_version1.0/__substg1.0_00030102"),
        ) else {
            return map;
        };
        for e in entries.chunks_exact(8) {
            let lid = u32::from_le_bytes([e[0], e[1], e[2], e[3]]);
            let gk = u16::from_le_bytes([e[4], e[5]]);
            let index = u16::from_le_bytes([e[6], e[7]]);
            if gk & 1 != 0 {
                continue; // a string-named property: none of ours
            }
            let gi = (gk >> 1) as usize;
            if gi < 3 {
                continue;
            }
            let Some(g) = guids.get((gi - 3) * 16..(gi - 2) * 16) else { continue };
            let mut id = [0u8; 16];
            id.copy_from_slice(g);
            map.insert((id, lid), 0x8000u16.wrapping_add(index));
        }
        map
    }

    fn fixed(&self, base: &str, header: usize) -> Fixed {
        let mut map = HashMap::new();
        let Some(data) = self.stream(&join(base, "__properties_version1.0")) else { return map };
        for e in data.get(header..).unwrap_or(&[]).chunks_exact(16) {
            let ty = u16::from_le_bytes([e[0], e[1]]);
            let id = u16::from_le_bytes([e[2], e[3]]);
            let mut v = [0u8; 8];
            v.copy_from_slice(&e[8..16]);
            map.insert(id, (ty, v));
        }
        map
    }

    /// A string property, Unicode or 8-bit in `codepage`.
    fn string(&self, base: &str, id: u16, codepage: u32) -> Option<String> {
        if let Some(b) = self.stream(&prop_path(base, id, PT_UNICODE)) {
            return Some(charset::utf16le(&b).trim_end_matches('\0').to_string());
        }
        let b = self.stream(&prop_path(base, id, PT_STRING8))?;
        Some(charset::decode_codepage(&b, codepage).trim_end_matches('\0').to_string())
    }

    fn binary(&self, base: &str, id: u16) -> Option<Vec<u8>> {
        self.stream(&prop_path(base, id, PT_BINARY))
    }

    fn message(&self, base: &str, top: bool, depth: usize) -> Result<Message, String> {
        let fixed = self.fixed(base, if top { 32 } else { 24 });
        if !self.exists(&join(base, "__properties_version1.0")) {
            return Err("This compound file isn't an Outlook item".to_string());
        }
        let cp = long(&fixed, MESSAGE_CODEPAGE).or_else(|| long(&fixed, INTERNET_CPID)).unwrap_or(0) as u32;
        let s = |id| self.string(base, id, cp).filter(|v| !v.trim().is_empty());
        let named = |set: [u8; 16], lid: u32| self.named.get(&(set, lid)).copied();

        let class = s(MESSAGE_CLASS).unwrap_or_default();
        let name = s(SENT_REPRESENTING_NAME).or_else(|| s(SENDER_NAME)).unwrap_or_default();
        let email = [SENT_REPRESENTING_SMTP, SENT_REPRESENTING_EMAIL, SENDER_SMTP, SENDER_EMAIL]
            .into_iter()
            .filter_map(&s)
            .find(|e| e.contains('@') && !e.starts_with('/'));
        let (to, cc) = self.recipients(base, cp);
        let mut m = Message {
            subject: s(SUBJECT).unwrap_or_default(),
            from: person(&name, email.as_deref()),
            to: if to.is_empty() { s(DISPLAY_TO).unwrap_or_default() } else { to },
            cc: if cc.is_empty() { s(DISPLAY_CC).unwrap_or_default() } else { cc },
            date: [CLIENT_SUBMIT_TIME, DELIVERY_TIME, CREATION_TIME].into_iter().find_map(|id| time(&fixed, id)),
            ..Message::default()
        };

        // Other Outlook items: the header lines that matter for them.
        let class_l = class.to_ascii_lowercase();
        if class_l.starts_with("ipm.schedule.meeting") || class_l.starts_with("ipm.appointment") {
            let start = named(PSETID_APPOINTMENT, LID_APPT_START).and_then(|id| time(&fixed, id)).or_else(|| time(&fixed, START_DATE));
            let end = named(PSETID_APPOINTMENT, LID_APPT_END).and_then(|id| time(&fixed, id)).or_else(|| time(&fixed, END_DATE));
            if let Some(start) = start {
                m.extra.push(("When".to_string(), when(start, end)));
            }
            if let Some(loc) = named(PSETID_APPOINTMENT, LID_LOCATION).and_then(&s) {
                m.extra.push(("Where".to_string(), loc));
            }
        } else if class_l.starts_with("ipm.contact") {
            if m.subject.is_empty() {
                m.subject = s(DISPLAY_NAME).unwrap_or_default();
            }
            let email = named(PSETID_ADDRESS, LID_EMAIL1).and_then(&s);
            let fields = [("Email", email), ("Company", s(COMPANY)), ("Job title", s(JOB_TITLE))];
            let phones = [("Business", s(BUSINESS_PHONE)), ("Mobile", s(MOBILE_PHONE)), ("Home", s(HOME_PHONE))];
            for (k, v) in fields.into_iter().chain(phones) {
                if let Some(v) = v {
                    m.extra.push((k.to_string(), v));
                }
            }
        } else if class_l.starts_with("ipm.task") {
            if let Some(t) = named(PSETID_TASK, LID_TASK_START).and_then(|id| time(&fixed, id)) {
                m.extra.push(("Start".to_string(), date_only(t)));
            }
            if let Some(t) = named(PSETID_TASK, LID_TASK_DUE).and_then(|id| time(&fixed, id)) {
                m.extra.push(("Due".to_string(), date_only(t)));
            }
            if let Some(st) = named(PSETID_TASK, LID_TASK_STATUS).and_then(|id| long(&fixed, id)) {
                let st = ["Not started", "In progress", "Completed", "Waiting on someone else", "Deferred"].get(st as usize);
                if let Some(st) = st {
                    m.extra.push(("Status".to_string(), st.to_string()));
                }
            }
        }

        m.body = self.body(base, cp, &fixed);
        m.attachments = self.attachments(base, cp, depth);
        Ok(m)
    }

    fn body(&self, base: &str, cp: u32, fixed: &Fixed) -> Body {
        let html_cp = long(fixed, INTERNET_CPID).map(|c| c as u32).unwrap_or(if cp == 0 { 65001 } else { cp });
        if let Some(b) = self.binary(base, BODY_HTML) {
            return Body::Html(charset::decode_codepage(&b, html_cp));
        }
        if let Some(h) = self.string(base, BODY_HTML, cp) {
            return Body::Html(h);
        }
        let plain = self.string(base, BODY, cp).filter(|b| !b.trim().is_empty());
        if let Some(rtf) = self.binary(base, RTF_COMPRESSED).and_then(|c| rtf::decompress(&c).ok()) {
            if let Some(html) = rtf::html(&rtf) {
                return Body::Html(html);
            }
            if !rtf::from_text(&rtf) {
                return Body::Rtf(rtf);
            }
            if plain.is_none() {
                return Body::Text(rtf::text(&rtf));
            }
        }
        plain.map(Body::Text).unwrap_or_default()
    }

    /// To and Cc lines: "Name <address>; ..." from the recipient storages.
    fn recipients(&self, base: &str, cp: u32) -> (String, String) {
        let (mut to, mut cc) = (Vec::new(), Vec::new());
        for r in self.children(base, "__recip_version1.0_#") {
            let fixed = self.fixed(&r, 8);
            let name = self.string(&r, DISPLAY_NAME, cp).unwrap_or_default();
            let email = [SMTP_ADDRESS, EMAIL_ADDRESS]
                .into_iter()
                .filter_map(|id| self.string(&r, id, cp))
                .find(|e| e.contains('@') && !e.starts_with('/'));
            let p = person(&name, email.as_deref());
            if p.is_empty() {
                continue;
            }
            match long(&fixed, RECIPIENT_TYPE).unwrap_or(1) & 0x0F {
                2 => cc.push(p),
                3 => {} // Bcc stays private
                _ => to.push(p),
            }
        }
        (to.join("; "), cc.join("; "))
    }

    fn attachments(&self, base: &str, cp: u32, depth: usize) -> Vec<Attachment> {
        let mut out = Vec::new();
        for a in self.children(base, "__attach_version1.0_#") {
            let fixed = self.fixed(&a, 8);
            let s = |id| self.string(&a, id, cp).filter(|v| !v.trim().is_empty());
            let method = long(&fixed, ATTACH_METHOD).unwrap_or(1);
            let hidden = boolean(&fixed, ATTACHMENT_HIDDEN);
            let content_id = s(ATTACH_CONTENT_ID).map(|c| mime::clean_cid(&c)).filter(|c| !c.is_empty());
            let embedded = join(&a, "__substg1.0_3701000D");
            if method == ATTACH_EMBEDDED_MSG && self.exists(&embedded) {
                if depth >= MAX_DEPTH {
                    continue;
                }
                let Ok(nested) = self.message(&embedded, false, depth + 1) else { continue };
                let name = s(DISPLAY_NAME)
                    .map(|n| if n.to_ascii_lowercase().ends_with(".msg") { n } else { format!("{n}.msg") })
                    .unwrap_or_else(|| mime::attached_name(&nested.subject).replace(".eml", ".msg"));
                out.push(Attachment { name, content_id, hidden, size: 0, content: Content::Message(Box::new(nested)) });
                continue;
            }
            let name = s(ATTACH_LONG_FILENAME)
                .or_else(|| s(ATTACH_FILENAME))
                .or_else(|| s(DISPLAY_NAME))
                .unwrap_or_else(|| format!("attachment {}", out.len() + 1));
            let data = prop_path(&a, ATTACH_DATA, PT_BINARY);
            let size = self.stream_len(&data).unwrap_or(0);
            let copier: Copier = {
                let cf = self.cf.clone();
                let data = data.clone();
                Rc::new(move |w: &mut dyn io::Write| {
                    let mut cf = cf.borrow_mut();
                    let mut s = cf.open_stream(&data).map_err(|_| io::Error::other("This attachment has no data"))?;
                    io::copy(&mut s, w).map(|_| ())
                })
            };
            let content = match super::nested_ext(&name).as_str() {
                "msg" | "eml" if depth < MAX_DEPTH && size <= super::MAX_ATTACHMENT => {
                    match self.stream(&data).and_then(|b| super::nested_from_bytes(&name, b, depth + 1)) {
                        Some(m) => Content::Message(Box::new(m)),
                        None => Content::Data(copier),
                    }
                }
                _ => Content::Data(copier),
            };
            out.push(Attachment { name, content_id, hidden, size, content });
        }
        out
    }
}

fn join(base: &str, name: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

fn prop_path(base: &str, id: u16, ty: u16) -> String {
    join(base, &format!("__substg1.0_{id:04X}{ty:04X}"))
}

fn long(f: &Fixed, id: u16) -> Option<i64> {
    f.get(&id).filter(|(t, _)| *t == PT_LONG).map(|(_, v)| i32::from_le_bytes([v[0], v[1], v[2], v[3]]) as i64)
}

fn boolean(f: &Fixed, id: u16) -> bool {
    f.get(&id).is_some_and(|(t, v)| *t == PT_BOOLEAN && v[0] != 0)
}

/// A PT_SYSTIME (FILETIME: 100 ns since 1601) as UTC.
fn time(f: &Fixed, id: u16) -> Option<CivilTime> {
    let (t, v) = f.get(&id)?;
    if *t != PT_SYSTIME {
        return None;
    }
    let ft = u64::from_le_bytes(*v);
    if ft == 0 || ft >= 0x7FFF_FFFF_FFFF_0000 {
        return None;
    }
    let secs = (ft / 10_000_000) as i64 - 11_644_473_600;
    Some(crate::documents::file_card::civil(secs))
}

fn person(name: &str, email: Option<&str>) -> String {
    let name = name.trim();
    match email.map(str::trim) {
        Some(e) if !name.is_empty() && !name.eq_ignore_ascii_case(e) => format!("{name} <{e}>"),
        Some(e) => e.to_string(),
        None => name.to_string(),
    }
}

fn local(t: CivilTime) -> CivilTime {
    (locale::get().local_time)(t)
}

fn date_only(t: CivilTime) -> String {
    // Task dates are stored as midnight UTC of the day meant: show that day.
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

/// "2025-03-04 09:00 - 10:00" (end on another day: "... - 2025-03-05 10:00"), local time.
fn when(start: CivilTime, end: Option<CivilTime>) -> String {
    let s = local(start);
    let mut out = format!("{:04}-{:02}-{:02} {:02}:{:02}", s.year, s.month, s.day, s.hour, s.minute);
    if let Some(e) = end.map(local) {
        if (e.year, e.month, e.day) == (s.year, s.month, s.day) {
            out.push_str(&format!(" - {:02}:{:02}", e.hour, e.minute));
        } else {
            out.push_str(&format!(" - {:04}-{:02}-{:02} {:02}:{:02}", e.year, e.month, e.day, e.hour, e.minute));
        }
    }
    out
}
