//! EMF pictures with their colour-profile records switched off, so Windows never opens a
//! profile file named in one. A name such as `\\server\share\x.icc` would make Windows sign
//! in to that server with the user's Windows sign-in.
//!
//! The records are turned into empty comments of the same size, so nothing moves and every
//! size in the file stays right. Pictures nested inside the EMF count too: an EMF+ drawing
//! can carry whole EMF files as picture objects, and a big object is split over several
//! records. Every EMF found anywhere in the bytes, and in every split object put back
//! together, is cleaned the same way.

use std::{borrow::Cow, collections::HashMap};

/// EMR_SETICMMODE, EMR_CREATECOLORSPACE, EMR_SETCOLORSPACE, EMR_DELETECOLORSPACE,
/// EMR_SETICMPROFILEA, EMR_SETICMPROFILEW, EMR_COLORMATCHTOTARGETW, EMR_CREATECOLORSPACEW.
const PROFILE_RECORDS: [u32; 8] = [98, 99, 100, 101, 112, 113, 121, 122];
const EMR_HEADER: u32 = 1;
const EMR_EOF: u32 = 14;
const EMR_COMMENT: u32 = 70;
/// "EMF+" as the first word of a comment: the comment holds EMF+ records.
const EMF_PLUS: u32 = 0x2B46_4D45;
const EMF_PLUS_OBJECT: u16 = 0x4008;
/// Split objects inside split objects: deeper than this, the picture isn't drawn.
const MAX_DEPTH: usize = 8;

/// `bytes` with every colour-profile record off, borrowed when there is none (the usual
/// case, no copy). `None` when pictures are nested too deep to check: don't draw it.
pub fn without_profiles(bytes: &[u8]) -> Option<Cow<'_, [u8]>> {
    // Nested pictures are searched again at each level; this caps the total work and the
    // copies of split objects, so a crafted file can't make the check run for minutes.
    let mut budget = bytes.len().saturating_mul(8).saturating_add(1 << 20);
    clean(bytes, &mut budget)
}

/// `without_profiles` with the work budget passed in, so tests can see how much was used.
fn clean<'a>(bytes: &'a [u8], budget: &mut usize) -> Option<Cow<'a, [u8]>> {
    let patches = find(bytes, 0, budget)?;
    if patches.is_empty() {
        return Some(Cow::Borrowed(bytes));
    }
    let mut out = bytes.to_vec();
    for (at, value) in patches {
        *out.get_mut(at)? = value;
    }
    Some(Cow::Owned(out))
}

/// Byte writes, by offset into the bytes searched, that switch off every profile record of
/// every EMF in `bytes`.
///
/// The work is linear in the size of `bytes`, however it is laid out. Every record a walk
/// steps over is charged to `budget` (at least 8 per record, its size in all), as are the
/// scan for headers and every copied piece, so the total work can never pass the budget,
/// which is a small multiple of the input; when it runs out the picture is refused, not
/// drawn half checked. On top of that, a header that sits on the record chain of the walk
/// before it is skipped: that walk already went over the same records, so a file packed
/// with header-like records is walked once, not once per header. A header inside the data
/// of a record is not on any chain and is still walked, which is how nested pictures are
/// found.
fn find(bytes: &[u8], depth: usize, budget: &mut usize) -> Option<Vec<(usize, u8)>> {
    if depth > MAX_DEPTH {
        return None;
    }
    *budget = budget.checked_sub(bytes.len())?;
    let mut patches = Vec::new();
    // (record boundary reached so far, where the walk stopped) of the last walk.
    let mut chain: Option<(usize, usize)> = None;
    // Every EMF header, wherever it is: the file's own at 0 and any nested in a comment.
    for i in memchr::memmem::find_iter(bytes, b" EMF").filter(|&i| i >= 40) {
        let start = i - 40;
        if u32_at(bytes, start) == Some(EMR_HEADER) && u32_at(bytes, start + 4).is_some_and(|size| size >= 88) {
            if let Some((cur, stop)) = &mut chain {
                // Candidates come in rising order, so the cursor only moves forward; its
                // steps are over records the walk already paid for.
                while *cur < start && *cur < *stop {
                    match u32_at(bytes, *cur + 4) {
                        Some(size) if size >= 8 => *cur += size as usize,
                        _ => *cur = *stop,
                    }
                }
                if *cur == start && start < *stop {
                    continue;
                }
            }
            let stop = walk(bytes, start, depth, budget, &mut patches)?;
            chain = Some((start, stop));
        }
    }
    Some(patches)
}

