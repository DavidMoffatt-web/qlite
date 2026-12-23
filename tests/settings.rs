//! The settings file: defaults, parsing, per-value fallback, and the Preview's saved placement.

mod support;

use qlite::documents::{theme::Choice, ViewMode};
use qlite::hotkey::Hotkey;
use qlite::settings::{apply_edits, edits, known_keys, load_or_create, save, save_edits, with_window, Change, Edit, Settings, WindowRect, DEFAULT_FILE};

/// What the settings window used to do in one step: write whatever in `new` differs from
/// what `text` says.
fn rewrite(text: &str, new: &Settings) -> String {
    apply_edits(text, &edits(&Settings::parse(text).settings, new))
}
use support::TempDir;

const LEFT: WindowRect = WindowRect { x: 120, y: -40, width: 900, height: 700 };

#[test]
fn a_saved_window_reads_back_and_the_rest_of_the_file_is_kept() {
    let mine = DEFAULT_FILE.replace("csv = true ", "csv = false").replace("max_cols = 60", "max_cols = 12 # wide");
    let saved = with_window(&mine, LEFT);
    let s = Settings::parse(&saved);
    assert!(s.problems.is_empty(), "{:?}", s.problems);
    assert_eq!(s.settings.window, Some(LEFT));
    assert!(!s.settings.type_enabled("csv"));
    assert!(saved.contains("max_cols = 12 # wide"), "user's own lines and comments survive");

    // Saving again replaces the old placement instead of adding a second one.
    let moved = WindowRect { x: 5, ..LEFT };
    let again = with_window(&saved, moved);
    assert_eq!(Settings::parse(&again).settings.window, Some(moved));
    assert_eq!(again.matches("width =").count(), 1);
}

#[test]
fn a_file_without_a_window_section_gets_one() {
    let saved = with_window("[sheet]\nmax_rows = 10", LEFT);
    let s = Settings::parse(&saved).settings;
    assert_eq!((s.window, s.max_rows), (Some(LEFT), 10));
}

#[test]
fn a_partial_window_means_no_saved_placement() {
    let s = Settings::parse("[window]\nx = 1\ny = 2\nwidth = 300\n").settings;
    assert_eq!(s.window, None);
}

