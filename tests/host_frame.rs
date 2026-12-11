//! Hosted Previews: the spec a launcher sends, and the colours it changes.

use qlite::documents::theme::{palette, set_dark, set_host_colours, surround, Palette};
use qlite::documents::Color;
use qlite::host_frame::{Corners, Frame, HostColours, HostSpec};

#[test]
fn a_full_spec_parses() {
    let s = HostSpec::parse(r"frame=120,80,900,640;corners=small;theme=dark;bg=#1C1B21;text=#F4F3F8;accent=#22d3ee;ready=Local\wisp-preview-ready;future=1");
    assert_eq!(s.frame, Some(Frame { x: 120, y: 80, width: 900, height: 640 }));
    assert_eq!(s.corners, Corners::Small);
    assert_eq!(s.dark, Some(true));
    assert_eq!(s.colours.bg, Some(Color::hex(0x1C1B21)));
    assert_eq!(s.colours.accent, Some(Color::hex(0x22D3EE)));
    assert_eq!(s.ready.as_deref(), Some(r"Local\wisp-preview-ready"));
    assert_eq!(s.closed, None);
    assert_eq!(HostSpec::parse(r"closed=Local\wisp-preview-closed").closed.as_deref(), Some(r"Local\wisp-preview-closed"));
    assert_eq!(HostSpec::parse(r"closed=Global\x").closed, None);
}

#[test]
fn bad_values_are_left_out() {
    let s = HostSpec::parse(r"frame=1,2,0,5;bg=red;text=#12345;theme=blue;ready=Global\x;corners=?");
    assert_eq!(s, HostSpec { corners: Corners::Round, ..HostSpec::default() });
    assert_eq!(HostSpec::parse("frame=1,2,3"), HostSpec::default());
    assert_eq!(HostSpec::parse("frame=1,2,3,4,5"), HostSpec::default());
    assert_eq!(HostSpec::parse(r"ready=Local\a b"), HostSpec::default());
    assert_eq!(HostSpec::parse(&"x".repeat(5000)), HostSpec::default());
    assert_eq!(HostSpec::parse(""), HostSpec::default());
    assert_eq!(HostSpec::parse("frame=-2147483648,0,10,10").frame, None);
    assert_eq!(HostSpec::parse("bg=#+12345").colours.bg, None);
}

#[test]
fn host_colours_replace_the_themes_and_go_away_again() {
    set_dark(true);
    set_host_colours(Some(HostColours { bg: Some(Color::hex(0x101020)), text: Some(Color::WHITE), accent: Some(Color::hex(0x22D3EE)) }));
    assert_eq!(surround().bg, Color::hex(0x101020));
    assert_eq!(surround().text, Color::WHITE);
    let p = palette();
    assert_eq!((p.paper, p.text, p.accent, p.link), (Color::hex(0x101020), Color::WHITE, Color::hex(0x22D3EE), Color::hex(0x22D3EE)));
    // Authored pages keep their own colours.
    assert_eq!(Palette::LIGHT.paper, Color::WHITE);
    set_host_colours(None);
    assert_eq!(palette(), Palette::DARK);
}
