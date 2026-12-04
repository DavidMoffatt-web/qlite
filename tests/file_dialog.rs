//! Space in a standard Open or Save dialog previews the selected file, as in Explorer.

mod support;

use qlite::file_managers::{by_class, Switches};
use qlite::helper::{hook_wants, Focus, Key, Modifiers};

const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };

/// Every common file dialog, old or new style, is a `#32770` top-level window.
fn in_dialog(focused: &'static str) -> Focus {
    Focus::inside(by_class("#32770", Switches::default()), focused, || false)
}

#[test]
fn space_and_escape_in_the_dialogs_file_list_reach_the_helper() {
    // DirectUIHWND: the Vista+ dialog's items view; SysListView32: the legacy dialog's list.
    for f in [in_dialog("DirectUIHWND"), in_dialog("SysListView32")] {
        assert!(hook_wants(Key::Space, NONE, f), "{f:?}");
        assert!(hook_wants(Key::Escape, NONE, f), "{f:?}");
    }
}

#[test]
fn typing_a_file_name_with_a_space_in_the_dialog_is_left_alone() {
    // File name box (an Edit, inside a ComboBox on older dialogs), file type list, folder tree.
    for f in [in_dialog("Edit"), in_dialog("ComboBox"), in_dialog("SysTreeView32"), in_dialog("Button")] {
        assert!(!hook_wants(Key::Space, NONE, f), "{f:?}");
    }
}

#[test]
fn any_modifier_in_the_dialogs_list_keeps_its_normal_behaviour() {
    let mods = [
        Modifiers { ctrl: true, ..NONE },
        Modifiers { shift: true, ..NONE },
        Modifiers { alt: true, ..NONE },
        Modifiers { win: true, ..NONE },
    ];
    for m in mods {
        assert!(!hook_wants(Key::Space, m, in_dialog("DirectUIHWND")), "{m:?}");
    }
}

mod selected_item {
    //! A dialog lives in another process, so the Helper reads what it shows (the address
    //! bar's text and the selected item's name) and turns that into a path.

    use super::support::TempDir;
    use qlite::file_dialog::{address, folder_from_address, item_in, item_in_any, Address};
    use std::path::PathBuf;

    #[test]
    fn the_folder_comes_from_the_address_bar_whatever_the_ui_language() {
        assert_eq!(folder_from_address("Address: C:\\Users\\u\\Documents"), Some(PathBuf::from("C:\\Users\\u\\Documents")));
        assert_eq!(folder_from_address("Adresse: D:\\Daten"), Some(PathBuf::from("D:\\Daten")));
        assert_eq!(folder_from_address("Address: \\\\server\\share\\x"), Some(PathBuf::from("\\\\server\\share\\x")));
        assert_eq!(folder_from_address("Address: C:\\"), Some(PathBuf::from("C:\\")));
    }

    #[test]
    fn a_virtual_folder_in_the_address_bar_has_no_path() {
        assert_eq!(folder_from_address("Address: Libraries\\Documents"), None);
        assert_eq!(folder_from_address("Address: This PC"), None);
        assert_eq!(folder_from_address(""), None);
    }

    #[test]
    fn a_known_folder_or_library_in_the_address_bar_is_kept_by_name() {
        // As a Windows 11 dialog shows them (probed on David's PC, 2026-11-30).
        let named = |n: &str| Some(Address::Named(n.to_string()));
        assert_eq!(address("Address: Downloads"), named("Downloads"));
        assert_eq!(address("Address: Desktop"), named("Desktop"));
        assert_eq!(address("Address: Libraries\\Documents"), named("Documents"));
        assert_eq!(address("Address: Name - Personal"), named("Name - Personal"));
        assert_eq!(address("Adresse: Bibliotheken\\Dokumente"), named("Dokumente"));
        assert_eq!(address("Address: C:\\Windows"), Some(Address::Path(PathBuf::from("C:\\Windows"))));
        assert_eq!(address("Address: "), None);
        assert_eq!(address(""), None);
    }

    #[test]
    fn a_library_finds_the_item_in_whichever_of_its_folders_holds_it() {
        let a = TempDir::new("dialog-lib-a");
        let b = TempDir::new("dialog-lib-b");
        std::fs::write(b.join("plan.docx"), b"x").unwrap();
        let folders = [a.path().to_path_buf(), b.path().to_path_buf()];
        assert_eq!(item_in_any(&folders, "plan"), Some(b.join("plan.docx")));
        assert_eq!(item_in_any(&folders, "missing"), None);
        assert_eq!(item_in_any(&[], "plan"), None);
    }

    #[test]
    fn the_selected_name_is_found_in_the_folder() {
        let dir = TempDir::new("dialog-exact");
        std::fs::write(dir.join("my report.pdf"), b"x").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        assert_eq!(item_in(dir.path(), "my report.pdf"), Some(dir.join("my report.pdf")));
        assert_eq!(item_in(dir.path(), "sub"), Some(dir.join("sub")));
    }

    #[test]
    fn a_name_shown_without_its_extension_finds_the_file() {
        // "Hide extensions for known file types" is on by default.
        let dir = TempDir::new("dialog-hidden-ext");
        std::fs::write(dir.join("budget.xlsx"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(item_in(dir.path(), "budget"), Some(dir.join("budget.xlsx")));
    }

    #[test]
    fn a_name_that_matches_several_files_or_none_finds_nothing() {
        let dir = TempDir::new("dialog-ambiguous");
        std::fs::write(dir.join("budget.xlsx"), b"x").unwrap();
        std::fs::write(dir.join("budget.pdf"), b"x").unwrap();
        assert_eq!(item_in(dir.path(), "budget"), None);
        assert_eq!(item_in(dir.path(), "missing"), None);
        assert_eq!(item_in(dir.path(), ""), None);
    }
}