#[test]
fn first_run_creates_the_file_with_defaults_and_comments() {
    let dir = TempDir::new("settings");
    let path = dir.path().join("qlite").join("settings.toml");
    let loaded = load_or_create(&path);
    assert_eq!(loaded.settings, Settings::default());
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(written, DEFAULT_FILE);
    assert!(written.contains("# Set a type to false"));

    // An existing file is read, never overwritten.
    std::fs::write(&path, "[types]\npptx = false\n").unwrap();
    assert!(!load_or_create(&path).settings.type_enabled("pptx"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[types]\npptx = false\n");

    save(&path, &Change::Window(LEFT)).unwrap();
    let s = load_or_create(&path).settings;
    assert_eq!(s.window, Some(LEFT));
    assert!(!s.type_enabled("pptx"));
}

#[test]
fn the_default_file_reads_back_as_the_defaults_with_no_problems() {
    let loaded = Settings::parse(DEFAULT_FILE);
    assert_eq!(loaded.settings, Settings::default());
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let s = loaded.settings;
    assert_eq!((s.max_rows, s.max_cols), (5_000, 60));
    assert_eq!(s.window, None);
    assert!(s.type_enabled("sheet") && s.type_enabled("pdf") && s.type_enabled("other"));
}

#[test]
fn a_typo_in_one_value_falls_back_to_that_default_and_keeps_the_rest() {
    let text = "[types]\nsheet = flase\ncsv = false\n\n[sheet]\nmax_rows = 12O\nmax_cols = 30\n";
    let loaded = Settings::parse(text);
    let s = &loaded.settings;
    assert!(s.type_enabled("sheet"), "bad value falls back to on");
    assert!(!s.type_enabled("csv"));
    assert_eq!(s.max_rows, 5_000);
    assert_eq!(s.max_cols, 30);
    assert_eq!(loaded.problems.len(), 2, "{:?}", loaded.problems);
    assert!(loaded.problems[0].contains("line 2") && loaded.problems[0].contains("sheet"));
    assert!(loaded.problems[1].contains("max_rows"));
}

#[test]
fn a_broken_line_does_not_stop_the_lines_after_it() {
    let text = "[sheet\nmax_rows = 10\n[types]\npdf = \"yes\nimage = false # no images\n[sheet]\nmax_cols = 7\n";
    let loaded = Settings::parse(text);
    assert!(!loaded.settings.type_enabled("image"));
    assert!(loaded.settings.type_enabled("pdf"));
    assert_eq!(loaded.settings.max_cols, 7);
    // `max_rows` sat under the broken header, so it is reported rather than guessed at.
    assert_eq!(loaded.settings.max_rows, 5_000);
    assert_eq!(loaded.problems.len(), 3, "{:?}", loaded.problems);
}

#[test]
fn zero_or_negative_caps_and_unknown_names_are_reported() {
    let loaded = Settings::parse("[sheet]\nmax_rows = 0\nmax_cols = -4\nmax_colz = 9\n[types]\nmp4 = false\n");
    assert_eq!((loaded.settings.max_rows, loaded.settings.max_cols), (5_000, 60));
    assert_eq!(loaded.problems.len(), 4, "{:?}", loaded.problems);
}

#[test]
fn sheet_caps_reach_the_documents_a_viewer_opens() {
    let s = Settings::parse("[sheet]\nmax_rows = 250\nmax_cols = 8\n").settings;
    let ctx = s.open_context(Some("C:\\qlite\\pdfium.dll".into()));
    assert_eq!((ctx.max_rows, ctx.max_cols), (250, 8));
    assert_eq!(ctx.pdfium.as_deref(), Some(std::path::Path::new("C:\\qlite\\pdfium.dll")));
}

#[test]
fn toml_number_underscores_are_accepted() {
    let s = Settings::parse("[sheet]\nmax_rows = 20_000\n").settings;
    assert_eq!(s.max_rows, 20_000);
}

#[test]
fn every_registered_format_can_be_switched_off_in_a_fresh_settings_file() {
    // A new format needs a row in settings::SWITCHES and a line in DEFAULT_FILE.
    for f in qlite::documents::formats() {
        let off = DEFAULT_FILE.replace(&format!("\n{} = true", f.name), &format!("\n{} = false", f.name));
        assert_ne!(off, DEFAULT_FILE, "no `{} = true` line in DEFAULT_FILE", f.name);
        let loaded = Settings::parse(&off);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert!(!loaded.settings.open_context(None).types.is_on(f.name), "{} can't be switched off", f.name);
        if matches!(f.name, "markdown" | "svg") {
            // Off means plain text (Markdown source, SVG's XML), not no preview.
            assert_eq!(loaded.settings.types.shown(f.name), qlite::settings::Shown::Text);
            continue;
        }
        assert!(!loaded.settings.type_enabled(f.name), "{} can't be switched off", f.name);
    }
}

#[test]
fn every_settings_type_switches_a_registered_format() {
    // The reverse of the test above: a format renamed or removed from the registry must not
    // leave a switch in TYPES that quietly does nothing. `other` is the File card; `pdf` is
    // only registered on Windows.
    let names: Vec<&str> = qlite::documents::formats().iter().map(|f| f.name).collect();
    for &t in qlite::settings::TYPES {
        assert!(names.contains(&t) || t == "other" || t == "pdf", "settings type `{t}` matches no registered format");
    }
}

#[test]
fn markdown_off_previews_md_as_text_unless_text_is_off_too() {
    let off = DEFAULT_FILE.replace("\nmarkdown = true", "\nmarkdown = false");
    let s = Settings::parse(&off).settings;
    assert!(s.type_enabled("markdown"));
    assert!(!s.open_context(None).types.is_on("markdown"));
    let both = off.replace("\ntext = true", "\ntext = false");
    assert!(!Settings::parse(&both).settings.type_enabled("markdown"));
    assert!(Settings::parse(DEFAULT_FILE).settings.open_context(None).types.is_on("markdown"));
}

#[test]
fn debug_mode_is_off_by_default_and_can_be_switched_on() {
    assert!(!Settings::parse(DEFAULT_FILE).settings.debug);
    let on = DEFAULT_FILE.replace("enabled = false", "enabled = true");
    let loaded = Settings::parse(&on);
    assert!(loaded.settings.debug);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let bad = Settings::parse("[debug]\nenabled = maybe\n");
    assert!(!bad.settings.debug);
    assert_eq!(bad.problems.len(), 1);
}

#[test]
fn view_choices_default_per_kind_and_save_in_place() {
    use qlite::documents::ViewMode;
    use qlite::settings::with_view;
    let s = Settings::default();
    assert_eq!(
        ["pdf", "pptx", "tiff", "image"].map(|k| s.view_mode(k)),
        [ViewMode::Fill, ViewMode::Fit, ViewMode::Fill, ViewMode::Fit]
    );
    let saved = with_view(DEFAULT_FILE, "tiff", ViewMode::Fit);
    let loaded = Settings::parse(&saved);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.settings.view_mode("tiff"), ViewMode::Fit);
    assert_eq!(loaded.settings.view_mode("pdf"), ViewMode::Fill);
    assert!(saved.contains("tiff = \"fit\"   # multi-page TIFF"), "changed where it stands, comment kept");
    assert_eq!(saved.lines().count(), DEFAULT_FILE.lines().count());

    // An older file without a [view] section gets one.
    let old = "[sheet]\nmax_rows = 10\n";
    let saved = with_view(old, "pdf", ViewMode::Fit);
    let s = Settings::parse(&saved).settings;
    assert_eq!((s.view_mode("pdf"), s.max_rows), (ViewMode::Fit, 10));
}

#[test]
fn a_bad_view_value_falls_back_to_the_default() {
    use qlite::documents::ViewMode;
    let loaded = Settings::parse("[view]\npdf = \"wide\"\nimage = fill\n");
    assert_eq!(loaded.problems.len(), 1, "{:?}", loaded.problems);
    assert_eq!(loaded.settings.view_mode("pdf"), ViewMode::Fill);
    assert_eq!(loaded.settings.view_mode("image"), ViewMode::Fill, "bare word accepted");
}

#[test]
fn a_byte_order_mark_from_an_editor_is_ignored() {
    let loaded = Settings::parse("\u{feff}[sheet]\nmax_rows = 10\n");
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.settings.max_rows, 10);
    let loaded = Settings::parse(&format!("\u{feff}{DEFAULT_FILE}"));
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
}

#[test]
fn the_sandbox_is_on_by_default_and_can_be_switched_off() {
    assert!(Settings::parse(DEFAULT_FILE).settings.sandbox);
    assert!(Settings::parse("").settings.sandbox);
    let off = Settings::parse(&DEFAULT_FILE.replace("sandbox = true", "sandbox = false"));
    assert!(!off.settings.sandbox);
    assert!(off.problems.is_empty(), "{:?}", off.problems);
    let bad = Settings::parse("[security]\nsandbox = no\n");
    assert!(bad.settings.sandbox);
    assert_eq!(bad.problems.len(), 1);
}