/// Switches off the profile records of the EMF at `start`, and checks the split EMF+
/// objects it carries. Returns where the walk stopped. A profile record too small to be
/// switched off is a broken picture: `None`, so it isn't drawn.
/// The walk ends at the first record that isn't well formed, not at the header's byte count,
/// since that count needn't be right. For the picture that starts the bytes (the one drawn)
/// it goes on past EOF too, so a profile record placed after it is switched off as well. A
/// picture found inside another's data stops at its EOF, as the records after it are the
/// outer picture's, which its own walk covers: so several such pictures cost one pass each
/// over their own records, not over the rest of the file.
fn walk(
    bytes: &[u8],
    start: usize,
    depth: usize,
    budget: &mut usize,
    patches: &mut Vec<(usize, u8)>,
) -> Option<usize> {
    let end = bytes.len();
    let mut split = Split::default();
    let mut at = start;
    while at.checked_add(8).is_some_and(|e| e <= end) {
        let (Some(kind), Some(size)) =
            (u32_at(bytes, at), u32_at(bytes, at + 4).map(|s| s as usize))
        else {
            break;
        };
        if size < 8 || size % 4 != 0 || at.checked_add(size).is_none_or(|e| e > end) {
            break;
        }
        *budget = budget.checked_sub(size)?;
        if at > start && PROFILE_RECORDS.contains(&kind) {
            switch_off(at, size, |off, v| patches.push((off, v)))?;
        } else if kind == EMR_COMMENT && u32_at(bytes, at + 12) == Some(EMF_PLUS) {
            let data_end = (at + 12)
                .saturating_add(u32_at(bytes, at + 8)? as usize)
                .min(at + size);
            split.records(bytes, at + 16, data_end, depth, budget, patches)?;
        }
        at += size;
        if kind == EMR_EOF && start > 0 {
            break;
        }
    }
    Some(at)
}

/// Turns the record at `at` into an empty comment of the same size: type 70, its data size,
/// and a zero first word, so it isn't read as an EMF+ or public comment either.
/// `None` (nothing written) when the record is too small to hold those fields.
fn switch_off(at: usize, size: usize, mut write: impl FnMut(usize, u8)) -> Option<()> {
    let data_size = u32::try_from(size.checked_sub(12)?).ok()?;
    let mut put = |off: usize, v: u32| {
        v.to_le_bytes()
            .iter()
            .enumerate()
            .for_each(|(i, b)| write(at + off + i, *b))
    };
    put(0, EMR_COMMENT);
    put(8, data_size);
    if size >= 16 {
        put(12, 0);
    }
    Some(())
}

/// EMF+ objects too big for one record, being put back together by object id.
#[derive(Default)]
struct Split {
    objects: HashMap<u8, Joined>,
}

struct Joined {
    total: usize,
    bytes: Vec<u8>,
    /// (offset in `bytes`, offset in the file, length) of each piece.
    pieces: Vec<(usize, usize, usize)>,
}

impl Split {
    /// Reads the EMF+ records in `bytes[at..end]`.
    #[allow(clippy::too_many_arguments)]
    fn records(
        &mut self,
        bytes: &[u8],
        mut at: usize,
        end: usize,
        depth: usize,
        budget: &mut usize,
        patches: &mut Vec<(usize, u8)>,
    ) -> Option<()> {
        while at + 12 <= end {
            let (Some(kind), Some(flags)) = (u16_at(bytes, at), u16_at(bytes, at + 2)) else {
                break;
            };
            let (Some(size), Some(data_size)) = (u32_at(bytes, at + 4), u32_at(bytes, at + 8))
            else {
                break;
            };
            let (size, data_size) = (size as usize, data_size as usize);
            if size < 12 || size % 4 != 0 || at + size > end || data_size > size - 12 {
                break;
            }
            // Continued objects start with the whole object's size; only the pieces of
            // objects that can hold a picture (brush, pen, image) are joined.
            let object_type = (flags >> 8) & 0x7F;
            if kind == EMF_PLUS_OBJECT
                && flags & 0x8000 != 0
                && matches!(object_type, 1 | 2 | 5)
                && data_size >= 4
            {
                let total = u32_at(bytes, at + 12)? as usize;
                let (piece, len) = (at + 16, data_size - 4);
                self.piece(
                    bytes,
                    (flags & 0xFF) as u8,
                    (total, piece, len),
                    depth,
                    budget,
                    patches,
                )?;
            }
            at += size;
        }
        Some(())
    }

