//! The Helper's decisions: key presses and shell answers in, actions for the Win32 side out.

use qlite::helper::{Action, Event, Helper, Key, Selection};
use std::path::PathBuf;

fn file(name: &str) -> PathBuf {
    PathBuf::from(format!("C:\\Users\\u\\Documents\\{name}"))
}

/// Space, then the shell answers with `sel`: the actions taken once the selection is known.
fn space(h: &mut Helper, sel: Selection) -> Vec<Action> {
    assert_eq!(h.handle(Event::Key(Key::Space)), vec![Action::ReadSelection]);
    h.handle(Event::Selected(sel))
}

#[test]
fn space_on_a_single_file_opens_a_preview_of_it() {
    let mut h = Helper::new();
    assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
}

#[test]
fn space_on_the_file_already_shown_closes_the_preview() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Close]);
    // Closed: the next Space opens it again.
    assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
}

#[test]
fn escape_closes_an_open_preview_without_asking_the_shell() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
}

#[test]
fn space_on_another_file_shows_it_in_the_open_preview() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(space(&mut h, Selection::One(file("b.xlsx"))), vec![Action::Show(file("b.xlsx"))]);
    assert_eq!(space(&mut h, Selection::One(file("b.xlsx"))), vec![Action::Close]);
}

#[test]
fn space_with_several_or_no_items_selected_opens_nothing() {
    let mut h = Helper::new();
    assert_eq!(space(&mut h, Selection::Many), vec![]);
    assert_eq!(space(&mut h, Selection::Nothing), vec![]);
    assert_eq!(space(&mut h, Selection::Unknown), vec![]);
}

#[test]
fn space_closes_the_open_preview_whatever_is_selected_now() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(space(&mut h, Selection::Many), vec![Action::Close]);
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(space(&mut h, Selection::Nothing), vec![Action::Close]);
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(space(&mut h, Selection::Unknown), vec![Action::Close]);
}

#[test]
fn a_viewer_that_closed_itself_is_forgotten() {
    // The user pressed Esc in the focused Preview, or clicked its close box.
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(h.handle(Event::ViewerGone), vec![]);
    assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
}

#[test]
fn a_selection_nobody_asked_for_is_ignored() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::Selected(Selection::One(file("a.pdf")))), vec![]);
}

#[test]
fn escape_with_no_preview_does_nothing() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![]);
}

mod settings {
    //! What the settings file changes about Space, and the one-time notice about bad values.

    use super::{file, space};
    use qlite::helper::{Action, Event, Helper, Selection};
    use qlite::settings::Settings;

    fn with(text: &str) -> Helper {
        let mut h = Helper::new();
        h.handle(Event::SettingsLoaded(Settings::parse(text)));
        h
    }

    #[test]
    fn space_leaves_a_type_that_is_switched_off_alone() {
        let mut h = with("[types]\nsheet = false\n");
        assert_eq!(space(&mut h, Selection::One(file("budget.xlsx"))), vec![]);
        assert_eq!(space(&mut h, Selection::One(file("notes.txt"))), vec![Action::Show(file("notes.txt"))]);
        // With a Preview open, Space on a switched-off file closes it, like Space elsewhere.
        assert_eq!(space(&mut h, Selection::One(file("budget.xlsx"))), vec![Action::Close]);
    }

