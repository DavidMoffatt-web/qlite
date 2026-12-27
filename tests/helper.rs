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
        use qlite::helper::{Key, FIRST_SETTLE};
        let mut h = with("[types]\nsheet = false\n");
        let arrow = |h: &mut Helper, name: &str| {
            assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![Action::Wait(FIRST_SETTLE)]);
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
        assert_eq!(space(&mut h, Selection::One(file("backup.bak"))), vec![]);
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
    use qlite::file_managers::{by_class, Switches};
    use qlite::helper::{hook_wants, Focus, Key, Modifiers};

    const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };

    /// The focus as the Win32 side reports it for a window found by its class.
    fn focus(foreground: &str, focused: &str) -> Focus {
        Focus::inside(by_class(foreground, Switches::default()), focused, || false)
    }

    fn explorer_items() -> Focus {
        focus("CabinetWClass", "DirectUIHWND")
    }

    #[test]
    fn space_and_escape_in_an_explorer_items_view_or_on_the_desktop_reach_the_helper() {
        for f in [explorer_items(), focus("Progman", "SysListView32"), focus("WorkerW", "SysListView32"), focus("ExploreWClass", "DirectUIHWND")] {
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
            assert!(!hook_wants(Key::Space, m, explorer_items()), "{m:?}");
        }
    }
}

mod tray {
    //! The tray menu (Start with Windows, Open settings, Exit) and the QuickLook notice.