#[test]
fn no_server_is_trusted_until_listed_and_an_admin_list_is_locked() {
    assert!(Settings::parse(DEFAULT_FILE).settings.trusted_servers.is_empty());
    let listed = Settings::parse(&DEFAULT_FILE.replace("trusted_servers = []", r#"trusted_servers = ["fs01", "Files.corp.local", "FS01"]"#));
    assert!(listed.problems.is_empty(), "{:?}", listed.problems);
    assert_eq!(listed.settings.trusted_servers, vec!["fs01".to_string(), "Files.corp.local".to_string()]);
    assert_eq!(listed.settings.open_context(None).trusted_servers, listed.settings.trusted_servers);
    for bad in ["fs01", "[fs01]", r#"["fs01""#, r#"["a"b"]"#, r#"[""]"#] {
        let read = Settings::parse(&format!("[security]\ntrusted_servers = {bad}\n"));
        assert!(read.settings.trusted_servers.is_empty(), "{bad}");
        assert_eq!(read.problems.len(), 1, "{bad}");
    }
    // The administrator's list replaces the user's, and the user can't change it.
    let mut s = Settings::parse("[security]\ntrusted_servers = [\"mine\"]\n").settings;
    let locked = qlite::settings::merge_admin(&mut s, "[security]\ntrusted_servers = [\"fs01\", \"fs02\"]\n");
    assert_eq!(s.trusted_servers, vec!["fs01".to_string(), "fs02".to_string()]);
    assert!(locked.contains(&("security", "trusted_servers")));
}

#[test]
fn media_autoplays_by_default_and_can_be_switched_off() {
    assert!(Settings::parse(DEFAULT_FILE).settings.autoplay);
    assert!(Settings::parse("").settings.open_context(None).autoplay);
    let off = Settings::parse(&DEFAULT_FILE.replace("autoplay = true", "autoplay = false"));
    assert!(off.problems.is_empty(), "{:?}", off.problems);
    assert!(!off.settings.autoplay);
    assert!(!off.settings.open_context(None).autoplay);
    let bad = Settings::parse("[media]\nautoplay = maybe\n");
    assert!(bad.settings.autoplay);
    assert_eq!(bad.problems.len(), 1);
}

#[test]
fn a_settings_file_beside_the_exe_makes_qlite_portable() {
    use qlite::settings::choose_path;
    let dir = TempDir::new("portable");
    let (exe_dir, appdata) = (dir.path().join("usb"), dir.path().join("appdata"));
    std::fs::create_dir_all(&exe_dir).unwrap();
    let roaming = appdata.join("qlite").join("settings.toml");
    let any = |_: &std::path::Path| true;
    assert_eq!(choose_path(Some(&exe_dir), Some(&appdata), &any), Some(roaming.clone()));
    std::fs::write(exe_dir.join("settings.toml"), "").unwrap();
    assert_eq!(choose_path(Some(&exe_dir), Some(&appdata), &any), Some(exe_dir.join("settings.toml")));
    // One the check refuses (another user's, on a Shared host) is passed over.
    assert_eq!(choose_path(Some(&exe_dir), Some(&appdata), &|_| false), Some(roaming.clone()));
    // A folder of that name is not a settings file.
    let other = dir.path().join("other");
    std::fs::create_dir_all(other.join("settings.toml")).unwrap();
    assert_eq!(choose_path(Some(&other), Some(&appdata), &any), Some(roaming));
}

#[test]
fn the_preview_key_is_space_unless_the_file_names_another() {
    use qlite::helper::Modifiers;
    use qlite::hotkey::{vk, Hotkey};
    assert!(Settings::default().preview_key.is_plain_space());
    let s = Settings::parse("[keys]\npreview = \"Ctrl+Space\"\n");
    assert!(s.problems.is_empty(), "{:?}", s.problems);
    let ctrl = Modifiers { ctrl: true, ..Modifiers::default() };
    assert_eq!(s.settings.preview_key, Hotkey { vk: vk::SPACE, mods: ctrl });

    // A key qlite can't use falls back to Space and says why.
    for bad in ["\"escape\"", "\"ctrl+\"", "\"p\"", "\"ctrl+c\"", "\"delete\"", "\"up\"", "\"a+b\"", "\"ctrl+ctrl+q\"", "\"enter\""] {
        let s = Settings::parse(&format!("[keys]\npreview = {bad}\n"));
        assert!(s.settings.preview_key.is_plain_space(), "{bad}");
        assert_eq!(s.problems.len(), 1, "{bad}: {:?}", s.problems);
    }
}

#[test]
fn file_managers_are_off_unless_asked_for() {
    use qlite::file_managers::FileManager;
    for (key, app) in [("everything", FileManager::Everything), ("filepilot", FileManager::FilePilot), ("onecommander", FileManager::OneCommander)] {
        assert!(!Settings::default().apps.on(app), "{key}");
        let s = Settings::parse(&format!("[apps]\n{key} = true\n"));
        assert!(s.problems.is_empty() && s.settings.apps.on(app), "{key}");
        assert_eq!(s.settings.apps.opt_in_on(), vec![app], "{key} switches on only itself");
        let bad = Settings::parse(&format!("[apps]\n{key} = maybe\n"));
        assert_eq!(bad.problems, vec![format!("line 2: apps.{key} should be true or false, found \"maybe\"; using false")]);
    }
    let all = Settings::parse("[apps]\neverything = true\nfilepilot = true\nonecommander = true\n").settings;
    assert_eq!(all.experimental_apps(), ["Everything", "File Pilot", "One Commander"]);
}

#[test]
fn space_stays_with_qlite_in_copy_path_apps_unless_asked() {
    assert!(!Settings::default().space_to_app);
    let s = Settings::parse("[apps]\nspace_to_app = true\n");
    assert!(s.problems.is_empty() && s.settings.space_to_app);
    assert!(!Settings::parse("[apps]\nspace_to_app = yes please\n").problems.is_empty());
}

#[test]
fn an_experimental_file_manager_turns_on_debug_mode() {
    let s = Settings::default();
    assert!(!s.debug_on() && s.experimental_apps().is_empty());
    let s = Settings::parse("[apps]\neverything = true\nfilepilot = true\nonecommander = true\n").settings;
    assert_eq!(s.experimental_apps(), ["Everything", "File Pilot", "One Commander"]);
    assert!(s.debug_on() && !s.debug, "debug follows the apps without changing [debug]");
}

// The settings window saves the edits between what it loaded and what its controls show:
// only what changed is written, in place.

#[test]
fn the_window_saving_unchanged_settings_leaves_the_file_byte_for_byte() {
    let mine = DEFAULT_FILE.replace("max_cols = 60", "max_cols = 12 # wide") + "x = 5\ny = 6\nwidth = 700\nheight = 500\n";
    let s = Settings::parse(&mine).settings;
    assert_eq!(rewrite(&mine, &s), mine);
}

#[test]
fn the_window_writes_each_changed_value_where_it_stands_and_keeps_comments() {
    let mine = DEFAULT_FILE.replace("max_cols = 60", "max_cols = 12 # wide");
    let mut s = Settings::parse(&mine).settings;
    s.types.set("zip", false);
    s.max_rows = 900;
    s.theme = Choice::Dark;
    s.set_view_mode("pdf", ViewMode::Fit);
    s.debug = true;
    s.sandbox = false;
    s.trusted_servers = vec!["fs01".into(), "files.corp.local".into()];
    s.container = false;
    let out = rewrite(&mine, &s);
    let back = Settings::parse(&out);
    assert!(back.problems.is_empty(), "{:?}", back.problems);
    assert_eq!(back.settings, s);
    assert!(out.contains("max_cols = 12 # wide"), "untouched lines stay as written");
    assert!(out.contains("zip = false   # archives: zip, 7z, rar, tar"), "{out}");
    assert!(out.contains("# Spreadsheets and CSV grids show at most"), "comments stay");
    assert_eq!(out.lines().count(), mine.lines().count(), "values change in place, none are added");
}

#[test]
fn the_window_adds_keys_and_apps_sections_an_older_file_lacks() {
    let old = "[types]\npdf = true\n";
    let mut s = Settings::parse(old).settings;
    s.preview_key = Hotkey::parse("ctrl+space").unwrap();
    s.apps.set(qlite::file_managers::FileManager::FilePilot, true);
    let out = rewrite(old, &s);
    let back = Settings::parse(&out);
    assert!(back.problems.is_empty(), "{:?}", back.problems);
    assert_eq!(back.settings, s);
    assert!(out.contains("[keys]\npreview = \"ctrl+space\""), "{out}");
    assert!(out.contains("filepilot = true"), "{out}");
    assert!(!out.contains("everything"), "only changed apps are written: {out}");
}

#[test]
fn forgetting_the_window_position_drops_only_the_placement_lines() {
    let mine = with_window(DEFAULT_FILE, LEFT);
    let mut s = Settings::parse(&mine).settings;
    assert!(s.window.is_some());
    s.window = None;
    let out = rewrite(&mine, &s);
    assert_eq!(Settings::parse(&out).settings.window, None);
    assert!(out.contains("[window]\n# Where the Preview was last left"), "the section and its comment stay");
}

#[test]
fn the_window_keeps_a_placement_a_preview_saved_while_it_was_open() {
    let dir = TempDir::new("settings_window_placement");
    let path = dir.path().join("settings.toml");
    let opened = load_or_create(&path).settings;
    // A Preview closes while the window is open.
    save(&path, &Change::Window(LEFT)).unwrap();
    // The window's controls start from what it loaded, and the user changes one value.
    let mut shown = opened.clone();
    shown.max_rows = 123;
    save_edits(&path, &edits(&opened, &shown)).unwrap();
    let back = load_or_create(&path).settings;
    assert_eq!(back.window, Some(LEFT));
    assert_eq!(back.max_rows, 123);
}

#[test]
fn the_window_keeps_a_theme_and_fill_fit_chosen_while_it_was_open() {
    let dir = TempDir::new("settings_window_theme");
    let path = dir.path().join("settings.toml");
    let opened = load_or_create(&path).settings;
    save(&path, &Change::Theme(Choice::Dark)).unwrap();
    save(&path, &Change::View("pdf", ViewMode::Fit)).unwrap();
    let mut shown = opened.clone();
    shown.sandbox = false;
    save_edits(&path, &edits(&opened, &shown)).unwrap();
    let back = load_or_create(&path).settings;
    assert_eq!(back.theme, Choice::Dark);
    assert_eq!(back.view_mode("pdf"), ViewMode::Fit);
    assert!(!back.sandbox);
}

#[test]
fn forget_in_the_window_drops_a_placement_even_one_saved_since() {
    let dir = TempDir::new("settings_window_forget");
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, with_window(DEFAULT_FILE, LEFT)).unwrap();
    let opened = load_or_create(&path).settings;
    save(&path, &Change::Window(WindowRect { x: 1, y: 2, width: 300, height: 200 })).unwrap();
    let mut shown = opened.clone();
    shown.window = None;
    assert_eq!(edits(&opened, &shown), vec![Edit::ForgetWindow]);
    save_edits(&path, &edits(&opened, &shown)).unwrap();
    assert_eq!(load_or_create(&path).settings.window, None);
}

#[test]
fn the_window_untouched_writes_nothing() {
    let dir = TempDir::new("settings_window_nothing");
    let path = dir.path().join("settings.toml");
    let opened = load_or_create(&path).settings;
    save(&path, &Change::Theme(Choice::Light)).unwrap();
    let before = std::fs::read_to_string(&path).unwrap();
    assert!(edits(&opened, &opened).is_empty());
    save_edits(&path, &[]).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
}

#[test]
fn every_setting_the_table_knows_is_in_the_default_file() {
    let loaded = Settings::parse(DEFAULT_FILE);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let mut section = "";
    let mut seen = Vec::new();
    for line in DEFAULT_FILE.lines() {
        let line = line.split('#').next().unwrap().trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some((k, _)) = line.split_once('=') {
            seen.push((section.to_string(), k.trim().to_string()));
        }
    }
    let known: Vec<(String, String)> = known_keys().into_iter().map(|(s, k)| (s.to_string(), k.to_string())).collect();
    assert_eq!(seen, known, "DEFAULT_FILE lists every setting once, in table order");
}

#[test]
fn every_setting_round_trips_through_its_edit() {
    let mut s = Settings {
        types: qlite::settings::TypeSet::none(),
        max_rows: 7,
        max_cols: 8,
        theme: Choice::Dark,
        ..Settings::default()
    };
    for (key, mode) in qlite::settings::VIEWS {
        s.set_view_mode(key, if *mode == ViewMode::Fill { ViewMode::Fit } else { ViewMode::Fill });
    }
    for key in qlite::settings::PAGE_WHEELS {
        s.set_wheel_turns_pages(key, true);
    }
    s.autoplay = false;
    s.volume = 35;
    s.program_hash = true;
    s.virustotal = true;
    s.preview_key = Hotkey::parse("alt+q").unwrap();
    for app in qlite::file_managers::ALL {
        s.apps.set(*app, true);
    }
    s.space_to_app = true;
    s.preview_pane = qlite::pane::Types::All;
    for host in qlite::pane::HOSTS {
        let views = s.views.clone();
        *s.pane_mut(host) = qlite::settings::PaneView { views, thumbnails: false };
    }
    s.debug = true;
    s.sandbox = false;
    s.trusted_servers = vec!["fs01".into(), "files.corp.local".into()];
    s.container = false;
    s.container_only = true;
    s.shield = true;
    s.thumbnails = false;
    s.update_check = false;
    s.update_channel = qlite::update::Channel::Test;
    s.window = Some(LEFT);
    let all = edits(&Settings::default(), &s);
    assert_eq!(all.len(), known_keys().len() + 4, "one edit per setting, four for the placement");
    let out = apply_edits(DEFAULT_FILE, &all);
    let back = Settings::parse(&out);
    assert!(back.problems.is_empty(), "{:?}", back.problems);
    assert_eq!(back.settings, s);
    assert_eq!(out.lines().count(), DEFAULT_FILE.lines().count() + 4, "values change in place; only the placement is added");
}

#[test]
fn every_change_saves_through_one_door_and_keeps_the_rest() {
    use qlite::documents::{theme::Choice, ViewMode};
    let dir = TempDir::new("settings-change");
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "# mine\n[types]\npptx = false\n").unwrap();
    for change in [Change::Window(LEFT), Change::View("pdf", ViewMode::Fit), Change::Theme(Choice::Dark)] {
        let before = std::fs::read_to_string(&path).unwrap();
        save(&path, &change).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), change.apply(&before));
    }
    let s = load_or_create(&path).settings;
    assert_eq!(s.window, Some(LEFT));
    assert_eq!(s.view_mode("pdf"), ViewMode::Fit);
    assert_eq!(s.theme, Choice::Dark);
    assert!(!s.type_enabled("pptx"));
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("# mine\n"));
    // The whole file is swapped in at once; nothing is left beside it.
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("settings.toml")]);
}

