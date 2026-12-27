//! The file managers Space previews from, and everything that differs between them.

use std::path::PathBuf;

use qlite::file_managers::{by_class, by_exe, focus_on, parse_copied, parse_opus, spec, window_text_path, FileManager, FocusOn, Read, Switches, ALL};
use qlite::helper::Selection;

fn on(apps: &[FileManager]) -> Switches {
    let mut s = Switches::default();
    for &m in apps {
        s.set(m, true);
    }
    s
}

#[test]
fn explorer_the_desktop_and_file_dialogs_are_known_by_class_and_always_on() {
    let off = Switches::default();
    assert_eq!(by_class("CabinetWClass", off), Some(FileManager::Explorer));
    assert_eq!(by_class("ExploreWClass", off), Some(FileManager::Explorer));
    assert_eq!(by_class("Progman", off), Some(FileManager::Desktop));
    assert_eq!(by_class("WorkerW", off), Some(FileManager::Desktop));
    assert_eq!(by_class("#32770", off), Some(FileManager::FileDialog));
    assert_eq!(by_class("Notepad", off), None);
    assert_eq!(by_class("qlite_window", off), None);
}

#[test]
fn everything_is_known_by_its_class_prefix_only_while_switched_on() {
    let everything = on(&[FileManager::Everything]);
    assert_eq!(by_class("EVERYTHING", everything), Some(FileManager::Everything));
    assert_eq!(by_class("EVERYTHING_(1.5a)", everything), Some(FileManager::Everything));
    assert_eq!(by_class("EVERYTHING_(1.5a)", Switches::default()), None);
}

#[test]
fn copy_path_apps_are_known_by_exe_name_only_while_switched_on() {
    let both = on(&[FileManager::FilePilot, FileManager::OneCommander]);
    assert_eq!(by_exe("FPilot.exe", both), Some(FileManager::FilePilot));
    assert_eq!(by_exe("filepilot.EXE", both), Some(FileManager::FilePilot));
    assert_eq!(by_exe("OneCommander.exe", both), Some(FileManager::OneCommander));
    assert_eq!(by_exe("explorer.exe", both), None);
    assert_eq!(by_exe("FPilot.exe", on(&[FileManager::OneCommander])), None);
    assert_eq!(by_exe("OneCommander.exe", on(&[FileManager::FilePilot])), None);
    // Explorer's own exe never classifies a window: its windows go by class.
    assert_eq!(by_exe("explorer.exe", on(&[FileManager::Explorer])), None);
}

#[test]
fn switches_only_matter_for_opt_in_apps() {
    let mut s = Switches::default();
    assert!(s.on(FileManager::Explorer) && s.on(FileManager::Desktop) && s.on(FileManager::FileDialog));
    assert!(!s.on(FileManager::Everything) && !s.any_copy_path());
    s.set(FileManager::Explorer, false);
    assert!(s.on(FileManager::Explorer), "built-in kinds can't be switched off");
    s.set(FileManager::OneCommander, true);
    assert!(s.on(FileManager::OneCommander) && s.any_copy_path());
    assert_eq!(s.opt_in_on(), vec![FileManager::OneCommander]);
    s.set(FileManager::OneCommander, false);
    assert_eq!(s, Switches::default());
}

#[test]
fn every_opt_in_app_has_a_settings_key_and_a_label() {
    let opt_in: Vec<_> = ALL.iter().filter(|m| spec(**m).setting.is_some()).collect();
    assert_eq!(
        opt_in,
        [&FileManager::Everything, &FileManager::FilePilot, &FileManager::OneCommander, &FileManager::DirectoryOpus, &FileManager::QuickLookApps]
    );
    let keys: Vec<_> = opt_in.iter().map(|m| spec(**m).setting.unwrap()).collect();
    assert_eq!(keys, ["everything", "filepilot", "onecommander", "directoryopus", "quicklook_apps"], "the settings file's keys stay as they were");
    for m in opt_in {
        assert!(!spec(*m).label.is_empty() && !spec(*m).note.is_empty(), "{m:?}");
        assert_eq!(FileManager::from_setting(spec(*m).setting.unwrap()), Some(*m));
    }
    assert_eq!(FileManager::from_setting("space_to_app"), None);
    assert_eq!(FileManager::from_setting("explorer"), None);
}

#[test]
fn each_kind_reads_its_selection_its_own_way() {
    assert_eq!(spec(FileManager::Explorer).read, Read::Shell);
    assert_eq!(spec(FileManager::Desktop).read, Read::Shell);
    assert_eq!(spec(FileManager::FileDialog).read, Read::FileDialog);
    assert_eq!(spec(FileManager::Everything).read, Read::WindowText);
    assert_eq!(spec(FileManager::FilePilot).read, Read::CopyPathKeys);
    assert_eq!(spec(FileManager::OneCommander).read, Read::CopyPathKeys);
    assert_eq!(spec(FileManager::DirectoryOpus).read, Read::OpusMessage);
    assert_eq!(spec(FileManager::QuickLookApps).read, Read::QuickLookPipe);
}