    use super::{file, space};
    use qlite::helper::{Action, Event, Helper, Selection, TrayCommand};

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
    fn an_elevated_file_manager_is_noticed_once() {
        use qlite::file_managers::FileManager;
        let mut h = Helper::new();
        let actions = h.handle(Event::ElevatedApp(FileManager::Everything));
        let [Action::Notice(text)] = actions.as_slice() else { panic!("{actions:?}") };
        assert!(text.contains("Everything is running as administrator") && text.contains("Everything Service"), "{text}");
        assert_eq!(h.handle(Event::ElevatedApp(FileManager::Everything)), vec![], "once per Helper run");
        let actions = h.handle(Event::ElevatedApp(FileManager::FilePilot));
        let [Action::Notice(text)] = actions.as_slice() else { panic!("{actions:?}") };
        assert!(text.starts_with("File Pilot is running as administrator"), "{text}");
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

    #[test]
    fn pipe_held_by_another_account_is_noticed_once() {
        let mut h = Helper::new();
        let actions = h.handle(Event::PipeHeldElsewhere);
        let [Action::Notice(text)] = actions.as_slice() else { panic!("{actions:?}") };
        assert!(text.contains("Another account"), "{text}");
        assert_eq!(h.handle(Event::PipeHeldElsewhere), vec![]);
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
    assert_eq!(h.handle(Event::Key(Key::Arrow)), vec![Action::Wait(qlite::helper::FIRST_SETTLE)]);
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

/// The focus as the Win32 side reports it for a window found by its class.
fn shell_focus(foreground: &str, focused: &str) -> qlite::helper::Focus {
    qlite::helper::Focus::inside(qlite::file_managers::by_class(foreground, Default::default()), focused, || false)
}

#[test]
fn the_hook_takes_clicks_only_in_an_items_view() {
    use qlite::helper::{hook_check, HookCheck, Modifiers};
    let none = Modifiers::default();
    let items = shell_focus("CabinetWClass", "DirectUIHWND");
    let tree = shell_focus("CabinetWClass", "SysTreeView32");
    let desktop = shell_focus("Progman", "SysListView32");
    let dialog = shell_focus("#32770", "DirectUIHWND");
    let preview = shell_focus("qlite_window", "qlite_window");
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
    use qlite::file_managers::{by_class, FileManager, Switches};
    use qlite::helper::{hook_wants, Focus, Key, Modifiers};
    const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };
    let mut on = Switches::default();
    on.set(FileManager::Everything, true);
    let everything = by_class("EVERYTHING_(1.5a)", on);
    // The hidden "result list has the focus" window is there.
    let list = Focus::inside(everything, "EVERYTHING_LISTVIEW", || true);
    let search = Focus::inside(everything, "Edit", || false);
    for key in [Key::Space, Key::Arrow, Key::Click, Key::Escape] {
        assert!(hook_wants(key, NONE, list), "{key:?}");
    }
    assert!(!hook_wants(Key::Space, NONE, search), "typing a space in the search box");
    assert!(!hook_wants(Key::Escape, NONE, search));
    // With the setting off Everything is no file manager.
    let off = Focus::inside(by_class("EVERYTHING_(1.5a)", Switches::default()), "EVERYTHING_LISTVIEW", || true);
    assert!(!hook_wants(Key::Space, NONE, off));
}

#[test]
fn file_pilot_previews_on_space_only_and_never_while_typing() {
    use qlite::file_managers::{by_exe, FileManager, Switches};
    use qlite::helper::{hook_wants, Focus, Key, Modifiers};
    const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };
    let mut on = Switches::default();
    on.set(FileManager::FilePilot, true);
    let pilot = by_exe("FPilot.exe", on);
    let list = Focus::inside(pilot, "x", || false);
    let typing = Focus::inside(pilot, "x", || true);
    assert!(hook_wants(Key::Space, NONE, list));
    assert!(hook_wants(Key::Escape, NONE, list));
    // Each read borrows the clipboard: arrows and clicks don't follow the selection here.
    assert!(!hook_wants(Key::Arrow, NONE, list));
    assert!(!hook_wants(Key::Click, NONE, list));
    assert!(!hook_wants(Key::Space, NONE, typing));
    assert!(!hook_wants(Key::Escape, NONE, typing));
    // Without the setting File Pilot is no file manager.
    let off = Focus::inside(by_exe("FPilot.exe", Switches::default()), "x", || false);
    assert!(!hook_wants(Key::Space, NONE, off));
}

#[test]
fn an_experimental_file_manager_says_so_once_with_where_to_report() {
    use qlite::helper::{Action, Event, Helper, ISSUES_URL};
    use qlite::settings::Settings;
    let mut h = Helper::default();
    let loaded = Settings::parse("[apps]\neverything = true\n");
    let actions = h.handle(Event::SettingsLoaded(loaded.clone()));
    // The hook and debug mode change too (see `reload`): only the notices matter here.
    let notices: Vec<_> = actions.into_iter().filter(|a| matches!(a, Action::Notice(_))).collect();
    match notices.as_slice() {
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
fn only_space_acts_in_a_list_read_through_the_clipboard() {
    use qlite::file_managers::{FileManager, FocusOn};
    use qlite::helper::{hook_check, Focus, HookCheck, Key, Modifiers};
    let old = Focus { manager: Some(FileManager::Everything), on: FocusOn::ItemsSpaceOnly };
    let none = Modifiers::default();
    assert_eq!(hook_check(Key::Space, none, old), HookCheck::Wanted);
    assert_eq!(hook_check(Key::Escape, none, old), HookCheck::Wanted);
    assert_eq!(hook_check(Key::Arrow, none, old), HookCheck::NotItemsView, "an arrow would borrow the clipboard");
    assert_eq!(hook_check(Key::Click, none, old), HookCheck::NotItemsView);
    let new = Focus { manager: Some(FileManager::Everything), on: FocusOn::Items };
    assert_eq!(hook_check(Key::Arrow, none, new), HookCheck::Wanted, "1.5 still follows the arrows");
}

#[test]
fn space_is_kept_from_copy_path_apps_and_for_a_picked_key_only() {
    use qlite::file_managers::{FileManager, FocusOn};
    use qlite::helper::{keep_from_app, Focus, Key};
    let explorer = shell_focus("CabinetWClass", "DirectUIHWND");
    for app in [FileManager::FilePilot, FileManager::OneCommander, FileManager::DirectoryOpus] {
        let pilot = Focus { manager: Some(app), on: FocusOn::Items };
        assert!(keep_from_app(Key::Space, true, false, pilot), "{app:?}'s own Space action stays shut");
        assert!(!keep_from_app(Key::Space, true, true, pilot), "unless space_to_app lets it through");
        assert!(keep_from_app(Key::Space, false, true, pilot), "a picked key stays qlite's either way");
        assert!(!keep_from_app(Key::Escape, true, false, pilot));
    }
    assert!(!keep_from_app(Key::Space, true, false, explorer), "plain Space reaches Explorer as before");
    assert!(keep_from_app(Key::Space, false, false, explorer), "a picked key is qlite's");
    assert!(!keep_from_app(Key::Arrow, false, false, explorer));
}

#[test]
fn a_viewers_settings_change_is_saved_in_the_order_asked_and_fill_fit_reaches_the_previews() {
    use qlite::documents::ViewMode;
    use qlite::settings::{Change, WindowRect};
    let mut h = Helper::new();
    let view = Change::View("pdf", ViewMode::Fit);
    let place = Change::Window(WindowRect { x: 1, y: 2, width: 300, height: 400 });
    assert_eq!(h.handle(Event::SaveSetting(view.clone())), vec![Action::SaveSetting(view), Action::PushSettings]);
    assert_eq!(h.settings().view_mode("pdf"), ViewMode::Fit);
    // T and the volume reach the other Previews too.
    for change in [Change::Thumbnails(false), Change::Wrap(false), Change::Volume(30)] {
        assert_eq!(h.handle(Event::SaveSetting(change.clone())), vec![Action::SaveSetting(change), Action::PushSettings]);
    }
    assert_eq!((h.settings().thumbnails, h.settings().wrap, h.settings().volume), (false, false, 30));
    assert_eq!(h.handle(Event::SaveSetting(place.clone())), vec![Action::SaveSetting(place)]);
}

#[test]
fn a_choice_the_administrator_made_is_not_changed_for_the_other_previews() {
    use qlite::documents::theme::Choice;
    use qlite::helper::TrayCommand;
    use qlite::settings::{Change, Settings};
    let mut h = Helper::new();
    let mut loaded = Settings::parse("[view]\ntheme = \"dark\"\n");
    loaded.locked = vec![("view", "theme"), ("view", "thumbnails")];
    h.handle(Event::SettingsLoaded(loaded));
    assert_eq!(h.handle(Event::SaveSetting(Change::Thumbnails(false))), vec![Action::SaveSetting(Change::Thumbnails(false))]);
    assert_eq!(h.handle(Event::Tray(TrayCommand::Theme(Choice::Light))), vec![Action::SetTheme(Choice::Light)]);
    // What a later push carries is still the administrator's.
    assert_eq!((h.settings().theme, h.settings().thumbnails), (Choice::Dark, true));
}

mod reload {
    //! A settings reload applies exactly what changed since the settings the Helper last had.

    use qlite::documents::theme::Choice;
    use qlite::helper::{Action, Event, Helper, TrayCommand};
    use qlite::settings::Settings;

    fn load(h: &mut Helper, text: &str) -> Vec<Action> {
        h.handle(Event::SettingsLoaded(Settings::parse(text)))
    }

    #[test]
    fn the_same_file_again_changes_nothing() {
        let mut h = Helper::new();
        let text = "[keys]\npreview = \"ctrl+space\"\n[view]\ntheme = \"dark\"\n[debug]\nenabled = true\n";
        assert!(!load(&mut h, text).is_empty());
        assert_eq!(load(&mut h, text), vec![]);
    }

    #[test]
    fn a_new_preview_key_reaches_the_hook_and_the_open_previews() {
        let mut h = Helper::new();
        let actions = load(&mut h, "[keys]\npreview = \"ctrl+space\"\n");
        let keys = Settings::parse("[keys]\npreview = \"ctrl+space\"\n").settings.keys();
        assert_eq!(actions, vec![Action::ApplyKeys(keys), Action::PushSettings]);
        // Back to Space: both again.
        let actions = load(&mut h, "");
        assert_eq!(actions, vec![Action::ApplyKeys(Settings::default().keys()), Action::PushSettings]);
    }

    #[test]
    fn other_app_switches_reach_the_hook_but_not_the_previews() {
        let mut h = Helper::new();
        let actions = load(&mut h, "[apps]\nspace_to_app = true\n");
        assert_eq!(actions, vec![Action::ApplyKeys(Settings::parse("[apps]\nspace_to_app = true\n").settings.keys())]);
    }

    #[test]
    fn a_new_theme_is_shown_once_without_saving_it_again() {
        let mut h = Helper::new();
        assert_eq!(load(&mut h, "[view]\ntheme = \"dark\"\n"), vec![Action::ShowTheme(Choice::Dark), Action::PushSettings]);
        assert_eq!(load(&mut h, "[view]\ntheme = \"dark\"\n"), vec![]);
    }

    #[test]
    fn a_theme_picked_in_the_tray_is_not_shown_twice_when_the_file_is_read_again() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::Tray(TrayCommand::Theme(Choice::Light))), vec![Action::SetTheme(Choice::Light), Action::PushSettings]);
        assert_eq!(load(&mut h, "[view]\ntheme = \"light\"\n"), vec![]);
    }