    #[test]
    fn arrowing_onto_a_switched_off_type_keeps_the_preview_on_the_last_file() {
        use qlite::helper::{Key, SETTLE};
        let mut h = with("[types]\nsheet = false\n");
        let arrow = |h: &mut Helper, name: &str| {
            assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![Action::Wait(SETTLE)]);
            assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
            h.handle(Event::Selected(Selection::One(file(name))))
        };
        assert_eq!(space(&mut h, Selection::One(file("notes.txt"))), vec![Action::Show(file("notes.txt"))]);
        assert_eq!(arrow(&mut h, "budget.xlsx"), vec![]);
        assert_eq!(arrow(&mut h, "readme.md"), vec![Action::Show(file("readme.md"))]);
    }

    #[test]
    fn switching_off_other_leaves_unknown_types_alone() {
        let mut h = with("[types]\nother = false\n");
        assert_eq!(space(&mut h, Selection::One(file("setup.msi"))), vec![]);
        assert_eq!(space(&mut h, Selection::One(file("README"))), vec![]);
        assert_eq!(space(&mut h, Selection::One(file("budget.xlsx"))), vec![Action::Show(file("budget.xlsx"))]);
    }

    #[test]
    fn folders_follow_the_folder_switch() {
        let dir = std::env::temp_dir();
        let mut h = with("[types]\nfolder = false\n");
        assert_eq!(space(&mut h, Selection::One(dir.clone())), vec![]);
        let mut h = with("");
        assert_eq!(space(&mut h, Selection::One(dir.clone())), vec![Action::Show(dir)]);
    }

    #[test]
    fn values_that_fell_back_are_noticed_once() {
        let mut h = Helper::new();
        let bad = Settings::parse("[sheet]\nmax_rows = lots\n");
        let actions = h.handle(Event::SettingsLoaded(bad.clone()));
        let [Action::Notice(text)] = actions.as_slice() else { panic!("{actions:?}") };
        assert!(text.contains("max_rows"), "{text}");
        // Reading the same file again does not repeat it.
        assert_eq!(h.handle(Event::SettingsLoaded(bad)), vec![]);
        // A good file says nothing.
        assert_eq!(h.handle(Event::SettingsLoaded(Settings::parse(""))), vec![]);
    }
}

mod single_instance {
    //! One Helper and one Viewer per user session; other sessions on a Shared host unaffected.

    use qlite::handover::{viewer_start, ViewerStart, VIEWER_MUTEX, VIEWER_READY_EVENT};
    use qlite::helper::HELPER_MUTEX;

    #[test]
    fn instance_names_are_session_local_and_distinct_per_role() {
        // "Local\" names live in the user's own session namespace, so another user's Helper
        // on the same host never sees ours.
        for name in [HELPER_MUTEX, VIEWER_MUTEX, VIEWER_READY_EVENT] {
            assert!(name.starts_with("Local\\"), "{name}");
        }
        assert_ne!(HELPER_MUTEX, VIEWER_MUTEX);
        assert_ne!(VIEWER_MUTEX, VIEWER_READY_EVENT);
    }

    #[test]
    fn a_second_viewer_hands_its_file_to_the_open_preview() {
        assert_eq!(viewer_start(false, false), ViewerStart::OwnWindow);
        assert_eq!(viewer_start(true, false), ViewerStart::HandOver);
    }

    #[test]
    fn a_bench_run_always_measures_its_own_window() {
        assert_eq!(viewer_start(true, true), ViewerStart::OwnWindow);
    }
}

mod hook {
    //! The keyboard hook's cheap check: which key presses reach the Helper at all.

    use qlite::handover::VIEWER_WINDOW_CLASS;
    use qlite::helper::{hook_wants, Focus, Key, Modifiers};