#[test]
fn quicklook_apps_have_no_window_the_hook_could_act_in() {
    let all = on(&[FileManager::QuickLookApps]);
    for class in ["ArkeWindow", "", "CabinetWClass"] {
        assert_ne!(by_class(class, all), Some(FileManager::QuickLookApps), "{class}");
    }
    for exe in ["arke.exe", "rustyfiles.exe", ""] {
        assert_eq!(by_exe(exe, all), None, "{exe}");
    }
    assert!(!all.any_copy_path(), "no exe lookups on the hook for it");
}

#[test]
fn only_clipboard_apps_skip_arrows_and_clicks_and_apps_with_a_space_of_their_own_keep_it() {
    for m in ALL {
        let clipboard = spec(*m).read == Read::CopyPathKeys;
        assert_eq!(spec(*m).follows_selection, !clipboard, "{m:?}");
        assert_eq!(spec(*m).keeps_space, clipboard || *m == FileManager::DirectoryOpus, "{m:?}");
    }
}

#[test]
fn previews_open_beside_explorer_and_dialogs_only() {
    let beside: Vec<_> = ALL.iter().filter(|m| spec(**m).beside).collect();
    assert_eq!(beside, [&FileManager::Explorer, &FileManager::FileDialog]);
}

#[test]
fn the_focus_is_in_the_items_view_by_class_for_shell_views() {
    let never = || panic!("shell views need no extra look");
    for m in [FileManager::Explorer, FileManager::Desktop, FileManager::FileDialog] {
        for class in ["DirectUIHWND", "SysListView32", "SHELLDLL_DefView"] {
            assert_eq!(focus_on(m, class, never), FocusOn::Items, "{m:?} {class}");
        }
        assert_eq!(focus_on(m, "Edit", never), FocusOn::TextBox);
        for class in ["SysTreeView32", "ComboBox", "Button", "Windows.UI.Input.InputSite.WindowClass"] {
            assert_eq!(focus_on(m, class, never), FocusOn::Other, "{m:?} {class}");
        }
    }
}

#[test]
fn everythings_result_list_is_found_by_its_hidden_window() {
    assert_eq!(focus_on(FileManager::Everything, "EVERYTHING_LISTVIEW", || true), FocusOn::Items);
    assert_eq!(focus_on(FileManager::Everything, "EVERYTHING_LISTVIEW", || false), FocusOn::Other);
    // The search box is never the result list, whatever the hidden window says.
    assert_eq!(focus_on(FileManager::Everything, "Edit", || true), FocusOn::TextBox);
}

#[test]
fn everything_14s_result_list_has_no_hidden_window_and_is_found_by_class() {
    // 1.4 keeps no hidden window: its results are a plain list view, read on Space only.
    assert_eq!(focus_on(FileManager::Everything, "SysListView32", || false), FocusOn::ItemsSpaceOnly);
    // 1.5's hidden window wins wherever it is.
    assert_eq!(focus_on(FileManager::Everything, "SysListView32", || true), FocusOn::Items);
    for class in ["Edit", "ComboBox", "msctls_statusbar32"] {
        assert_ne!(focus_on(FileManager::Everything, class, || false), FocusOn::ItemsSpaceOnly, "{class}");
    }
}

#[test]
fn a_showing_caret_means_typing_in_copy_path_apps() {
    for m in [FileManager::FilePilot, FileManager::OneCommander] {
        assert_eq!(focus_on(m, "anything", || false), FocusOn::Items);
        assert_eq!(focus_on(m, "anything", || true), FocusOn::TextBox);
    }
}

#[test]
fn copied_text_is_one_path_or_several() {
    assert_eq!(parse_copied("C:\\a\\b.pdf"), Selection::One(PathBuf::from("C:\\a\\b.pdf")));
    assert_eq!(parse_copied("\"C:\\a b\\c.txt\"\r\n"), Selection::One(PathBuf::from("C:\\a b\\c.txt")));
    assert_eq!(parse_copied("  \\\\server\\share\\x.png  "), Selection::One(PathBuf::from("\\\\server\\share\\x.png")));
    assert_eq!(parse_copied("C:\\a.txt\r\nC:\\b.txt"), Selection::Many);
    assert_eq!(parse_copied(""), Selection::Nothing);
    assert_eq!(parse_copied("\r\n  \r\n"), Selection::Nothing);
    assert_eq!(parse_copied("just some words"), Selection::Nothing);
}

#[test]
fn directory_opus_is_known_by_its_window_class_only_while_switched_on() {
    let opus = on(&[FileManager::DirectoryOpus]);
    assert_eq!(by_class("dopus.lister", opus), Some(FileManager::DirectoryOpus));
    assert_eq!(by_class("dopus.lister", Switches::default()), None);
    // Its other windows (Preferences, the viewer) keep their Space.
    assert_eq!(by_class("#32770", opus), Some(FileManager::FileDialog));
    assert_eq!(by_class("DOpus.ParentWindow", opus), None);
    assert!(!opus.any_copy_path());
    assert_eq!(focus_on(FileManager::DirectoryOpus, "anything", || false), FocusOn::Items);
    assert_eq!(focus_on(FileManager::DirectoryOpus, "anything", || true), FocusOn::TextBox, "renaming or typing a path");
}

