//! Emails: Outlook items (.msg) and saved internet messages (.eml), shown as one continuous
//! scroll. The header (subject, from, to, cc, date and the attachment names) and the body come
//! first; then each attachment follows under its own name bar, drawn by its usual format (PDF
//! pages, docx flow, slides, sheets, text, images) or as a File card. Attached emails nest as
//! their own header, body and attachments, up to [`MAX_DEPTH`] deep.
//!
//! Speed is the point. Opening an email parses only its headers and body, so the first paint
//! shows the message straight away; attachments are copied out to a temporary folder and
//! opened one per paint as they come near the window, never all at once. Bodies are rendered
//! natively: HTML through a small subset of tags (no CSS layout, no scripts and no
//! remote pictures: nothing ever goes to the network), plain text as text, and Outlook's
//! compressed RTF through the HTML it encapsulates when there is some, or else formatted by
//! [`rtf`](super::rtf) like an .rtf file.
//!
//! The parsers ([`mime`] for .eml, [`msg`] for .msg) produce a [`Message`]; [`html`] and
//! [`rtf`] turn bodies into [`flow`](super::flow) blocks; [`stack`] is the document.

use std::{io, path::Path, rc::Rc};

use super::{Document, Format, OpenContext};

pub mod html;
pub mod mime;
pub mod msg;
pub mod rtf;
pub mod stack;

pub const EXTENSIONS: &[&str] = &["msg", "eml"];

pub const FORMAT: Format = Format { name: "mail", extensions: EXTENSIONS, folders: false, open };

/// How deep attached emails nest: the email itself is level 1.
pub const MAX_DEPTH: usize = 3;

/// Attachments larger than this get a File card instead of being rendered (RAM budget).
pub const MAX_ATTACHMENT: u64 = 50 * 1024 * 1024;

/// Spreadsheet attachments show at most this many rows per sheet.
pub const ATTACHMENT_ROWS: usize = 500;

fn open(path: &Path, ctx: &OpenContext) -> Result<Box<dyn Document>, String> {
    let message = read(path, ctx)?;
    Ok(Box::new(stack::MailDocument::new(message, ctx)))
}

/// Parses an email file by its extension (`.msg` or anything else as MIME).
pub fn read(path: &Path, ctx: &OpenContext) -> Result<Message, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext == "msg" {
        msg::read(path, 1)
    } else {
        mime::read(path, 1, ctx)
    }
}

/// One email, as parsed: header fields, the body still in its own format, and the attachments
/// with their contents left in the file until asked for.
#[derive(Default)]
pub struct Message {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub cc: String,
    /// Sent (or received) time, UTC.
    pub date: Option<super::platform::CivilTime>,
    /// More header lines for other Outlook items: ("When", "..."), ("Where", "..."), ("Company", "...").
    pub extra: Vec<(String, String)>,
    pub body: Body,
    pub attachments: Vec<Attachment>,
}

#[derive(Default)]
pub enum Body {
    #[default]
    None,
    Text(String),
    Html(String),
    /// Outlook's own RTF (not encapsulated HTML or plain text), decompressed.
    Rtf(Vec<u8>),
}

pub struct Attachment {
    /// File name, as shown and as its type is guessed from.
    pub name: String,
    /// The `cid:` the body uses for it, without angle brackets, lower case.
    pub content_id: Option<String>,
    /// Marked hidden by Outlook (pictures belonging to the body).
    pub hidden: bool,
    /// Size in bytes (an estimate for encoded .eml parts).
    pub size: u64,
    pub content: Content,
}

/// Copies an attachment's bytes, decoded, into a writer.
pub type Copier = Rc<dyn Fn(&mut dyn io::Write) -> io::Result<()>>;

pub enum Content {
    /// File contents, read from the email when written out.
    Data(Copier),
    /// An attached email, parsed (within [`MAX_DEPTH`]).
    Message(Box<Message>),
}

impl Attachment {
    /// The attachment's bytes in memory (for small things: pictures, attached emails).
    pub fn bytes(&self) -> Option<Vec<u8>> {
        match &self.content {
            Content::Data(copy) => {
                let mut v = Vec::new();
                copy(&mut v).ok().map(|_| v)
            }
            Content::Message(_) => None,
        }
    }

}

/// Lower-case extension of a file name.
pub(crate) fn nested_ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// An attached email file inside an email: parse it as a nested message when the depth allows.
pub(crate) fn nested_from_bytes(name: &str, bytes: Vec<u8>, depth: usize) -> Option<Message> {
    if depth > MAX_DEPTH {
        return None;
    }
    match nested_ext(name).as_str() {
        "eml" => Some(mime::parse(Rc::new(bytes), depth)),
        "msg" => msg::read_bytes(bytes, depth).ok(),
        _ => None,
    }
}