    const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };

    fn focus(foreground: &'static str, focused: &'static str) -> Focus<'static> {
        Focus { foreground_class: foreground, focus_class: focused }
    }

    const EXPLORER_ITEMS: Focus<'static> = Focus { foreground_class: "CabinetWClass", focus_class: "DirectUIHWND" };
    const DESKTOP_ICONS: Focus<'static> = Focus { foreground_class: "Progman", focus_class: "SysListView32" };

    #[test]
    fn space_and_escape_in_an_explorer_items_view_or_on_the_desktop_reach_the_helper() {
        for f in [EXPLORER_ITEMS, DESKTOP_ICONS, focus("WorkerW", "SysListView32"), focus("ExploreWClass", "DirectUIHWND")] {
            assert!(hook_wants(Key::Space, NONE, f), "{f:?}");
            assert!(hook_wants(Key::Escape, NONE, f), "{f:?}");
        }
    }

    #[test]
    fn typing_in_rename_address_or_search_boxes_is_left_alone() {
        for f in [
            focus("CabinetWClass", "Edit"),                                   // rename, Win10 address bar
            focus("Progman", "Edit"),                                         // rename on the desktop
            focus("CabinetWClass", "Windows.UI.Input.InputSite.WindowClass"), // Win11 address/search
            focus("CabinetWClass", "Microsoft.UI.Content.DesktopChildSiteBridge"),
            focus("CabinetWClass", "SysTreeView32"), // navigation pane
        ] {
            assert!(!hook_wants(Key::Space, NONE, f), "{f:?}");
        }
    }

    #[test]
    fn escape_anywhere_in_explorer_or_a_file_dialog_reaches_the_helper() {
        for f in [
            focus("CabinetWClass", "SysTreeView32"),                          // navigation pane
            focus("CabinetWClass", "Windows.UI.Input.InputSite.WindowClass"), // Win11 address/search
            focus("CabinetWClass", "ToolbarWindow32"),
            focus("#32770", "Button"),
        ] {
            assert!(hook_wants(Key::Escape, NONE, f), "{f:?}");
        }
    }

    #[test]
    fn escape_while_renaming_is_left_alone() {
        for f in [focus("CabinetWClass", "Edit"), focus("Progman", "Edit")] {
            assert!(!hook_wants(Key::Escape, NONE, f), "{f:?}");
        }
    }

    #[test]
    fn other_applications_are_left_alone() {
        assert!(!hook_wants(Key::Space, NONE, focus("Notepad", "Edit")));
        assert!(!hook_wants(Key::Space, NONE, focus("SomeApp", "SysListView32")));
        // A focused Preview handles its own keys.
        assert!(!hook_wants(Key::Escape, NONE, focus(VIEWER_WINDOW_CLASS, VIEWER_WINDOW_CLASS)));
    }

    #[test]
    fn any_modifier_keeps_explorers_normal_behaviour() {
        for m in [
            Modifiers { ctrl: true, ..NONE },
            Modifiers { shift: true, ..NONE },
            Modifiers { alt: true, ..NONE },
            Modifiers { win: true, ..NONE },
        ] {
            assert!(!hook_wants(Key::Space, m, EXPLORER_ITEMS), "{m:?}");
        }
    }
}

mod tray {
    //! The tray menu (Pause, Start with Windows, Open settings, Exit) and the QuickLook notice.

    use super::{file, space};
    use qlite::helper::{Action, Event, Helper, Key, Selection, TrayCommand};

    #[test]
    fn pause_stops_space_from_opening_previews_until_resumed() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::Tray(TrayCommand::Pause)), vec![Action::Paused(true)]);
        assert_eq!(h.handle(Event::Key(Key::Space)), vec![]);
        assert_eq!(h.handle(Event::Tray(TrayCommand::Pause)), vec![Action::Paused(false)]);
        assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
    }

    #[test]
    fn start_with_windows_adds_an_entry_that_starts_this_exe_as_the_helper() {
        let mut h = Helper::new();
        let exe = std::path::PathBuf::from("C:\\Tools\\qlite\\qlite.exe");
        let actions = h.handle(Event::Tray(TrayCommand::StartWithWindows { on_now: false, exe: exe.clone() }));
        assert_eq!(actions, vec![Action::SetStartup(Some("\"C:\\Tools\\qlite\\qlite.exe\" --helper".to_string()))]);
        // Switched on already: the same item removes it.
        let actions = h.handle(Event::Tray(TrayCommand::StartWithWindows { on_now: true, exe }));
        assert_eq!(actions, vec![Action::SetStartup(None)]);
    }

    #[test]
    fn open_settings_opens_the_settings_file_in_notepad() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::Tray(TrayCommand::OpenSettings)), vec![Action::OpenSettings]);
    }

    #[test]
    fn exit_closes_an_open_preview_then_exits() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::Tray(TrayCommand::Exit)), vec![Action::Exit]);
        let mut h = Helper::new();
        space(&mut h, Selection::One(file("a.pdf")));
        assert_eq!(h.handle(Event::Tray(TrayCommand::Exit)), vec![Action::Close, Action::Exit]);
    }

    #[test]
    fn quicklook_running_at_start_is_noticed_once() {
        let mut h = Helper::new();
        let actions = h.handle(Event::QuickLookRunning);
        let [Action::Notice(text)] = actions.as_slice() else { panic!("{actions:?}") };
        assert!(text.contains("QuickLook") && text.contains("Space"), "{text}");
        assert_eq!(h.handle(Event::QuickLookRunning), vec![]);
        // Space still previews as usual: the notice is the only reaction.
        assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
    }
}

