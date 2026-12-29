//! What holds for every kind of file qlite previews, checked on one sample of each. A format
//! added without a sample fails here, so these keep covering all of them.

mod support;
#[path = "support/samples.rs"]
mod samples;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use qlite::{
    copy_out::ZONE_STREAM,
    documents::{
        self,
        select::Kind,
        file_access::{self, Asked, TestBroker},
        media, theme,
        thumb_pacing::Repaint,
        Align, Document, Embedded, FixedMeasure, Frame, Host, Item, Measure, Nav, OpenContext, TextStyle, ViewMode, Viewport,
    },
    preview::{Click, Preview},
    settings::{Settings, Shown, TypeSet, DEFAULT_FILE, TYPES},
    shown::ShownFile,
};
use samples::Sample;
use support::{write_zip, TempDir};

/// Formats with no sample: `pdf` needs Windows' pdfium.dll and is registered only there, and
/// a folder isn't a file.
const NO_SAMPLE: &[&str] = &["pdf", "folder"];

const ARCHIVE: &str = "zip";

fn ctx() -> OpenContext {
    OpenContext { host: Host { platform: &samples::PLATFORM, picture_thread: false, ..Host::INLINE }, ..OpenContext::default() }
}

#[test]
fn every_format_has_a_sample_that_opens() {
    let all = samples::all();
    for f in documents::formats().iter().filter(|f| !NO_SAMPLE.contains(&f.name)) {
        assert!(all.iter().any(|s| s.format == f.name), "{}: add a sample of it to tests/support/samples.rs", f.name);
    }
    let dir = TempDir::new("every");
    let mut wrong = Vec::new();
    for s in &all {
        let p = dir.join(&s.file);
        std::fs::write(&p, s.bytes(&s.seed)).unwrap();
        assert_eq!(documents::type_of(&p), s.format, "{}", s.name());
        let mut doc = documents::open(&p, &ctx());
        let t = doc.view(&Viewport::new(900, 4000), &FixedMeasure).texts().join(" ");
        if doc.kind() != s.kind || !t.contains(s.shows) {
            wrong.push(format!("{}: {} {t:.200}", s.name(), doc.kind()));
        }
    }
    assert!(wrong.is_empty(), "samples that don't open as they should:\n{}", wrong.join("\n"));
}

/// Writes every sample to `dir`, each in a folder of its own.
fn on_disk(dir: &TempDir) -> Vec<(Sample, PathBuf)> {
    let write = |(i, s): (usize, Sample)| {
        let folder = dir.join(&i.to_string());
        std::fs::create_dir(&folder).unwrap();
        let p = folder.join(&s.file);
        std::fs::write(&p, s.bytes(&s.seed)).unwrap();
        (s, p)
    };
    samples::all().into_iter().enumerate().map(write).collect()
}

/// Paints as the window does until the preview asks for no more, and returns the last frame;
/// `None` if it never stops asking.
fn settle(shown: &mut Preview, width: i32, height: i32) -> Option<Frame> {
    (0..60).find_map(|_| {
        let frame = shown.paint(width, height, &FixedMeasure).0;
        (shown.repaint() == Repaint::No && !shown.document().busy()).then_some(frame)
    })
}

/// A Preview of `path` that has finished painting.
fn preview(path: &Path, ctx: &OpenContext) -> Preview {
    let mut shown = Preview::new(documents::open(path, ctx));
    settle(&mut shown, 700, 500);
    shown
}

fn copied(shown: &mut Preview) -> Option<String> {
    shown.select_all();
    shown.copy(&FixedMeasure)
}