#[test]
fn a_change_with_no_file_yet_starts_from_the_defaults() {
    let dir = TempDir::new("settings-change-new");
    let path = dir.path().join("settings.toml");
    save(&path, &Change::Window(LEFT)).unwrap();
    let written = std::fs::read_to_string(&path).unwrap();
    assert_eq!(written, with_window(DEFAULT_FILE, LEFT));
}

#[test]
fn the_window_saves_autoplay_and_the_media_types() {
    let old = "[types]\npdf = true\n";
    let mut s = Settings::parse(old).settings;
    s.autoplay = false;
    s.types.set("video", false);
    let out = rewrite(old, &s);
    let back = Settings::parse(&out);
    assert!(back.problems.is_empty(), "{:?}", back.problems);
    assert_eq!(back.settings, s);
    assert!(out.contains("[media]\nautoplay = false"), "{out}");
}

#[test]
fn the_update_check_is_on_unless_the_file_says_false() {
    assert!(Settings::parse(DEFAULT_FILE).settings.update_check);
    assert!(Settings::parse("").settings.update_check);
    let off = DEFAULT_FILE.replace("check = true", "check = false");
    let loaded = Settings::parse(&off);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert!(!loaded.settings.update_check);
    // The settings window writes only this line, in its section.
    let text = rewrite(DEFAULT_FILE, &loaded.settings);
    assert!(text.contains("[updates]") && text.contains("check = false"), "{text}");
    assert_eq!(text.matches("check =").count(), 1);
    assert!(text.contains("# the only time qlite uses the network"), "comments stay");
}