    #[test]
    fn debug_mode_follows_the_file() {
        let mut h = Helper::new();
        assert_eq!(load(&mut h, "[debug]\nenabled = true\n"), vec![Action::SetDebug(true)]);
        assert_eq!(load(&mut h, "[debug]\nenabled = false\n"), vec![Action::SetDebug(false)]);
    }

    #[test]
    fn every_setting_a_preview_goes_by_is_sent() {
        for text in [
            "[types]\nsheet = false\n",
            "[sheet]\nmax_rows = 100\n",
            "[media]\nautoplay = false\n",
            "[program]\nhash = true\n",
            "[view]\nthumbnails = false\n",
            "[security]\nshield = true\n",
            "[security]\ntrusted_servers = [\"fs01\"]\n",
        ] {
            assert_eq!(load(&mut Helper::new(), text), vec![Action::PushSettings], "{text}");
        }
    }

    #[test]
    fn what_no_running_preview_goes_by_is_not_sent() {
        let text = "[security]\nsandbox = false\ncontainer = false\n[updates]\ncheck = false\n\
                    [window]\nx = 10\ny = 10\nwidth = 800\nheight = 600\n";
        assert_eq!(load(&mut Helper::new(), text), vec![]);
    }

    #[test]
    fn several_changes_come_in_one_reload_in_a_fixed_order() {
        let mut h = Helper::new();
        let text = "[keys]\npreview = \"f2\"\n[view]\ntheme = \"dark\"\n[debug]\nenabled = true\n";
        let actions = load(&mut h, text);
        let keys = Settings::parse(text).settings.keys();
        assert_eq!(
            actions,
            vec![Action::ApplyKeys(keys), Action::SetDebug(true), Action::ShowTheme(Choice::Dark), Action::PushSettings]
        );
    }
}