/// Runs `check` on every sample and fails with all that went wrong, not only the first.
fn each(dir: &str, check: impl Fn(&Sample, &Path) -> Result<(), String>) {
    let dir = TempDir::new(dir);
    let wrong: Vec<String> =
        on_disk(&dir).iter().filter_map(|(s, p)| check(s, p).err().map(|e| format!("{}: {e}", s.name()))).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A preview that never stops repainting keeps a processor core busy while it is open.
#[test]
fn every_preview_settles() {
    each("every-settles", |_, p| {
        for (width, height) in [(700, 500), (160, 120), (1, 1), (3000, 2000)] {
            for thumbnails in [false, true] {
                let mut shown = Preview::new(documents::open(p, &ctx()));
                shown.set_thumbnails(thumbnails);
                let first = settle(&mut shown, width, height).ok_or(format!("never stops painting at {width} x {height}"))?;
                let again = settle(&mut shown, width, height);
                if again.as_ref() != Some(&first) {
                    return Err(format!("draws something else when painted again at {width} x {height}"));
                }
            }
        }
        Ok(())
    });
}

/// What is copied is what the document says, however it is being looked at. (Spaces and tabs
/// aside: they stand for the gaps between columns, which follow the window's width.)
#[test]
fn copied_text_does_not_depend_on_the_view() {
    each("every-copy", |_, p| {
        let mut shown = preview(p, &ctx());
        let want = copied(&mut shown);
        for mode in [ViewMode::Fill, ViewMode::Fit] {
            for (width, height) in [(700, 500), (1600, 1200)] {
                let mut shown = Preview::new(documents::open(p, &ctx()));
                shown.set_mode(mode);
                settle(&mut shown, width, height);
                let got = copied(&mut shown);
                let words = |t: &Option<String>| t.as_ref().map(|t| t.replace([' ', '\t'], ""));
                if words(&got) != words(&want) {
                    return Err(format!("{mode:?} at {width} x {height} copies {got:.200?}, not {want:.200?}"));
                }
            }
        }
        Ok(())
    });
}

/// Every text drawn can be scrolled to: none lies past the edge of what the frame says it is.
#[test]
fn no_text_is_past_the_edge() {
    each("every-edge", |_, p| {
        for width in [250, 700] {
            let mut doc = documents::open(p, &ctx());
            let f = doc.view(&Viewport::new(width, 4000), &FixedMeasure);
            let edge = f.extent.width.max(width);
            for i in &f.items {
                if let Item::Text { rect, text, .. } = i {
                    if !text.trim().is_empty() && (rect.x < 0 || rect.x >= edge) {
                        return Err(format!("{text:.60?} at x {} of {edge}, in a window {width} wide", rect.x));
                    }
                }
            }
        }
        Ok(())
    });
}

/// A drag along a line copies that line's words, wherever the document is scrolled to and in
/// Fill and Fit, whose pages are laid out differently.
#[test]
fn a_drag_copies_the_words_it_covers() {
    let tried = std::cell::Cell::new(0);
    each("every-drag", |_, p| {
        for mode in [ViewMode::Fill, ViewMode::Fit] {
            for to in [Nav::Home, Nav::End] {
                let mut shown = Preview::new(documents::open(p, &ctx()));
                shown.set_mode(mode);
                settle(&mut shown, 700, 500);
                shown.navigate(to);
                settle(&mut shown, 700, 500);
                if shown.selects() != Kind::Text {
                    continue;
                }
                // Without labels and strips, and not where a click opens something.
                let vp = shown.viewport();
                let text = shown.document_mut().view(&Viewport { text_only: true, ..vp }, &FixedMeasure);
                let line = text.items.iter().rev().find_map(|i| match i {
                    Item::Text { rect, text, style } if style.align == Align::Left && rect.y > 60 && rect.bottom() < 500 => {
                        let plain = text.trim().len() > 3 && text.is_ascii() && !text.starts_with(' ');
                        let opens = plain && shown.document_mut().clickable_at(&vp, &FixedMeasure, rect.x + 1, rect.y + rect.h / 2);
                        (plain && !opens).then_some((*rect, text.trim(), style))
                    }
                    _ => None,
                });
                let Some((rect, text, style)) = line else { continue };
                let y = rect.y + rect.h / 2;
                let _ = shown.press(rect.x + 1, y, Click::Plain, &FixedMeasure);
                shown.drag(rect.x + FixedMeasure.text_width(text, style) + 2, y, &FixedMeasure);
                shown.release();
                let got = shown.copy(&FixedMeasure).unwrap_or_default();
                let words = |t: &str| t.split_whitespace().collect::<String>();
                if !words(&got).contains(&words(text)) {
                    return Err(format!("{mode:?}, {to:?}: a drag over {text:?} copies {got:.80?}"));
                }
                tried.set(tried.get() + 1);
            }
        }
        Ok(())
    });
    assert!(tried.get() > 60, "only {} lines found to drag along", tried.get());
}

/// [`FixedMeasure`], with Chinese characters as wide as they are high, as fonts have them.
struct Wide;

impl Measure for Wide {
    fn text_width(&self, text: &str, style: &TextStyle) -> i32 {
        let wide = text.chars().filter(|c| *c >= '\u{2E80}').count() as i32;
        let narrow: String = text.chars().filter(|c| *c < '\u{2E80}').collect();
        FixedMeasure.text_width(&narrow, style) + wide * style.size
    }
    fn line_height(&self, style: &TextStyle) -> i32 {
        FixedMeasure.line_height(style)
    }
}

/// Long lines go on in the next row at the window's edge, whatever language they are in.
#[test]
fn long_lines_wrap_inside_the_window() {
    let dir = TempDir::new("every-wrap");
    let mut wrong = Vec::new();
    for (language, line) in [("Chinese", "潮水退了船还在".repeat(60)), ("English", "The tide went out ".repeat(60))] {
        for (file, body) in [
            ("a.txt", line.clone()),
            ("a.rs", format!("// {line}\nlet s = \"{line}\";")),
            ("a.json", format!("{{\"a\": \"{line}\"}}")),
            ("a.md", format!("# {line}\n\n{line}\n\n- {line}\n")),
            ("a.eml", format!("Subject: Tide\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{line}\r\n")),
            ("a.html.eml", format!("Subject: Tide\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>{line}</p>\r\n")),
            ("a.vcf", format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Tide\r\nNOTE:{line}\r\nEND:VCARD\r\n")),
        ] {
            let p = dir.join(file);
            std::fs::write(&p, body).unwrap();
            let f = documents::open(&p, &ctx()).view(&Viewport::new(500, 4000), &Wide);
            let past = f.items.iter().find_map(|i| match i {
                Item::Text { rect, text, style } if style.align == Align::Left && rect.x + Wide.text_width(text.trim_end(), style) > 500 => Some(text),
                _ => None,
            });
            if let Some(text) = past {
                wrong.push(format!("{file}, {language}: {text:.60?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "past the edge:\n{}", wrong.join("\n"));
}

/// A switched-off type gives nothing of its own, on its own or inside an archive.
#[test]
fn a_switched_off_type_stays_off_wherever_the_file_is() {
    let dir = TempDir::new("every-off-zip");
    each("every-off", |s, p| {
        if !TYPES.contains(&s.format) {
            return Ok(());
        }
        let off = OpenContext { types: TypeSet::default().without(s.format), ..ctx() };
        let want = if off.types.shown(s.format) == Shown::Text { "text" } else { "file-card" };
        let got = documents::open(p, &off).kind();
        if got != want {
            return Err(format!("opens as {got} with {} off", s.format));
        }
        if s.format == ARCHIVE {
            return Ok(());
        }
        let mut inside = open_inside(&dir, s, p, &off)?;
        let got = front(inside.as_mut()).kind();
        if got != want {
            return Err(format!("opens as {got} from an archive with {} off", s.format));
        }
        // As documents show it inside them (an email its attachments), also under the name of
        // another kind: pictures are read by their header.
        for name in [s.file.as_str(), "other.png"] {
            let p = dir.join(name);
            std::fs::write(&p, s.bytes(&s.seed)).unwrap();
            let got = match documents::open_embedded(&p, &off) {
                Err(_) => continue,
                Ok(Embedded::Picture { .. }) => "a picture",
                Ok(Embedded::Workbook { .. }) => "a workbook",
                Ok(Embedded::Document(d)) => d.kind(),
            };
            let picture = matches!(s.format, "psd" | "svg" | "raw" | "image");
            if got != want && (name == s.file || picture && s.format != "raw") {
                return Err(format!("shows as {got} inside a document, named {name}, with {} off", s.format));
            }
        }
        Ok(())
    });
}

fn front(doc: &mut dyn Document) -> &mut dyn Document {
    if doc.front().is_some() { front(doc.front_mut().unwrap()) } else { doc }
}

/// The sample opened by a click on it in a zip.
fn open_inside(dir: &TempDir, s: &Sample, p: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let zip = dir.join("around.zip");
    write_zip(&zip, &[(&s.file, &std::fs::read(p).unwrap())]);
    let mut doc = documents::open(&zip, ctx);
    let vp = Viewport::new(700, 500);
    let on_name = |i: &Item| match i {
        Item::Text { rect, text, .. } if *text == s.file => Some((rect.x + 2, rect.y + rect.h / 2)),
        _ => None,
    };
    let (x, y) = doc.view(&vp, &FixedMeasure).items.iter().find_map(on_name).ok_or("not listed in the archive")?;
    doc.click(&vp, &FixedMeasure, x, y).ok_or("a click in the archive does nothing")?;
    if doc.inside_path().is_empty() {
        return Err("a click in the archive opens nothing".into());
    }
    Ok(doc)
}

/// What a document can do, as the window asks it.
fn abilities(doc: &mut dyn Document) -> impl PartialEq + std::fmt::Debug {
    let vp = Viewport::new(700, 500);
    doc.view(&vp, &FixedMeasure);
    (
        (doc.tabs(), doc.active_tab(), doc.view_key(), doc.can_wrap(), doc.capped(), doc.show_all().is_some()),
        (doc.page_count(), doc.page_shape(0), doc.thumbnails_costly(), doc.page_at(&vp), doc.repaint_after()),
        (doc.selectable().kind(), doc.stop_before_exit(), doc.media_key(media::PlayKey::Toggle)),
    )
}

/// A file opened from an archive can do all it can on its own.
#[test]
fn a_file_in_an_archive_does_all_it_does_on_its_own() {
    let dir = TempDir::new("every-inside-zip");
    each("every-inside", |s, p| {
        if s.format == ARCHIVE {
            return Ok(());
        }
        let alone = abilities(documents::open(p, &ctx()).as_mut());
        let mut doc = open_inside(&dir, s, p, &ctx())?;
        let inside = abilities(doc.as_mut());
        if format!("{alone:?}") != format!("{inside:?}") {
            return Err(format!("alone {alone:?}, in an archive {inside:?}"));
        }
        Ok(())
    });
}

/// A preview reaches its own file and nothing else, above all not another computer, which
/// would be sent the user's Windows sign-in.
#[test]
fn nothing_but_the_file_itself_is_opened() {
    each("every-broker", |s, p| {
        let folder = p.parent().unwrap();
        let broker = Arc::new(TestBroker::new(folder));
        let _scope = file_access::scoped(broker.clone());
        let mut shown = preview(p, &ctx());
        shown.navigate(Nav::End);
        settle(&mut shown, 700, 500);
        copied(&mut shown);
        for asked in broker.asked() {
            let ok = match &asked {
                // An attachment, which the email wrote to a temporary folder of its own.
                Asked::File(a) if s.format == "mail" && a.to_string_lossy().contains(&format!("qlite-mail-{}-", std::process::id())) => true,
                // The mark Windows keeps with a downloaded file, in the file itself.
                Asked::File(a) if a.as_os_str() == format!("{}{ZONE_STREAM}", p.display()).as_str() => true,
                Asked::File(a) | Asked::OwnFile(a) | Asked::Folder(a) | Asked::Any(a) | Asked::List(a) | Asked::Refresh(a) => a == p,
                Asked::Picture { path, .. } => path.starts_with(folder),
                // Asking the user is what should happen instead of opening.
                Asked::AllowServers(..) => true,
            };
            if !ok {
                return Err(format!("{asked:?}"));
            }
        }
        // A picture goes to Windows' decoders by its bytes there, which has no stand-in here.
        let kind = shown.document().kind();
        if kind != s.kind && s.format != "image" {
            return Err(format!("opens as {kind} in a container"));
        }
        Ok(())
    });
}

/// A pinned window whose file is saved stays where it was: same tab, same place.
#[test]
fn a_reload_changes_nothing_the_user_chose() {
    each("every-reload", |_, p| {
        let mut file = ShownFile::open(p, ctx(), false);
        let tabs = file.preview().document().tabs().len();
        if tabs > 1 {
            file.preview_mut().document_mut().select_tab(tabs - 1);
        }
        settle(file.preview_mut(), 300, 120);
        file.preview_mut().navigate(Nav::PageDown);
        let before = settle(file.preview_mut(), 300, 120);
        let (tab, vp) = (file.preview().document().active_tab(), file.preview().viewport());
        file.reload();
        let after = settle(file.preview_mut(), 300, 120);
        if file.preview().document().active_tab() != tab {
            return Err(format!("on tab {}, not {tab}", file.preview().document().active_tab()));
        }
        if file.preview().viewport() != vp || before != after {
            return Err("shows another place in the file".into());
        }
        Ok(())
    });
}

/// A preview on screen when the theme changes ends up as one opened after it.
#[test]
fn a_change_of_theme_reaches_an_open_preview() {
    each("every-theme", |_, p| {
        for dark in [true, false] {
            theme::set_dark(!dark);
            let mut open = preview(p, &ctx());
            theme::set_dark(dark);
            let followed = settle(&mut open, 700, 500);
            let mut fresh = preview(p, &ctx());
            if followed != settle(&mut fresh, 700, 500) {
                return Err(format!("keeps colours of the other theme when dark becomes {dark}"));
            }
        }
        Ok(())
    });
}

/// Settings changed while a preview is open hold from its next reload, as if it had been
/// opened with them.
#[test]
fn changed_settings_reach_an_open_preview() {
    // The settings file as it comes, with every switch the other way, fewer rows, and Fit for
    // Fill and Fill for Fit, so a new setting is covered from the start. The [types] switches have a test above.
    let mut section = "";
    let turned: Vec<String> = DEFAULT_FILE
        .lines()
        .filter_map(|l| {
            if l.starts_with('[') {
                section = l.trim();
                return Some(l.to_string());
            }
            let (name, value) = l.split_once(" = ").filter(|_| section != "[types]")?;
            let value = match value.split('#').next().unwrap().trim() {
                "true" => "false",
                "false" => "true",
                "\"fill\"" => "\"fit\"",
                "\"fit\"" => "\"fill\"",
                v if v.parse::<u32>().is_ok() => "1",
                _ => return None,
            };
            Some(format!("{name} = {value}"))
        })
        .collect();
    assert!(turned.len() > 20, "{turned:?}");
    let changed = Settings::parse(&turned.join("\n")).settings;
    each("every-settings", |_, p| {
        let mut open = ShownFile::open(p, ctx(), false).with_settings(Settings::default(), None);
        settle(open.preview_mut(), 700, 500);
        open.apply_settings(changed.clone());
        open.reload();
        let mut with = ctx();
        changed.refresh(&mut with);
        let mut fresh = ShownFile::open(p, with, false).with_settings(changed.clone(), None);
        if settle(open.preview_mut(), 700, 500) != settle(fresh.preview_mut(), 700, 500) {
            return Err("still goes by the old settings".into());
        }
        Ok(())
    });
}