// The administrator's file (%ProgramData%\qlite\settings.toml) over the user's.

fn merged(user: &str, admin: &str) -> (Settings, Vec<(&'static str, &'static str)>) {
    let mut s = Settings::parse(user).settings;
    let locked = qlite::settings::merge_admin(&mut s, admin);
    (s, locked)
}

#[test]
fn the_admin_file_overrides_only_the_keys_it_has() {
    let user = "[types]\npdf = false\ncsv = false\n[sheet]\nmax_rows = 100\nmax_cols = 7\n[updates]\ncheck = true\n[keys]\npreview = \"f3\"\n";
    let admin = "# set by IT\n[updates]\ncheck = false\n[types]\ncsv = true   # keep\n[sheet]\nmax_rows = 2_000\n";
    let (s, locked) = merged(user, admin);
    assert!(!s.update_check, "the admin's value wins");
    assert!(s.type_enabled("csv") && !s.type_enabled("pdf"), "csv is the admin's, pdf stays the user's");
    assert_eq!((s.max_rows, s.max_cols), (2000, 7), "max_cols isn't in the admin file");
    assert_eq!(s.preview_key.name(), "f3", "a section the admin file lacks is the user's");
    assert_eq!(locked, vec![("updates", "check"), ("types", "csv"), ("sheet", "max_rows")]);
    // Merging nothing changes nothing.
    assert_eq!(merged(user, "").0, Settings::parse(user).settings);
    assert!(merged(user, "").1.is_empty());
}

#[test]
fn a_malformed_admin_file_is_ignored_and_a_bad_line_costs_only_itself() {
    let user = "[sheet]\nmax_rows = 100\n[debug]\nenabled = true\n";
    let before = Settings::parse(user).settings;
    for junk in ["", "\u{1}\u{2}binary?", "[[[", "= = =", "max_rows", "[sheet]\nmax_rows = lots\n", "[nonsense]\nx = 1\n", "<html>not toml</html>"] {
        let (s, locked) = merged(user, junk);
        assert_eq!(s, before, "{junk:?}");
        assert!(locked.is_empty(), "{junk:?}");
    }
    let (s, locked) = merged(user, "[sheet]\nmax_rows = lots\nmax_cols = 9\n[debug]\nenabled = false\n");
    assert_eq!((s.max_rows, s.max_cols, s.debug), (100, 9, false));
    assert_eq!(locked, vec![("sheet", "max_cols"), ("debug", "enabled")]);
    // A header that can't be read drops the keys under it, as the user's file does; they don't
    // land in the section before it.
    let (s, locked) = merged(user, "[debug]\nenabled = false\n[sheet\nmax_rows = 5\n");
    assert_eq!((s.max_rows, s.debug), (100, false));
    assert_eq!(locked, vec![("debug", "enabled")]);
    // The Preview's placement is the user's own, whatever the admin file says.
    assert_eq!(merged(user, "[window]\nx = 1\ny = 2\nwidth = 3\nheight = 4\n").0.window, None);
    // A byte order mark (Notepad's "UTF-8 with BOM") doesn't hide the first section.
    assert_eq!(merged(user, "\u{feff}[sheet]\nmax_cols = 11\n").0.max_cols, 11);
}