    /// Adds a piece (`total` object size, its offset and length in `bytes`) to object `id`;
    /// a finished object is searched like a file of its own.
    #[allow(clippy::too_many_arguments)]
    fn piece(
        &mut self,
        bytes: &[u8],
        id: u8,
        (total, at, len): (usize, usize, usize),
        depth: usize,
        budget: &mut usize,
        patches: &mut Vec<(usize, u8)>,
    ) -> Option<()> {
        // A whole object is never bigger than the file holding its pieces.
        if total > bytes.len() {
            return Some(());
        }
        let joined = self.objects.entry(id).or_insert_with(|| Joined {
            total,
            bytes: Vec::new(),
            pieces: Vec::new(),
        });
        if joined.total != total {
            *joined = Joined {
                total,
                bytes: Vec::new(),
                pieces: Vec::new(),
            };
        }
        let len = len.min(total - joined.bytes.len());
        *budget = budget.checked_sub(len)?;
        joined.pieces.push((joined.bytes.len(), at, len));
        joined.bytes.extend_from_slice(&bytes[at..at + len]);
        if joined.bytes.len() < total {
            return Some(());
        }
        let joined = self.objects.remove(&id)?;
        for (off, value) in find(&joined.bytes, depth + 1, budget)? {
            let &(from, file_at, _) = joined.pieces.iter().rev().find(|p| p.0 <= off)?;
            patches.push((file_at + off - from, value));
        }
        Some(())
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u32, payload: &[u8]) -> Vec<u8> {
        let mut padded = payload.to_vec();
        padded.resize(payload.len().div_ceil(4) * 4, 0);
        let mut out = kind.to_le_bytes().to_vec();
        out.extend_from_slice(&(8 + padded.len() as u32).to_le_bytes());
        out.extend_from_slice(&padded);
        out
    }