/// QuickLook's pipe (`[apps] quicklook_apps`): RustyFiles and Arke send their own selection.
mod quicklook_pipe {
    use super::*;
    use qlite::handover::How;
    use qlite::preview_request::{Asker, PreviewRequest};

    fn toggle(h: &mut Helper, name: &str) -> Vec<Action> {
        h.handle(Event::Asked(Asker::Pipe, PreviewRequest::File { how: How::Toggle, path: file(name), host: None }))
    }

    fn switch(h: &mut Helper, name: &str) -> Vec<Action> {
        h.handle(Event::Asked(Asker::Pipe, PreviewRequest::File { how: How::Switch, path: file(name), host: None }))
    }

    #[test]
    fn toggle_opens_moves_and_closes_like_space() {
        let mut h = Helper::new();
        assert_eq!(toggle(&mut h, "a.pdf"), vec![Action::Show(file("a.pdf"))]);
        assert_eq!(toggle(&mut h, "b.pdf"), vec![Action::Show(file("b.pdf"))]);
        assert_eq!(toggle(&mut h, "b.pdf"), vec![Action::Close]);
    }

    #[test]
    fn switch_follows_only_while_a_preview_is_open() {
        let mut h = Helper::new();
        assert_eq!(switch(&mut h, "a.pdf"), vec![]);
        toggle(&mut h, "a.pdf");
        assert_eq!(switch(&mut h, "a.pdf"), vec![]);
        assert_eq!(switch(&mut h, "b.pdf"), vec![Action::Show(file("b.pdf"))]);
        h.handle(Event::ViewerGone);
        assert_eq!(switch(&mut h, "c.pdf"), vec![]);
    }

    #[test]
    fn close_closes_an_open_preview() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::Asked(Asker::Pipe, PreviewRequest::Close)), vec![]);
        toggle(&mut h, "a.pdf");
        assert_eq!(h.handle(Event::Asked(Asker::Pipe, PreviewRequest::Close)), vec![Action::Close]);
    }

    #[test]
    fn a_pipe_message_makes_an_outstanding_space_read_stale() {
        let mut h = Helper::new();
        assert_eq!(h.handle(Event::Key(Key::Space)), vec![Action::ReadSelection]);
        toggle(&mut h, "a.pdf");
        assert_eq!(h.handle(Event::Selected(Selection::One(file("b.pdf")))), vec![]);
    }
}