#[test]
fn load_merges_the_admin_file_text_over_the_users() {
    let dir = TempDir::new("admin");
    let user = dir.join("user.toml");
    std::fs::write(&user, "[sheet]\nmax_rows = 100\nmax_cols = 7\n").unwrap();
    let admin = "[sheet]\nmax_rows = 9\n";
    let loaded = qlite::settings::load(Some(&user), Some(admin));
    assert_eq!((loaded.settings.max_rows, loaded.settings.max_cols), (9, 7));
    assert_eq!(loaded.locked, vec![("sheet", "max_rows")]);
    // The user's file keeps its own value.
    assert!(std::fs::read_to_string(&user).unwrap().contains("max_rows = 100"));
    // No admin file (or one that couldn't be read or trusted): the user's settings as they are.
    let loaded = qlite::settings::load(Some(&user), None);
    assert_eq!(loaded.settings.max_rows, 100);
    assert!(loaded.locked.is_empty());
    // No user file path (no %APPDATA%): the defaults, with the admin's values on top.
    assert_eq!(qlite::settings::load(None, Some(admin)).settings.max_rows, 9);
}

#[test]
fn saving_never_writes_a_locked_key() {
    let user = "[sheet]\nmax_rows = 100\n[updates]\ncheck = true\n";
    let (merged_now, locked) = merged(user, "[updates]\ncheck = false\n[sheet]\nmax_rows = 9\n");
    // The user changes max_cols and (somehow) a locked value too.
    let mut after = merged_now.clone();
    after.max_cols = 12;
    after.max_rows = 50;
    after.update_check = true;
    let kept = qlite::settings::unlocked(edits(&merged_now, &after), &locked);
    assert_eq!(kept, vec![Edit::Set { section: "sheet", key: "max_cols", value: "12".into() }]);
    let text = apply_edits(user, &kept);
    assert!(text.contains("max_rows = 100") && text.contains("check = true"), "the user's own values stay: {text}");
    assert!(text.contains("max_cols = 12"));
}

#[test]
fn the_admin_file_is_honoured_only_when_its_folder_and_it_are_an_administrators() {
    use qlite::settings::{admin_file_trusted, admin_owner_allowed, Seen};
    for sid in [
        "S-1-5-32-544",
        "S-1-5-18",
        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
    ] {
        assert!(admin_owner_allowed(Some(sid)), "{sid}");
    }
    // An ordinary user, Everyone, Users, Authenticated Users, CREATOR OWNER, a look-alike, nothing.
    for sid in ["S-1-5-21-1-2-3-1001", "S-1-1-0", "S-1-5-32-545", "S-1-5-11", "S-1-3-0", "S-1-5-32-5440", "S-1-5-180", "", "x"] {
        assert!(!admin_owner_allowed(Some(sid)), "{sid:?}");
    }
    assert!(!admin_owner_allowed(None));
    let seen = |owner, reparse| Seen { owner, reparse, links: 1 };
    let admin = seen(Some("S-1-5-32-544"), false);
    let user = seen(Some("S-1-5-21-1-2-3-1001"), false);
    assert!(admin_file_trusted(admin, seen(Some("S-1-5-18"), false)));
    assert!(!admin_file_trusted(user, admin), "a folder a user owns");
    assert!(!admin_file_trusted(admin, user), "a file a user owns");
    assert!(!admin_file_trusted(seen(Some("S-1-5-32-544"), true), admin), "a folder that is a link");
    assert!(!admin_file_trusted(admin, seen(Some("S-1-5-32-544"), true)), "a file that is a link");
    assert!(!admin_file_trusted(seen(None, false), admin), "an owner that couldn't be read");
    let hard_linked = Seen { owner: Some("S-1-5-32-544"), reparse: false, links: 2 };
    assert!(!admin_file_trusted(admin, hard_linked), "a second name of a file that lives elsewhere");
}

#[test]
fn a_plain_file_is_neither_a_link_nor_a_second_name() {
    use qlite::settings::Seen;
    let user = Some("S-1-5-21-1-2-3-1001");
    assert!(Seen { owner: user, reparse: false, links: 1 }.plain(), "anyone's own file is plain");
    assert!(Seen { owner: None, reparse: false, links: 0 }.plain(), "a link count a file system doesn't keep");
    assert!(!Seen { owner: user, reparse: true, links: 1 }.plain(), "a link or junction");
    assert!(!Seen { owner: user, reparse: false, links: 2 }.plain(), "a hard link");
}

#[test]
fn admin_lock_takes_whole_sections_from_the_admin_and_the_defaults() {
    let user = "[types]\npdf = false\ncsv = false\n[apps]\neverything = true\nspace_to_app = true\n[sheet]\nmax_rows = 100\n";
    let admin = "[admin]\nlock = [\"types\", \"Apps\", \"window\", \"nonsense\"]   # IT\n[types]\ncsv = false\n";
    let (s, locked) = merged(user, admin);
    let defaults = Settings::default();
    assert!(s.type_enabled("pdf"), "the user's pdf = false gives way to the default");
    assert!(!s.type_enabled("csv"), "the admin's own value still wins");
    assert_eq!((s.apps, s.space_to_app), (defaults.apps, defaults.space_to_app), "[apps] back to the defaults");
    assert_eq!(s.max_rows, 100, "a section that isn't locked stays the user's");
    for t in qlite::settings::TYPES {
        assert!(locked.contains(&("types", *t)), "{t}");
    }
    assert!(locked.contains(&("apps", "space_to_app")) && locked.contains(&("apps", "everything")));
    assert!(!locked.iter().any(|(sec, _)| *sec == "sheet" || *sec == "window"));
    assert_eq!(locked.iter().filter(|k| **k == ("types", "csv")).count(), 1, "listed once");
    // One name without brackets works too; lock outside [admin] means nothing.
    assert_eq!(qlite::settings::admin_locks("[admin]\nlock = \"sheet\"\n"), vec!["sheet"]);
    assert!(qlite::settings::admin_locks("lock = [\"sheet\"]\n[types]\nlock = [\"sheet\"]\n").is_empty());
    // Saving can't write a key of a locked section.
    let mut after = s.clone();
    after.types.set("pdf", false);
    assert!(qlite::settings::unlocked(edits(&s, &after), &locked).is_empty());
}