    /// An EMF: header, the given records, then EOF.
    fn emf(records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0u8; 108];
        out[0..4].copy_from_slice(&EMR_HEADER.to_le_bytes());
        out[4..8].copy_from_slice(&108u32.to_le_bytes());
        out[40..44].copy_from_slice(b" EMF");
        for r in records {
            out.extend_from_slice(r);
        }
        out.extend_from_slice(&record(EMR_EOF, &[0; 12]));
        let len = out.len() as u32;
        out[48..52].copy_from_slice(&len.to_le_bytes());
        out[52..56].copy_from_slice(&(records.len() as u32 + 2).to_le_bytes());
        out
    }

    fn profile() -> Vec<u8> {
        let name: Vec<u8> = "\\\\server\\share\\a.icc"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut payload = vec![0u8; 12];
        payload[4..8].copy_from_slice(&(name.len() as u32).to_le_bytes());
        payload.extend_from_slice(&name);
        record(113, &payload)
    }

    fn rectangle() -> Vec<u8> {
        record(43, &[0; 16])
    }

    /// An EMF+ comment holding `records` (type, flags, data).
    fn plus_comment(records: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut data = EMF_PLUS.to_le_bytes().to_vec();
        for (kind, flags, payload) in records {
            let mut padded = payload.clone();
            padded.resize(payload.len().div_ceil(4) * 4, 0);
            data.extend_from_slice(&kind.to_le_bytes());
            data.extend_from_slice(&flags.to_le_bytes());
            data.extend_from_slice(&(12 + padded.len() as u32).to_le_bytes());
            data.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            data.extend_from_slice(&padded);
        }
        let mut payload = (data.len() as u32).to_le_bytes().to_vec();
        payload.extend_from_slice(&data);
        record(EMR_COMMENT, &payload)
    }

    /// An EMF+ image object holding `inner` as an EMF picture.
    fn image_object(inner: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for v in [0xDBC0_1002u32, 2, 3, inner.len() as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(inner);
        out
    }

    /// Record types, in order, of the EMF in `bytes`.
    fn kinds(bytes: &[u8]) -> Vec<u32> {
        let (mut at, mut out) = (0, Vec::new());
        while at + 8 <= bytes.len() {
            out.push(u32_at(bytes, at).unwrap());
            at += u32_at(bytes, at + 4).unwrap() as usize;
        }
        out
    }

    fn has_profile_name(bytes: &[u8]) -> bool {
        let name: Vec<u8> = "server".encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.windows(name.len()).any(|w| w == name)
    }

    #[test]
    fn profile_records_become_empty_comments_of_the_same_size() {
        let bytes = emf(&[
            record(98, &[1, 0, 0, 0]),
            rectangle(),
            profile(),
            rectangle(),
        ]);
        let clean = without_profiles(&bytes).unwrap();
        assert_eq!(clean.len(), bytes.len());
        assert_eq!(
            kinds(&clean),
            vec![EMR_HEADER, EMR_COMMENT, 43, EMR_COMMENT, 43, EMR_EOF]
        );
        assert_eq!(clean[..108], bytes[..108], "header unchanged");
        // The comment's size field fits its record, and its first word isn't "EMF+".
        let at = 108 + 12 + 24;
        assert_eq!(
            u32_at(&clean, at + 8).unwrap() as usize,
            u32_at(&clean, at + 4).unwrap() as usize - 12
        );
        assert_eq!(u32_at(&clean, at + 12), Some(0));
    }

    #[test]
    fn pictures_without_profiles_are_not_copied() {
        let bytes = emf(&[rectangle(), plus_comment(&[(0x4001, 0, vec![0; 16])])]);
        assert!(matches!(without_profiles(&bytes), Some(Cow::Borrowed(_))));
        let wmf = [1u8, 0, 9, 0, 0, 3, 0, 0];
        assert!(matches!(without_profiles(&wmf), Some(Cow::Borrowed(_))));
    }

    #[test]
    fn an_emf_inside_an_emf_plus_picture_is_cleaned() {
        let inner = emf(&[profile(), rectangle()]);
        let bytes = emf(&[plus_comment(&[(
            EMF_PLUS_OBJECT,
            0x0500,
            image_object(&inner),
        )])]);
        let clean = without_profiles(&bytes).unwrap();
        assert_eq!(clean.len(), bytes.len());
        // The inner picture: header, EMF+ comment and record headers, then the object's 16.
        let at = 108 + 16 + 12 + 16;
        assert_eq!(clean[at + 40..at + 44], *b" EMF");
        assert_eq!(
            kinds(&clean[at..at + inner.len()]),
            vec![EMR_HEADER, EMR_COMMENT, 43, EMR_EOF]
        );
    }

    #[test]
    fn an_emf_split_over_several_records_is_put_together_and_cleaned() {
        // Split the picture object so the profile record straddles two pieces, which sit in
        // two separate comments.
        let inner = emf(&[rectangle(), profile(), rectangle()]);
        let object = image_object(&inner);
        let cut = 16 + 108 + 24 + 6;
        let piece = |bytes: &[u8]| {
            let mut data = (object.len() as u32).to_le_bytes().to_vec();
            data.extend_from_slice(bytes);
            plus_comment(&[(EMF_PLUS_OBJECT, 0x8000 | 0x0500 | 7, data)])
        };
        let (one, two) = (piece(&object[..cut]), piece(&object[cut..]));
        let bytes = emf(&[one.clone(), rectangle(), two]);
        assert!(has_profile_name(&bytes));
        let clean = without_profiles(&bytes).unwrap();
        assert_eq!(clean.len(), bytes.len());
        // Put the object back together from the cleaned file and read its records.
        let first = 108 + 16 + 16;
        let second = 108 + one.len() + 24 + 16 + 16;
        let mut joined = clean[first..first + cut].to_vec();
        joined.extend_from_slice(&clean[second..second + object.len() - cut]);
        assert_eq!(
            kinds(&joined[16..]),
            vec![EMR_HEADER, 43, EMR_COMMENT, 43, EMR_EOF]
        );
    }

    #[test]
    fn pictures_nested_too_deep_are_refused() {
        let mut bytes = emf(&[profile()]);
        for _ in 0..=MAX_DEPTH + 1 {
            let object = image_object(&bytes);
            let mut data = (object.len() as u32).to_le_bytes().to_vec();
            data.extend_from_slice(&object);
            bytes = emf(&[plus_comment(&[(EMF_PLUS_OBJECT, 0x8000 | 0x0500, data)])]);
        }
        assert!(without_profiles(&bytes).is_none());
    }

    #[test]
    fn broken_records_stop_the_walk_without_a_panic() {
        let mut bytes = emf(&[profile()]);
        bytes[112..116].copy_from_slice(&7u32.to_le_bytes());
        assert!(without_profiles(&bytes).is_some());
        let mut huge = emf(&[plus_comment(&[(
            EMF_PLUS_OBJECT,
            0x8500,
            u32::MAX.to_le_bytes().to_vec(),
        )])]);
        assert!(without_profiles(&huge).is_some());
        huge.truncate(60);
        assert!(without_profiles(&huge).is_some());
    }

    /// `count` header-like records back to back, as one run of bytes.
    fn header_run(count: usize) -> Vec<u8> {
        let one = emf(&[]);
        let header = &one[..108];
        header.repeat(count)
    }

    fn used(bytes: &[u8]) -> (bool, usize) {
        let start = bytes.len() * 8 + (1 << 20);
        let mut budget = start;
        let ok = clean(bytes, &mut budget).is_some();
        (ok, start - budget)
    }

    #[test]
    fn a_run_of_header_like_records_is_walked_once() {
        let bytes = header_run(60_000); // about 6.5 MB
        let (ok, work) = used(&bytes);
        assert!(ok);
        assert!(work <= bytes.len() * 3, "work {work} for {} bytes", bytes.len());
        // The same run inside the data of one record is found and walked once as well.
        let nested = emf(&[record(EMR_COMMENT, &bytes)]);
        let (ok, work) = used(&nested);
        assert!(ok);
        assert!(work <= nested.len() * 3, "work {work} for {} bytes", nested.len());
    }

    #[test]
    fn many_pictures_inside_comments_cost_one_pass_each() {
        // Each nested picture's walk stops at its own EOF instead of running on over the
        // rest of the file, so many of them in a big file stay within a small multiple.
        let inner = emf(&[profile(), rectangle()]);
        let mut records = Vec::new();
        for _ in 0..200 {
            records.push(record(EMR_COMMENT, &inner));
            records.push(record(EMR_COMMENT, &vec![0u8; 20_000]));
        }
        let bytes = emf(&records);
        let (ok, work) = used(&bytes);
        assert!(ok);
        assert!(work <= bytes.len() * 3, "work {work} for {} bytes", bytes.len());
        // Every nested profile record became a comment.
        let p = profile();
        let count = |b: &[u8]| b.windows(p.len()).filter(|w| *w == p.as_slice()).count();
        assert_eq!(count(&bytes), 200);
        assert_eq!(count(&without_profiles(&bytes).unwrap()), 0);
    }

    #[test]
    fn work_over_the_budget_refuses_the_picture() {
        let bytes = emf(&[profile(), rectangle()]);
        let mut budget = 16;
        assert!(clean(&bytes, &mut budget).is_none());
    }

    #[test]
    fn a_profile_record_with_only_a_header_is_refused() {
        let tiny = record(113, &[]);
        assert_eq!(tiny.len(), 8);
        // In the middle.
        let bytes = emf(&[rectangle(), tiny.clone(), rectangle()]);
        assert!(without_profiles(&bytes).is_none());
        // At the very end of the bytes.
        let mut bytes = emf(&[rectangle()]);
        bytes.truncate(108);
        bytes.extend_from_slice(&tiny);
        assert!(without_profiles(&bytes).is_none());
        // Too small for the fields written, but not header only.
        let mut bytes = emf(&[]);
        bytes.truncate(108);
        bytes.extend_from_slice(&[98, 0, 0, 0, 8, 0, 0, 0]);
        assert!(without_profiles(&bytes).is_none());
        // Size 12 holds the fields and is switched off.
        let ok = emf(&[record(98, &[1, 0, 0, 0])]);
        assert!(without_profiles(&ok).is_some());
        let mut out = Vec::new();
        assert!(switch_off(0, 8, |o, v| out.push((o, v))).is_none() && out.is_empty());
    }

    #[test]
    fn a_profile_record_after_eof_is_switched_off() {
        let mut bytes = emf(&[rectangle()]);
        bytes.extend_from_slice(&profile());
        bytes.extend_from_slice(&rectangle());
        assert!(has_profile_name(&bytes));
        let clean = without_profiles(&bytes).unwrap();
        assert_eq!(clean.len(), bytes.len());
        assert_eq!(
            kinds(&clean),
            vec![EMR_HEADER, 43, EMR_EOF, EMR_COMMENT, 43]
        );
        // Records after EOF that stop being well formed end the walk quietly.
        let mut bytes = emf(&[rectangle()]);
        bytes.extend_from_slice(&[0xFF; 20]);
        assert!(without_profiles(&bytes).is_some());
    }
}