// Pinned Previews.

use qlite::helper::PinCheck;

#[test]
fn a_pinned_preview_is_no_longer_followed_or_closed_by_escape() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    assert_eq!(h.handle(Event::PreviewPinned), vec![Action::Forget]);
    // Esc and the arrows are the live Preview's; there is none now.
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![]);
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![]);
}

#[test]
fn after_a_pin_space_first_looks_for_a_pinned_window_showing_the_file() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::PreviewPinned);
    assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::RaisePinned(file("a.pdf"))]);
    // It was brought forward: no new Preview.
    assert_eq!(h.handle(Event::PinnedChecked(PinCheck { raised: true, any_open: true })), vec![]);
    // Another file: no pinned window shows it, so a fresh Preview opens.
    assert_eq!(space(&mut h, Selection::One(file("b.pdf"))), vec![Action::RaisePinned(file("b.pdf"))]);
    assert_eq!(
        h.handle(Event::PinnedChecked(PinCheck { raised: false, any_open: true })),
        vec![Action::Show(file("b.pdf"))]
    );
    // That one is the live Preview: Space on it again closes it, as before.
    assert_eq!(space(&mut h, Selection::One(file("b.pdf"))), vec![Action::Close]);
}

#[test]
fn once_no_pinned_window_is_left_space_skips_the_check() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::PreviewPinned);
    space(&mut h, Selection::One(file("b.pdf")));
    h.handle(Event::PinnedChecked(PinCheck { raised: false, any_open: false }));
    assert_eq!(space(&mut h, Selection::One(file("c.pdf"))), vec![Action::Show(file("c.pdf"))]);
}

#[test]
fn an_unpinned_window_is_the_preview_again_and_keeps_its_file() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::PreviewPinned);
    assert_eq!(h.handle(Event::PreviewUnpinned(file("a.pdf"))), vec![Action::Adopt]);
    // It follows the selection again, and Space on its own file closes it.
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![Action::Wait(qlite::helper::SETTLE)]);
    assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Close]);
}

#[test]
fn escape_from_explorer_closes_only_the_live_preview() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::PreviewPinned);
    space(&mut h, Selection::One(file("b.pdf")));
    h.handle(Event::PinnedChecked(PinCheck { raised: false, any_open: true }));
    // The Close goes to the live Preview's window; pinned ones never take it.
    assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
}

#[test]
fn a_refused_pin_gives_a_notice() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::PinRefused), vec![Action::Notice(qlite::helper::PIN_LIMIT_NOTICE.to_string())]);
}

#[test]
fn pin_rules() {
    use qlite::handover::{pin_allowed, same_file, unpin, Unpin, MAX_PINNED};
    assert_eq!(MAX_PINNED, 3);
    assert!(pin_allowed(0) && pin_allowed(2));
    assert!(!pin_allowed(3));
    assert_eq!(unpin(true), Unpin::Close);
    assert_eq!(unpin(false), Unpin::BecomeLive);
    assert!(same_file(&file("A.PDF"), &file("a.pdf")));
    assert!(!same_file(&file("a.pdf"), &file("b.pdf")));
}

// Clicks in Explorer.

#[test]
fn a_click_follows_the_selection_like_an_arrow_while_a_preview_is_open() {
    let mut h = Helper::new();
    assert_eq!(h.handle(Event::Key(Key::Click)), vec![], "no Preview: a click is Explorer's alone");
    assert!(!h.follows_selection());
    space(&mut h, Selection::One(file("a.pdf")));
    assert!(h.follows_selection());
    assert_eq!(h.handle(Event::Key(Key::Click)), vec![Action::Wait(qlite::helper::SETTLE)]);
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::One(file("b.pdf")))), vec![Action::Show(file("b.pdf"))]);
    // A click that selects several files, or whose selection couldn't be read (it opened the
    // file in another app, say), leaves the Preview alone.
    h.handle(Event::Key(Key::Click));
    h.handle(Event::Settled);
    assert_eq!(h.handle(Event::Selected(Selection::Many)), vec![]);
    h.handle(Event::Key(Key::Click));
    h.handle(Event::Settled);
    assert_eq!(h.handle(Event::Selected(Selection::Unknown)), vec![]);
    assert!(h.follows_selection());
}