#[test]
fn every_section_but_window_can_be_locked() {
    let mut sections: Vec<&str> = known_keys().into_iter().map(|(s, _)| s).collect();
    sections.dedup();
    let mut want = qlite::settings::lockable();
    want.sort();
    sections.sort();
    sections.dedup();
    assert_eq!(sections, want);
}

#[test]
fn an_admin_lock_list_can_span_lines_and_unknown_names_are_reported() {
    let admin = "[admin]\nlock = [\n  \"types\",  # file types\n  \"Apps\",\n  \"typs\",\n]\n[sheet]\nmax_rows = 5\n";
    let (sections, unknown) = qlite::settings::admin_lock_names(admin);
    assert_eq!(sections, vec!["types", "apps"]);
    assert_eq!(unknown, vec!["typs".to_string()]);
    // A list never closed stops at the end of the file, keeping what it named.
    assert_eq!(qlite::settings::admin_locks("[admin]\nlock = [\"keys\",\n"), vec!["keys"]);
    let mut s = qlite::settings::Settings::default();
    let locked = qlite::settings::merge_admin(&mut s, admin);
    assert!(locked.contains(&("apps", "everything")) && locked.contains(&("sheet", "max_rows")));
}

#[test]
fn program_hash_and_virustotal_are_off_by_default() {
    let s = Settings::parse(DEFAULT_FILE).settings;
    assert!(!s.program_hash && !s.virustotal);
    let ctx = Settings::parse("").settings.open_context(None);
    assert!(!ctx.program_hash && !ctx.virustotal);
    let on = Settings::parse(&DEFAULT_FILE.replace("hash = false", "hash = true").replace("virustotal = false", "virustotal = true")).settings;
    assert!(on.program_hash && on.virustotal);
}

#[test]
fn the_volume_is_remembered_and_a_bad_one_falls_back_to_full() {
    assert_eq!(Settings::parse(DEFAULT_FILE).settings.volume, 100);
    let quiet = save_volume_text(DEFAULT_FILE, 40);
    let loaded = Settings::parse(&quiet);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.settings.volume, 40);
    assert_eq!(loaded.settings.open_context(None).volume, 40);
    assert_eq!(quiet.lines().count(), DEFAULT_FILE.lines().count(), "changed in place");
    for bad in ["101", "-3", "half", "0.5"] {
        let loaded = Settings::parse(&DEFAULT_FILE.replace("volume = 100", &format!("volume = {bad}")));
        assert_eq!(loaded.settings.volume, 100, "{bad}");
        assert_eq!(loaded.problems.len(), 1, "{bad}: {:?}", loaded.problems);
    }
}

fn save_volume_text(text: &str, v: u8) -> String {
    Change::Volume(v).apply(text)
}

#[test]
fn the_update_channel_is_stable_unless_the_file_names_another() {
    use qlite::update::Channel;
    assert_eq!(Settings::parse(DEFAULT_FILE).settings.update_channel, Channel::Stable);
    let beta = DEFAULT_FILE.replace("channel = \"stable\"", "channel = \"beta\"");
    assert_ne!(beta, DEFAULT_FILE, "no `channel = \"stable\"` line in DEFAULT_FILE");
    let loaded = Settings::parse(&beta);
    assert_eq!(loaded.settings.update_channel, Channel::Beta);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let bad = Settings::parse(&DEFAULT_FILE.replace("channel = \"stable\"", "channel = \"nightly\""));
    assert_eq!(bad.settings.update_channel, Channel::Stable);
    assert!(bad.problems.iter().any(|p| p.contains("channel")), "{:?}", bad.problems);
}

#[test]
fn only_permissions_for_other_users_make_an_admin_item_changeable() {
    use qlite::settings::{others_may_change, Ace};
    let ace = |allow, inherit_only, mask, sid| Ace { allow, inherit_only, mask, sid };
    // Program Files / ProgramData as qlite makes it: Users read and run, admins full.
    let closed = [ace(true, false, 0x1F01FF, "S-1-5-18"), ace(true, false, 0x1F01FF, "S-1-5-32-544"), ace(true, false, 0x1200A9, "S-1-5-32-545")];
    assert!(!others_may_change(Some(closed)));
    // The administrator who made it keeps full control under their own name: still closed.
    let creator = [ace(true, false, 0x1F01FF, "S-1-5-32-544"), ace(true, false, 0x1F01FF, "S-1-5-21-1-2-3-500"), ace(true, false, 0x1200A9, "S-1-5-32-545")];
    assert!(!others_may_change(Some(creator)));
    // Users may write, append, change permissions or take ownership: open.
    for mask in [0x2, 0x4, 0x4_0000, 0x8_0000, 0x1000_0000, 0x4000_0000, 0x1301BF] {
        assert!(others_may_change(Some([ace(true, false, mask, "S-1-5-32-545")])), "{mask:#x}");
    }
    for sid in ["S-1-1-0", "S-1-5-11", "S-1-5-4", "S-1-5-7", "S-1-5-32-546"] {
        assert!(others_may_change(Some([ace(true, false, 0x2, sid)])), "{sid}");
    }
    // Only passed on to new items, or a deny entry: doesn't count.
    assert!(!others_may_change(Some([ace(true, true, 0x1F01FF, "S-1-5-32-545")])));
    assert!(!others_may_change(Some([ace(false, false, 0x1F01FF, "S-1-5-32-545")])));
    // No list at all lets anyone in.
    assert!(others_may_change(None::<[Ace; 0]>));
}