/// Requests from the command line (`--toggle`, `--switch`, `--close`, a plain path), with a
/// host's frame or without.
mod command_line {
    use super::*;
    use qlite::handover::How;
    use qlite::preview_request::{Asker, PreviewRequest};

    const WISP: &str = "frame=1,2,3,4;closed=Local\\wisp";

    fn ask(h: &mut Helper, how: How, name: &str, host: Option<&str>) -> Vec<Action> {
        h.handle(Event::Asked(Asker::CommandLine, PreviewRequest::File { how, path: file(name), host: host.map(str::to_string) }))
    }

    fn close(h: &mut Helper) -> Vec<Action> {
        h.handle(Event::Asked(Asker::CommandLine, PreviewRequest::Close))
    }

    fn in_frame(name: &str) -> Vec<Action> {
        vec![Action::ShowHosted { path: file(name), host: WISP.into(), failed: false }]
    }

    fn space(h: &mut Helper, sel: Selection) -> Vec<Action> {
        assert_eq!(h.handle(Event::Key(Key::Space)), vec![Action::ReadSelection]);
        h.handle(Event::Selected(sel))
    }

    #[test]
    fn a_launchers_key_opens_moves_and_closes_the_preview_in_its_frame() {
        let mut h = Helper::new();
        assert_eq!(ask(&mut h, How::Switch, "a.pdf", Some(WISP)), vec![], "a switch opens nothing");
        assert_eq!(ask(&mut h, How::Toggle, "a.pdf", Some(WISP)), in_frame("a.pdf"));
        assert_eq!(ask(&mut h, How::Switch, "b.pdf", Some(WISP)), in_frame("b.pdf"));
        assert_eq!(ask(&mut h, How::Switch, "c.pdf", None), in_frame("c.pdf"), "without a spec it stays in its frame");
        // The host may wait for `ready` after each spec it sends, the same file included.
        assert_eq!(ask(&mut h, How::Switch, "c.pdf", Some(WISP)), in_frame("c.pdf"));
        assert_eq!(ask(&mut h, How::Toggle, "c.pdf", Some(WISP)), vec![Action::Close]);
        assert_eq!(ask(&mut h, How::Switch, "a.pdf", Some(WISP)), vec![]);
        assert_eq!(ask(&mut h, How::Toggle, "c.pdf", Some(WISP)), in_frame("c.pdf"));
        assert_eq!(close(&mut h), vec![Action::Close]);
    }

    #[test]
    fn explorer_leaves_a_hosted_preview_alone_until_space_on_a_file() {
        let mut h = Helper::new();
        ask(&mut h, How::Toggle, "a.pdf", Some(WISP));
        assert!(!h.follows_selection(), "clicks aren't watched");
        for event in [Event::Key(Key::Arrow), Event::ArrowRepeat, Event::ArrowReleased, Event::Key(Key::Click), Event::Key(Key::Escape)] {
            assert_eq!(h.handle(event), vec![]);
        }
        assert_eq!(space(&mut h, Selection::Nothing), vec![]);
        assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))], "taken over, not closed");
        assert!(h.follows_selection());
        assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Close]);
    }

    #[test]
    fn a_launcher_takes_over_the_preview_explorer_opened() {
        let mut h = Helper::new();
        assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
        assert_eq!(ask(&mut h, How::Toggle, "a.pdf", Some(WISP)), in_frame("a.pdf"), "moved into its frame, not closed");
    }

    #[test]
    fn after_a_switch_the_helper_knows_what_is_showing() {
        let mut h = Helper::new();
        space(&mut h, Selection::One(file("a.pdf")));
        assert_eq!(ask(&mut h, How::Switch, "b.pdf", None), vec![Action::Show(file("b.pdf"))]);
        assert_eq!(space(&mut h, Selection::One(file("a.pdf"))), vec![Action::Show(file("a.pdf"))]);
    }

    #[test]
    fn a_plain_path_shows_the_file_again_and_ignores_type_switches() {
        let mut h = Helper::new();
        assert_eq!(ask(&mut h, How::Show, "a.pdf", None), vec![Action::Show(file("a.pdf"))]);
        assert_eq!(ask(&mut h, How::Show, "a.pdf", None), vec![Action::Show(file("a.pdf"))]);
        assert_eq!(ask(&mut h, How::Toggle, "A.PDF", None), vec![Action::Close], "paths compare as Windows does");
    }

    #[test]
    fn close_reaches_a_preview_the_helper_does_not_know() {
        assert_eq!(close(&mut Helper::new()), vec![Action::Close]);
    }

    #[test]
    fn a_crash_in_a_hosts_frame_shows_its_card_there_once() {
        let mut h = Helper::new();
        ask(&mut h, How::Toggle, "a.pdf", Some(WISP));
        assert_eq!(
            h.handle(Event::ViewerCrashed),
            vec![Action::ShowHosted { path: file("a.pdf"), host: WISP.into(), failed: true }]
        );
        assert_eq!(h.handle(Event::ViewerCrashed), vec![]);
        assert!(!h.follows_selection());
        // Closed another way: the next Space is an ordinary one.
        assert_eq!(space(&mut h, Selection::One(file("b.pdf"))), vec![Action::Show(file("b.pdf"))]);
    }
}