#[test]
fn a_click_off_any_file_closes_the_preview() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    // Empty space in the view or on the desktop, or an item with no file behind it.
    assert_eq!(h.handle(Event::Key(Key::Click)), vec![Action::Wait(qlite::helper::SETTLE)]);
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::Nothing)), vec![Action::Close]);
    assert!(!h.follows_selection(), "closed: clicks are Explorer's again");
    assert_eq!(h.handle(Event::Key(Key::Click)), vec![]);
}

#[test]
fn an_arrow_after_a_click_decides_what_the_pause_means() {
    // Arrowing never closes, even onto nothing; the last input before the pause ends counts.
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::Key(Key::Click));
    h.handle(Event::Key(Key::Arrow));
    assert_eq!(h.handle(Event::Settled), vec![Action::ReadSelection]);
    assert_eq!(h.handle(Event::Selected(Selection::Nothing)), vec![]);
    h.handle(Event::Key(Key::Arrow));
    h.handle(Event::Key(Key::Click));
    h.handle(Event::Settled);
    assert_eq!(h.handle(Event::Selected(Selection::Nothing)), vec![Action::Close]);
}

#[test]
fn a_click_off_a_file_leaves_pinned_previews_open() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::PreviewPinned);
    space(&mut h, Selection::One(file("b.pdf")));
    h.handle(Event::PinnedChecked(qlite::helper::PinCheck { raised: false, any_open: true }));
    h.handle(Event::Key(Key::Click));
    h.handle(Event::Settled);
    // Only the live Preview closes; the pinned window isn't the Helper's to close.
    assert_eq!(h.handle(Event::Selected(Selection::Nothing)), vec![Action::Close]);
}

#[test]
fn a_pinned_preview_does_not_follow_clicks() {
    let mut h = Helper::new();
    space(&mut h, Selection::One(file("a.pdf")));
    h.handle(Event::PreviewPinned);
    assert!(!h.follows_selection());
    assert_eq!(h.handle(Event::Key(Key::Click)), vec![]);
}

#[test]
fn the_hook_takes_clicks_only_in_an_items_view() {
    use qlite::helper::{hook_check, Focus, HookCheck, Modifiers};
    let none = Modifiers::default();
    let items = Focus { foreground_class: "CabinetWClass", focus_class: "DirectUIHWND" };
    let tree = Focus { foreground_class: "CabinetWClass", focus_class: "SysTreeView32" };
    let desktop = Focus { foreground_class: "Progman", focus_class: "SysListView32" };
    let dialog = Focus { foreground_class: "#32770", focus_class: "DirectUIHWND" };
    let preview = Focus { foreground_class: "qlite_window", focus_class: "qlite_window" };
    assert_eq!(hook_check(Key::Click, none, items), HookCheck::Wanted);
    assert_eq!(hook_check(Key::Click, none, desktop), HookCheck::Wanted);
    assert_eq!(hook_check(Key::Click, none, dialog), HookCheck::Wanted);
    assert_eq!(hook_check(Key::Click, none, tree), HookCheck::NotItemsView);
    assert_eq!(hook_check(Key::Click, none, preview), HookCheck::NotABrowser);
    // Ctrl or Shift+click builds a multi-selection: left to Explorer.
    assert_eq!(hook_check(Key::Click, Modifiers { ctrl: true, ..none }, items), HookCheck::Modifier);
}

#[test]
fn everything_previews_from_its_result_list_only() {
    use qlite::helper::{foreground_class, hook_wants, Focus, Key, Modifiers, EVERYTHING_RESULTS};
    const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };
    assert_eq!(foreground_class("EVERYTHING_(1.5a)"), "EVERYTHING");
    assert_eq!(foreground_class("CabinetWClass"), "CabinetWClass");
    let list = Focus { foreground_class: foreground_class("EVERYTHING_(1.5a)"), focus_class: EVERYTHING_RESULTS };
    let search = Focus { foreground_class: "EVERYTHING", focus_class: "Edit" };
    for key in [Key::Space, Key::Arrow, Key::Click, Key::Escape] {
        assert!(hook_wants(key, NONE, list), "{key:?}");
    }
    assert!(!hook_wants(Key::Space, NONE, search), "typing a space in the search box");
    assert!(!hook_wants(Key::Escape, NONE, search));
    // With the setting off the Win32 side passes Everything's own class, which is no browser.
    assert!(!hook_wants(Key::Space, NONE, Focus { foreground_class: "EVERYTHING_(1.5a)", focus_class: EVERYTHING_RESULTS }));
}

