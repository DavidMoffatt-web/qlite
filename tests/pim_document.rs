//! Calendar files (.ics) and contact cards (.vcf), shown as cards.

mod support;

use qlite::documents::{self, Document, FixedMeasure, OpenContext, Viewport};
use support::TempDir;

fn open(dir: &TempDir, name: &str, body: &[u8]) -> Box<dyn Document> {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    documents::open(&p, &OpenContext::default())
}

fn all_text(doc: &mut Box<dyn Document>) -> String {
    doc.view(&Viewport::new(800, 100_000), &FixedMeasure).texts().join(" ")
}

const INVITE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:GMT Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T020000\r\nTZOFFSETTO:+0000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nSUMMARY:Budget review\r\nDTSTART;TZID=GMT Standard Time:20261201T090000\r\nDTEND;TZID=GMT Standard Time:20261201T103000\r\nLOCATION:Room 4\\, Level 2\r\nORGANIZER;CN=Sam Lee:mailto:sam@example.com\r\nATTENDEE;CN=Ana;PARTSTAT=ACCEPTED:mailto:ana@example.com\r\nATTENDEE;ROLE=OPT-PARTICIPANT:mailto:bo@example.com\r\nRRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=4\r\nDESCRIPTION:Please bring\\nthe numbers.\r\nBEGIN:VALARM\r\nDESCRIPTION:Reminder\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

#[test]
fn an_invitation_shows_title_when_where_and_who() {
    let dir = TempDir::new("ics");
    let mut doc = open(&dir, "invite.ics", INVITE.as_bytes());
    assert_eq!(doc.kind(), "ics");
    let t = all_text(&mut doc);
    for want in [
        "MEETING INVITATION",
        "Budget review",
        "Tue 1 Dec 2026, 09:00 \u{2013} 10:30 (GMT Standard Time)",
        "Weekly on Tue, 4 times",
        "Room 4, Level 2",
        "Sam Lee <sam@example.com>",
        "Ana <ana@example.com> \u{2013} accepted",
        "bo@example.com (optional)",
        "Please bring",
        "the numbers.",
    ] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
    assert!(!t.contains("Reminder"), "alarm text is not shown: {t}");
}

#[test]
fn utc_times_become_local_and_all_day_events_show_dates() {
    let dir = TempDir::new("ics2");
    let body = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Call\nDTSTART:20260310T140000Z\nDTEND:20260310T143000Z\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:Offsite\nDTSTART;VALUE=DATE:20260401\nDTEND;VALUE=DATE:20260404\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:Holiday\nDTSTART;VALUE=DATE:20261225\nDTEND;VALUE=DATE:20261226\nEND:VEVENT\nEND:VCALENDAR\n";
    let mut doc = open(&dir, "cal.ics", body.as_bytes());
    let t = all_text(&mut doc);
    // Off Windows local time is UTC.
    assert!(t.contains("Tue 10 Mar 2026, 14:00 \u{2013} 14:30"), "{t}");
    assert!(t.contains("Wed 1 Apr 2026 \u{2013} Fri 3 Apr 2026 (all day)"), "{t}");
    assert!(t.contains("Fri 25 Dec 2026 (all day)"), "{t}");
}

#[test]
fn a_big_calendar_shows_200_events_and_says_so() {
    let dir = TempDir::new("ics3");
    let mut body = String::from("BEGIN:VCALENDAR\n");
    for i in 0..250 {
        body.push_str(&format!("BEGIN:VEVENT\nSUMMARY:Event {i}\nDTSTART:20260101T090000\nEND:VEVENT\n"));
    }
    body.push_str("END:VCALENDAR\n");
    let mut doc = open(&dir, "big.ics", body.as_bytes());
    let t = all_text(&mut doc);
    assert!(t.contains("Event 199") && !t.contains("Event 200"), "{t}");
    assert!(t.contains("Only the first 200 events are shown"), "{t}");
}

#[test]
fn a_contact_shows_name_company_phones_emails_and_address() {
    let dir = TempDir::new("vcf");
    let body = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Lee;Sam;;Dr.;\r\nFN:Dr. Sam Lee\r\nORG:Example Ltd;Finance\r\nTITLE:Controller\r\nTEL;TYPE=CELL:+44 7700 900123\r\nTEL;TYPE=WORK,VOICE:+44 20 7946 0000\r\nitem1.EMAIL;TYPE=INTERNET,WORK:sam@example.com\r\nADR;TYPE=WORK:;;1 Main St;London;;EC1A 1BB;United Kingdom\r\nBDAY:1985-04-12\r\nNOTE:Prefers email.\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:2.1\r\nN:M\u{fc}ller;J\u{fc}rgen\r\nTEL;HOME:123\r\nEND:VCARD\r\n";
    let mut doc = open(&dir, "people.vcf", body.as_bytes());
    assert_eq!(doc.kind(), "vcf");
    let t = all_text(&mut doc);
    for want in [
        "Dr. Sam Lee",
        "Controller, Example Ltd, Finance",
        "+44 7700 900123  (Mobile)",
        "+44 20 7946 0000  (Work)",
        "sam@example.com  (Work)",
        "1 Main St  (Work)",
        "London EC1A 1BB",
        "United Kingdom",
        "12 Apr 1985",
        "Prefers email.",
        "J\u{fc}rgen M\u{fc}ller",
        "123  (Home)",
    ] {
        assert!(t.contains(want), "{want:?} missing from {t}");
    }
}

#[test]
fn an_embedded_photo_is_a_picture_and_a_web_photo_is_not_fetched() {
    let dir = TempDir::new("vcf2");
    // A 1x1 PNG.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    let body = format!(
        "BEGIN:VCARD\nVERSION:3.0\nFN:A\nPHOTO;ENCODING=b;TYPE=PNG:{}\n {}\nEND:VCARD\nBEGIN:VCARD\nVERSION:4.0\nFN:B\nPHOTO:https://example.com/b.jpg\nEND:VCARD\n",
        &png[..40],
        &png[40..]
    );
    let mut doc = open(&dir, "photo.vcf", body.as_bytes());
    let f = support::view_until(|| doc.view(&Viewport::new(800, 2000), &FixedMeasure), |f| f.texts().contains(&"Picture"));
    // Off Windows there is no decoder, so the photo shows as a placeholder box labelled Picture.
    assert_eq!(f.texts().iter().filter(|s| **s == "Picture").count(), 1, "{:?}", f.texts());
}

#[test]
fn files_that_are_not_calendars_or_contacts_get_a_file_card() {
    let dir = TempDir::new("pim-bad");
    assert_eq!(open(&dir, "x.ics", b"hello").kind(), "file-card");
    assert_eq!(open(&dir, "x.vcf", b"hello").kind(), "file-card");
}

#[test]
fn a_date_with_odd_characters_is_skipped_not_a_crash() {
    let dir = TempDir::new("ics-odd-date");
    // A 3-byte character where the year and month meet, and a 2-byte one in a time.
    let body = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Odd\nDTSTART:20\u{20ac}601T0900\nDTEND:20260101T0\u{e9}00\nEND:VEVENT\nEND:VCALENDAR\n";
    let mut doc = open(&dir, "odd.ics", body.as_bytes());
    assert_eq!(doc.kind(), "ics");
    assert!(all_text(&mut doc).contains("Odd"));
}