use qlite::helper::{Modifiers, SeenModifiers};
use qlite::hotkey::Hotkey;

const LALT: u16 = 0xA4;
const SPACE: u16 = 0x20;

#[test]
fn alt_seen_by_the_hook_keeps_alt_space_from_previewing() {
    // Another app swallowed Alt, so Windows says nothing is held; the hook saw it go down.
    let mut seen = SeenModifiers::default();
    seen.key(LALT, true, 1_000);
    seen.key(SPACE, true, 1_050);
    let held = Modifiers::default() | seen.held(1_050);
    assert!(held.alt);
    assert!(!Hotkey::default().matches(SPACE, held));
    // A user who chose Alt+Space still gets it.
    assert!(Hotkey::parse("alt+space").unwrap().matches(SPACE, held));
}

#[test]
fn a_modifier_let_go_is_no_longer_held() {
    let mut seen = SeenModifiers::default();
    seen.key(LALT, true, 1_000);
    seen.key(LALT, false, 1_100);
    assert_eq!(seen.held(1_200), Modifiers::default());
    assert!(Hotkey::default().matches(SPACE, seen.held(1_200)));
}

#[test]
fn a_lost_key_up_stops_counting_once_the_key_would_have_repeated() {
    let mut seen = SeenModifiers::default();
    seen.key(0xA2, true, 5_000); // Ctrl, then Ctrl+Alt+Del: the key-up never reaches the hook
    assert!(seen.held(5_000 + SeenModifiers::FRESH_MS - 1).ctrl);
    assert_eq!(seen.held(5_000 + SeenModifiers::FRESH_MS), Modifiers::default());
    // Held keys repeat, which keeps them counted.
    seen.key(0xA2, true, 5_000 + SeenModifiers::FRESH_MS);
    assert!(seen.held(5_000 + SeenModifiers::FRESH_MS + 30).ctrl);
}

#[test]
fn seen_modifiers_cover_left_right_and_generic_codes_and_the_tick_count_wrapping() {
    for (vk, want) in [
        (0x11, Modifiers { ctrl: true, ..Default::default() }),
        (0xA3, Modifiers { ctrl: true, ..Default::default() }),
        (0xA1, Modifiers { shift: true, ..Default::default() }),
        (0x12, Modifiers { alt: true, ..Default::default() }),
        (0xA5, Modifiers { alt: true, ..Default::default() }),
        (0x5C, Modifiers { win: true, ..Default::default() }),
    ] {
        let mut seen = SeenModifiers::default();
        seen.key(vk, true, u32::MAX - 10);
        assert_eq!(seen.held(20), want, "vk {vk:#x}");
    }
    let mut seen = SeenModifiers::default();
    seen.key(SPACE, true, 0);
    assert_eq!(seen.held(0), Modifiers::default());
}