#[test]
fn file_pilot_previews_on_space_only_and_never_while_typing() {
    use qlite::helper::{hook_wants, Focus, Key, Modifiers, COPY_PATH_CLASS, COPY_PATH_ITEMS};
    const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };
    let list = Focus { foreground_class: COPY_PATH_CLASS, focus_class: COPY_PATH_ITEMS };
    let typing = Focus { foreground_class: COPY_PATH_CLASS, focus_class: "Edit" };
    assert!(hook_wants(Key::Space, NONE, list));
    assert!(hook_wants(Key::Escape, NONE, list));
    // Each read borrows the clipboard: arrows and clicks don't follow the selection here.
    assert!(!hook_wants(Key::Arrow, NONE, list));
    assert!(!hook_wants(Key::Click, NONE, list));
    assert!(!hook_wants(Key::Space, NONE, typing));
    assert!(!hook_wants(Key::Escape, NONE, typing));
    // Without the setting the Win32 side reports File Pilot's real class, which is no browser.
    assert!(!hook_wants(Key::Space, NONE, Focus { foreground_class: "FilePilotWindowClass", focus_class: "x" }));
}

#[test]
fn an_experimental_file_manager_says_so_once_with_where_to_report() {
    use qlite::helper::{Action, Event, Helper, ISSUES_URL};
    use qlite::settings::Settings;
    let mut h = Helper::default();
    let loaded = Settings::parse("[apps]\neverything = true\n");
    let actions = h.handle(Event::SettingsLoaded(loaded.clone()));
    match actions.as_slice() {
        [Action::Notice(text)] => {
            assert!(text.contains("Everything") && text.contains("experimental") && text.contains(ISSUES_URL), "{text}");
            assert!(!text.contains("File Pilot"));
        }
        other => panic!("{other:?}"),
    }
    assert!(h.handle(Event::SettingsLoaded(loaded)).is_empty(), "once per Helper run");
    assert!(Helper::default().handle(Event::SettingsLoaded(Settings::parse(""))).is_empty());
}

#[test]
fn space_is_kept_from_copy_path_apps_and_for_a_picked_key_only() {
    use qlite::helper::{keep_from_app, Focus, Key, COPY_PATH_CLASS, COPY_PATH_ITEMS};
    let explorer = Focus { foreground_class: "CabinetWClass", focus_class: "DirectUIHWND" };
    let pilot = Focus { foreground_class: COPY_PATH_CLASS, focus_class: COPY_PATH_ITEMS };
    assert!(!keep_from_app(Key::Space, true, false, explorer), "plain Space reaches Explorer as before");
    assert!(keep_from_app(Key::Space, false, false, explorer), "a picked key is qlite's");
    assert!(keep_from_app(Key::Space, true, false, pilot), "File Pilot's own Space panel stays shut");
    assert!(!keep_from_app(Key::Space, true, true, pilot), "unless space_to_app lets it through");
    assert!(keep_from_app(Key::Space, false, true, pilot), "a picked key stays qlite's either way");
    assert!(!keep_from_app(Key::Escape, true, false, pilot));
    assert!(!keep_from_app(Key::Arrow, false, false, explorer));
}

#[test]
fn a_viewers_settings_change_is_saved_in_the_order_asked() {
    use qlite::documents::ViewMode;
    use qlite::settings::{Change, WindowRect};
    let mut h = Helper::new();
    let view = Change::View("pdf", ViewMode::Fit);
    let place = Change::Window(WindowRect { x: 1, y: 2, width: 300, height: 400 });
    assert_eq!(h.handle(Event::SaveSetting(view.clone())), vec![Action::SaveSetting(view)]);
    assert_eq!(h.handle(Event::SaveSetting(place.clone())), vec![Action::SaveSetting(place)]);
}