#[test]
fn directory_opus_answers_with_the_selected_items() {
    let answer = |items: &str| format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<results command=\"listsel\" result=\"1\">\n<items path=\"C:\\a\">{items}</items>\n</results>");
    let one = |p: &str| Selection::One(PathBuf::from(p));
    assert_eq!(parse_opus(&answer(r#"<item name="b.txt" path="C:\a\b.txt" />"#)), one("C:\\a\\b.txt"));
    assert_eq!(parse_opus(&answer(r#"<item path="C:\R&amp;D\it&apos;s é 好.pdf"/>"#)), one("C:\\R&D\\it's é 好.pdf"));
    assert_eq!(parse_opus(&answer(r#"<item path="\\server\share\x.png"></item>"#)), one("\\\\server\\share\\x.png"));
    assert_eq!(parse_opus(&answer(r#"<item path="C:\folder\"/>"#)), one("C:\\folder"));
    assert_eq!(parse_opus(&answer(r#"<item path="C:\"/>"#)), one("C:\\"));
    assert_eq!(parse_opus(&answer(r#"<item path="C:\1"/><item path="C:\2"/>"#)), Selection::Many);
    assert_eq!(parse_opus(&answer("")), Selection::Nothing);
    assert_eq!(parse_opus(&answer(r#"<item path="lib://Documents"/>"#)), Selection::Nothing, "not a file's path");
    for bad in ["", "no xml", "<results/>", "<items><item path=\"C:\\a"] {
        assert_eq!(parse_opus(bad), Selection::Unknown, "{bad}");
    }
}

#[test]
fn everythings_window_text_is_the_focused_results_path() {
    assert_eq!(window_text_path("C:\\x\\y.jpg"), Selection::One(PathBuf::from("C:\\x\\y.jpg")));
    assert_eq!(window_text_path(" D:\\z.mp4 \0"), Selection::One(PathBuf::from("D:\\z.mp4")));
    assert_eq!(window_text_path(""), Selection::Nothing);
    assert_eq!(window_text_path("y.jpg"), Selection::Nothing);
}

mod remembered_app {
    //! The hook remembers the last process it looked up, so it doesn't read the exe name on
    //! every key press. What it remembers must stop counting once the switches change.

    use qlite::file_managers::{ExeCache, FileManager, Switches};

    fn with(m: FileManager) -> Switches {
        let mut s = Switches::default();
        s.set(m, true);
        s
    }

    #[test]
    fn the_same_process_with_the_same_switches_is_remembered() {
        let s = with(FileManager::FilePilot);
        let cache = ExeCache::remember(42, s, Some(FileManager::FilePilot));
        assert_eq!(cache.recall(42, s), Some(Some(FileManager::FilePilot)));
        let cache = ExeCache::remember(43, s, None);
        assert_eq!(cache.recall(43, s), Some(None));
    }

    #[test]
    fn another_process_is_looked_up_again() {
        let s = with(FileManager::FilePilot);
        assert_eq!(ExeCache::remember(42, s, None).recall(7, s), None);
        assert_eq!(ExeCache::EMPTY.recall(0, s), None);
    }

    #[test]
    fn switching_an_app_on_while_it_is_in_front_takes_effect_at_once() {
        // One Commander in front while only File Pilot is on: remembered as no file manager.
        let before = with(FileManager::FilePilot);
        let cache = ExeCache::remember(42, before, None);
        // Now One Commander is switched on too: the next key press must look again.
        let mut after = before;
        after.set(FileManager::OneCommander, true);
        assert_eq!(cache.recall(42, after), None);
    }

    #[test]
    fn it_round_trips_through_one_word() {
        let s = with(FileManager::OneCommander);
        let cache = ExeCache::remember(u32::MAX, s, Some(FileManager::OneCommander));
        assert_eq!(ExeCache::from_bits(cache.bits()).recall(u32::MAX, s), Some(Some(FileManager::OneCommander)));
    }
    #[test]
    fn switches_past_the_eighth_keep_their_own_bits_in_the_cache() {
        // Room for more opt-in apps: all 16 switch bits survive, and don't touch the answer.
        let all = Switches::from_bits(u16::MAX);
        assert_eq!(all.bits(), u16::MAX);
        let cache = ExeCache::remember(u32::MAX, all, Some(FileManager::QuickLookApps));
        assert_eq!(ExeCache::from_bits(cache.bits()).recall(u32::MAX, all), Some(Some(FileManager::QuickLookApps)));
        assert_eq!(cache.recall(u32::MAX, Switches::from_bits(u16::MAX >> 1)), None, "the 16th switch counts");
    }
}

#[test]
fn explorers_xaml_list_is_an_items_view_but_a_bare_xaml_box_is_not() {
    use qlite::file_managers::XAML_ITEMS_VIEW;
    assert_eq!(focus_on(FileManager::Explorer, XAML_ITEMS_VIEW, || false), FocusOn::XamlItems);
    // The address and search boxes: a XAML input window outside the shell view.
    assert_eq!(focus_on(FileManager::Explorer, "InputSiteWindowClass", || false), FocusOn::Other);
}