#[test]
fn startup_program_reads_the_quoted_path_or_the_bare_one() {
    use qlite::helper::{startup_command, startup_program};
    let exe = PathBuf::from("C:\\Program Files\\qlite\\qlite.exe");
    // What qlite writes, and what the shared-host guide's reg add line writes.
    assert_eq!(startup_program(&startup_command(&exe)), Some(exe.clone()));
    assert_eq!(startup_program("\"C:\\Program Files\\qlite\\qlite.exe\""), Some(exe));
    // Typed by hand without quotes.
    assert_eq!(startup_program("C:\\qlite\\qlite.exe"), Some(PathBuf::from("C:\\qlite\\qlite.exe")));
    assert_eq!(startup_program("C:\\qlite\\qlite.exe --helper"), Some(PathBuf::from("C:\\qlite\\qlite.exe")));
    assert_eq!(startup_program("  "), None);
    assert_eq!(startup_program("\"C:\\no-end"), None);
}

#[test]
fn explorers_xaml_list_on_home_keeps_plain_space_and_still_follows_arrows() {
    use qlite::file_managers::XAML_ITEMS_VIEW;
    use qlite::helper::{hook_wants, keep_from_app, Key, Modifiers};
    let home = shell_focus("CabinetWClass", XAML_ITEMS_VIEW);
    // Home drops the selection on Space before qlite reads it, so Explorer never sees it.
    assert!(keep_from_app(Key::Space, true, false, home));
    assert!(keep_from_app(Key::Space, true, true, home), "space_to_app is for other apps");
    assert!(!keep_from_app(Key::Arrow, true, false, home));
    for key in [Key::Space, Key::Arrow, Key::Click, Key::Escape] {
        assert!(hook_wants(key, Modifiers::default(), home), "{key:?}");
    }
}

mod press_mode {
    //! `[keys] press`: whether letting the preview key go closes the Preview.

    use super::{file, space};
    use qlite::handover::How;
    use qlite::helper::{Action, Event, HeldKey, Helper, Key, PinCheck, PressFor, Selection};
    use qlite::hotkey::vk;
    use qlite::preview_request::{Asker, PreviewRequest};
    use qlite::settings::{PressMode, Settings};

    fn holding() -> Helper {
        let mut h = Helper::new();
        h.handle(Event::SettingsLoaded(Settings::parse("[keys]\npress = \"hold\"\n")));
        h
    }

    fn one(name: &str) -> Selection {
        Selection::One(file(name))
    }

    #[test]
    fn letting_go_closes_the_preview() {
        let mut h = holding();
        assert_eq!(space(&mut h, one("a.pdf")), vec![Action::Show(file("a.pdf"))]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![Action::Close]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
        assert_eq!(space(&mut h, one("a.pdf")), vec![Action::Show(file("a.pdf"))]);
    }

    #[test]
    fn by_default_a_tap_opens_it_until_the_next_press_and_a_long_press_only_while_held() {
        let mut h = Helper::new();
        // A tap: the hook reports no release.
        space(&mut h, one("a.pdf"));
        assert_eq!(space(&mut h, one("a.pdf")), vec![Action::Close]);
        // That press was held on: there is nothing left to close.
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
        space(&mut h, one("a.pdf"));
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![Action::Close]);
        // Held on another file with a Preview open: it moves there, then closes.
        space(&mut h, one("a.pdf"));
        assert_eq!(space(&mut h, one("b.pdf")), vec![Action::Show(file("b.pdf"))]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![Action::Close]);
    }

    #[test]
    fn only_a_long_press_closes_on_release_unless_set_otherwise() {
        assert_eq!(Settings::default().press, PressMode::Auto);
        assert!(!PressMode::Auto.closes_after(PressMode::LONG_MS - 1));
        assert!(PressMode::Auto.closes_after(PressMode::LONG_MS));
        assert!(!PressMode::Tap.closes_after(60_000));
        assert!(PressMode::Hold.closes_after(0));
    }

    #[test]
    fn with_tap_letting_go_changes_nothing() {
        let mut h = Helper::new();
        h.handle(Event::SettingsLoaded(Settings::parse("[keys]\npress = \"tap\"\n")));
        space(&mut h, one("a.pdf"));
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
        assert_eq!(space(&mut h, one("a.pdf")), vec![Action::Close]);
    }