#[test]
fn admin_file_keeps_honoured_text_through_a_failed_read() {
    use qlite::settings::{AdminFileState, Ignored};
    let honoured = AdminFileState::Honoured("[types]\nvideo = false\n".into());
    let hiccup = AdminFileState::Ignored(Ignored::Unreadable("it couldn't be read (sharing violation)".into()));
    assert_eq!(hiccup.clone().after(&honoured), honoured, "a read that failed keeps what was honoured");
    assert_eq!(hiccup.clone().after(&AdminFileState::Missing), hiccup, "nothing honoured: nothing to keep");
    // A refusal by the rules is no hiccup: the file stops counting at once.
    let writable = AdminFileState::Ignored(Ignored::Writable);
    assert_eq!(writable.clone().after(&honoured), writable);
    assert_eq!(AdminFileState::Missing.after(&honoured), AdminFileState::Missing, "a deleted file drops its settings");
    let changed = AdminFileState::Honoured("[types]\nvideo = true\n".into());
    assert_eq!(changed.clone().after(&honoured), changed);
}

#[test]
fn admin_file_says_why_it_is_ignored() {
    use qlite::settings::{AdminFileState, Ignored};
    assert_eq!(AdminFileState::Honoured("x".into()).text(), Some("x"));
    assert_eq!(AdminFileState::Missing.text(), None);
    assert_eq!(AdminFileState::Ignored(Ignored::File).text(), None);
    let status = AdminFileState::Ignored(Ignored::Writable).status();
    assert!(status.contains("IGNORED") && status.contains("other users change it"), "{status}");
    assert!(Ignored::Writable.fix().contains("Modify and Write"));
    assert!(Ignored::Folder.fix().contains("change the owner"));
    assert_eq!(Ignored::Unreadable("it couldn't be read (x)".into()).reason(), "it couldn't be read (x)");
    assert!(AdminFileState::Missing.status().contains("none set"));
    assert!(AdminFileState::Honoured(String::new()).status().contains("in use"));
}

#[test]
fn a_file_beside_a_locked_down_exe_must_be_locked_down_too() {
    use qlite::settings::{beside_exe_usable, BesideExe, NotUsed, Seen};
    const ME: &str = "S-1-5-21-1-2-3-1001";
    const SOMEONE: &str = "S-1-5-21-1-2-3-1002";
    const ADMINS: &str = "S-1-5-32-544";
    let item = |owner: Option<&'static str>, others: Option<bool>, reparse: bool, links: u32| BesideExe {
        seen: Seen { owner, reparse, links },
        others_may_change: others,
    };
    let program_files = Some(item(Some("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"), Some(false), false, 1));
    let my_usb = Some(item(Some(ME), Some(false), false, 1));
    let open_folder = Some(item(Some(ADMINS), Some(true), false, 1));
    // An administrator's or my own file, closed to others: used.
    assert_eq!(beside_exe_usable(item(Some(ADMINS), Some(false), false, 1), program_files, Some(ME)), Ok(()));
    assert_eq!(beside_exe_usable(item(Some(ME), Some(false), false, 1), program_files, Some(ME)), Ok(()));
    assert_eq!(beside_exe_usable(item(Some(ME), Some(false), false, 1), my_usb, Some(ME)), Ok(()));
    // Another user's file, or one others may change, beside an exe they can't change: not used.
    assert_eq!(beside_exe_usable(item(Some(SOMEONE), Some(false), false, 1), program_files, Some(ME)), Err(NotUsed::Others));
    assert_eq!(beside_exe_usable(item(Some(ADMINS), Some(true), false, 1), program_files, Some(ME)), Err(NotUsed::Others));
    assert_eq!(beside_exe_usable(item(None, None, false, 1), program_files, Some(ME)), Err(NotUsed::Others));
    assert_eq!(beside_exe_usable(item(Some(SOMEONE), Some(false), false, 1), my_usb, Some(ME)), Err(NotUsed::Others));
    // Where others may change qlite.exe itself (or it couldn't be seen), refusing gains nothing.
    assert_eq!(beside_exe_usable(item(Some(SOMEONE), Some(true), false, 1), open_folder, Some(ME)), Ok(()));
    assert_eq!(beside_exe_usable(item(Some(SOMEONE), Some(true), false, 1), None, Some(ME)), Ok(()));
    // A link or a second name of a file is never used.
    assert_eq!(beside_exe_usable(item(Some(ME), Some(false), true, 1), my_usb, Some(ME)), Err(NotUsed::Link));
    assert_eq!(beside_exe_usable(item(Some(ME), Some(false), false, 2), open_folder, Some(ME)), Err(NotUsed::Link));
}

#[test]
fn the_wheel_turns_pages_only_where_switched_on() {
    let s = Settings::parse("[wheel_turns_pages]\npptx = true\ntiff = false\nimage = true\n");
    assert!(s.settings.wheel_turns_pages("pptx"));
    assert!(!s.settings.wheel_turns_pages("pdf"), "off by default");
    assert!(!s.settings.wheel_turns_pages("tiff"));
    assert!(!s.settings.wheel_turns_pages("image"), "pictures have no pages");
    let bad = Settings::parse("[wheel_turns_pages]\npdf = yes\n");
    assert!(!bad.settings.wheel_turns_pages("pdf"));
    assert_eq!(bad.problems.len(), 1, "{:?}", bad.problems);
    // Switched on in any order, the settings compare equal.
    let (mut a, mut b) = (Settings::default(), Settings::default());
    a.set_wheel_turns_pages("pdf", true);
    a.set_wheel_turns_pages("tiff", true);
    b.set_wheel_turns_pages("tiff", true);
    b.set_wheel_turns_pages("pdf", true);
    assert_eq!(a, b);
    b.set_wheel_turns_pages("pdf", false);
    b.set_wheel_turns_pages("tiff", false);
    assert_eq!(b, Settings::default());
}
