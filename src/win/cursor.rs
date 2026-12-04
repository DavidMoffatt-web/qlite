//! The open and closed hand cursors for moving a zoomed Preview. Windows has no grab hand of
//! its own (IDC_HAND is the pointing finger for links), so they are drawn here as small
//! two-colour masks: no files, no resources.

use std::sync::OnceLock;

use windows::Win32::{
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{CreateCursor, LoadCursorW, HCURSOR, IDC_SIZEALL},
};

/// `#` black outline, `.` white fill, anything else see-through. 16 x 16, hot spot in the
/// middle.
const OPEN: [&str; 16] = [
    "       ##       ",
    "   ## #..###    ",
    "  #..##..#..#   ",
    "  #..##..#..# # ",
    "   #..#..#..##.#",
    "   #..#..#..#..#",
    " ## #.......#..#",
    "#..##..........#",
    "#...#.........# ",
    " #............# ",
    "  #...........# ",
    "  #..........#  ",
    "   #.........#  ",
    "    #.......#   ",
    "     #......#   ",
    "     #......#   ",
];

const CLOSED: [&str; 16] = [
    "                ",
    "                ",
    "                ",
    "    ## ## ##    ",
    "   #..#..#..##  ",
    "   #........#.# ",
    "    #..........#",
    "   ##..........#",
    "  #............#",
    "  #...........# ",
    "  #..........#  ",
    "   #.........#  ",
    "    #.......#   ",
    "     #......#   ",
    "     #......#   ",
    "                ",
];

/// The AND and XOR planes of a 32 x 32 monochrome cursor with `art` drawn `zoom` times as big
/// from its top-left corner (rows of 4 bytes, leftmost pixel in the top bit).
fn planes(art: &[&str; 16], zoom: usize) -> ([u8; 128], [u8; 128]) {
    let (mut and, mut xor) = ([0xFFu8; 128], [0u8; 128]);
    for y in 0..32 {
        for x in 0..32 {
            let c = art.get(y / zoom).and_then(|row| row.as_bytes().get(x / zoom)).copied().unwrap_or(b' ');
            let (byte, bit) = (y * 4 + x / 8, 0x80u8 >> (x % 8));
            match c {
                b'#' => and[byte] &= !bit,
                b'.' => {
                    and[byte] &= !bit;
                    xor[byte] |= bit;
                }
                _ => {}
            }
        }
    }
    (and, xor)
}

fn make(art: &[&str; 16]) -> isize {
    unsafe {
        // Twice the size once the arrow is drawn bigger (high DPI): the art fits 32 x 32 either way.
        let zoom = if windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CYCURSOR,
        ) >= 48
        {
            2
        } else {
            1
        };
        let (and, xor) = planes(art, zoom);
        let hot = (8 * zoom) as i32;
        let inst = GetModuleHandleW(None).unwrap_or_default();
        match CreateCursor(inst, hot, hot, 32, 32, and.as_ptr().cast(), xor.as_ptr().cast()) {
            Ok(c) => c.0 as isize,
            Err(_) => LoadCursorW(None, IDC_SIZEALL).unwrap_or_default().0 as isize,
        }
    }
}

/// The open hand: a drag from here moves the content.
pub fn open_hand() -> HCURSOR {
    static C: OnceLock<isize> = OnceLock::new();
    HCURSOR(*C.get_or_init(|| make(&OPEN)) as _)
}

/// The closed hand: the content is being moved.
pub fn closed_hand() -> HCURSOR {
    static C: OnceLock<isize> = OnceLock::new();
    HCURSOR(*C.get_or_init(|| make(&CLOSED)) as _)
}