    #[test]
    fn a_preview_left_open_by_a_lost_key_up_stays_for_the_next_press_and_closes_with_it() {
        let mut h = holding();
        space(&mut h, one("a.pdf"));
        assert_eq!(space(&mut h, one("a.pdf")), vec![]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![Action::Close]);
    }

    #[test]
    fn it_follows_the_arrows_while_held_and_not_after() {
        let mut h = holding();
        space(&mut h, one("a.pdf"));
        h.handle(Event::Key(Key::Arrow));
        h.handle(Event::Settled);
        assert_eq!(h.handle(Event::Selected(one("b.pdf"))), vec![Action::Show(file("b.pdf"))]);
        h.handle(Event::Key(Key::Arrow));
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![Action::Close]);
        assert_eq!(h.handle(Event::Settled), vec![]);
    }

    #[test]
    fn a_preview_pinned_while_held_stays() {
        let mut h = holding();
        space(&mut h, one("a.pdf"));
        h.handle(Event::PreviewPinned);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
        // Holding the key on the pinned file only brings its window forward.
        assert_eq!(space(&mut h, one("a.pdf")), vec![Action::RaisePinned(file("a.pdf"))]);
        assert_eq!(h.handle(Event::PinnedChecked(PinCheck { raised: true, any_open: true })), vec![]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
    }

    #[test]
    fn escape_closes_it_early() {
        let mut h = holding();
        space(&mut h, one("a.pdf"));
        assert_eq!(h.handle(Event::Key(Key::Escape)), vec![Action::Close]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
    }

    #[test]
    fn the_file_card_after_a_crash_closes_too() {
        let mut h = holding();
        space(&mut h, one("a.pdf"));
        assert_eq!(h.handle(Event::ViewerCrashed), vec![Action::ShowFailed(file("a.pdf"))]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![Action::Close]);
    }

    #[test]
    fn a_file_another_app_asked_for_is_not_closed_and_its_own_key_still_toggles() {
        let mut h = holding();
        space(&mut h, one("a.pdf"));
        let ask = |how| Event::Asked(Asker::Pipe, PreviewRequest::File { how, path: file("b.pdf"), host: None });
        assert_eq!(h.handle(ask(How::Show)), vec![Action::Show(file("b.pdf"))]);
        assert_eq!(h.handle(Event::PreviewKeyReleased), vec![]);
        assert_eq!(h.handle(ask(How::Toggle)), vec![Action::Close]);
    }

    #[test]
    fn repeats_are_told_from_a_new_press() {
        let mut k = HeldKey::default();
        assert_eq!(k.repeats(vk::SPACE, 1000), None);
        assert_eq!(k.release(vk::SPACE, 1000), None);
        k.press(vk::SPACE, 1000, PressFor::Helper);
        assert_eq!(k.repeats(vk::SPACE, 2000), Some(PressFor::Helper), "after the longest repeat delay");
        assert_eq!(k.repeats(vk::SPACE, 2030), Some(PressFor::Helper));
        assert_eq!(k.repeats(vk::F5, 2040), None);
        assert_eq!(k.release(vk::F5, 2045), None);
        assert_eq!(k.release(vk::SPACE, 2050), Some(1050), "down since its first key-down");
        assert_eq!(k.repeats(vk::SPACE, 2050), None);
        // The key-up never came: a press much later is a new one.
        k.press(vk::SPACE, 3000, PressFor::Helper);
        assert_eq!(k.repeats(vk::SPACE, 9000), None);
        // Held in silence (another key took over the repeats), its key-up still counts.
        assert_eq!(k.release(vk::SPACE, 9010), Some(6010));
    }

    /// A space held in a text box or in the Preview's own window, which closes on it and hands
    /// the focus back to Explorer: neither its repeats nor its key-up are the Helper's.
    #[test]
    fn a_press_for_another_app_never_becomes_the_helpers_while_held() {
        let mut k = HeldKey::default();
        k.press(vk::SPACE, 1000, PressFor::App);
        assert_eq!(k.repeats(vk::SPACE, 1500), Some(PressFor::App));
        assert_eq!(k.repeats(vk::SPACE, 1530), Some(PressFor::App));
        assert_eq!(k.release(vk::SPACE, 1540), None);
        assert_eq!(k.repeats(vk::SPACE, 1560), None, "let go, so a new press");
    }
}
