//! The administrator's settings file as the administrator's settings window reads and writes it.

mod support;

use qlite::settings::{merge_admin, save_admin_edits, AdminFile, Edit, Settings, ADMIN_FILE_HEADER};
use support::TempDir;

const FILE: &str = "# shared host\n[updates]\ncheck = false   # no network\n\n[types]\nvideo = false\nnot_a_type = true\n\n[admin]\nlock = [\"apps\"]\n";

#[test]
fn reads_only_the_keys_the_file_sets() {
    let a = AdminFile::read(FILE);
    assert_eq!(a.set, vec![("updates", "check"), ("types", "video")]);
    assert_eq!(a.locks, vec!["apps"]);
    assert!(!a.settings.update_check);
    assert!(!a.settings.types.is_on("video"));
    // Everything else is qlite's default.
    assert_eq!(a.settings.sandbox, Settings::default().sandbox);
}

#[test]
fn an_empty_file_sets_nothing() {
    let a = AdminFile::read("");
    assert!(a.set.is_empty() && a.locks.is_empty());
    assert_eq!(a.settings, Settings::default());
}

#[test]
fn nothing_changed_means_no_edits() {
    let a = AdminFile::read(FILE);
    assert!(a.clone().edits_from(&a).is_empty());
}

#[test]
fn setting_changing_and_freeing_keys() {
    let before = AdminFile::read(FILE);
    let mut after = before.clone();
    // Sandbox on for everyone (was users' choice).
    after.settings.sandbox = true;
    after.set.push(("security", "sandbox"));
    // Video back to users' choice.
    after.set.retain(|k| *k != ("types", "video"));
    // Update check now on for everyone.
    after.settings.update_check = true;
    let edits = after.edits_from(&before);
    assert!(edits.contains(&Edit::Set { section: "updates", key: "check", value: "true".into() }));
    assert!(edits.contains(&Edit::Set { section: "security", key: "sandbox", value: "true".into() }));
    assert!(edits.contains(&Edit::Remove { section: "types", key: "video" }));
    assert_eq!(edits.len(), 3);

    let text = qlite::settings::apply_edits(FILE, &edits);
    // Comments and unknown keys stay; the freed key is gone.
    assert!(text.contains("# shared host"));
    assert!(text.contains("check = true   # no network"));
    assert!(text.contains("not_a_type = true"));
    assert!(!text.contains("video"));
    // And it reads back as the window left it.
    let again = AdminFile::read(&text);
    assert_eq!(again.set.len(), 2);
    assert!(again.sets("security", "sandbox") && again.sets("updates", "check"));
}

#[test]
fn locks_are_written_in_section_order_and_removed_when_empty() {
    let before = AdminFile::read(FILE);
    let mut after = before.clone();
    after.locks = vec!["apps", "types"];
    let edits = after.edits_from(&before);
    assert_eq!(edits, vec![Edit::Set { section: "admin", key: "lock", value: "[\"types\", \"apps\"]".into() }]);
    let text = qlite::settings::apply_edits(FILE, &edits);
    assert_eq!(AdminFile::read(&text).locks, vec!["types", "apps"]);

    after.locks.clear();
    let edits = after.edits_from(&before);
    assert_eq!(edits, vec![Edit::Remove { section: "admin", key: "lock" }]);
    assert!(AdminFile::read(&qlite::settings::apply_edits(FILE, &edits)).locks.is_empty());
}

#[test]
fn a_new_file_starts_from_the_header_not_the_users_defaults() {
    let dir = TempDir::new("admin_file_new");
    let path = dir.path().join("settings.toml");
    let before = AdminFile::read("");
    let mut after = before.clone();
    after.settings.autoplay = false;
    after.set.push(("media", "autoplay"));
    save_admin_edits(&path, &after.edits_from(&before)).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(ADMIN_FILE_HEADER));
    // Only the one key: everything else stays each user's choice.
    let mut s = Settings::default();
    assert_eq!(merge_admin(&mut s, &text), vec![("media", "autoplay")]);
    assert!(!s.autoplay);
}

#[test]
fn merge_admin_still_fills_locked_sections_and_reports_set_keys() {
    let mut s = Settings::default();
    s.types.set("pdf", false);
    let locked = merge_admin(&mut s, "[admin]\nlock = [\"types\"]\n[types]\nvideo = false\n[security]\nsandbox = true\n");
    // The user's pdf=false is gone: locked sections take the default.
    assert!(s.types.is_on("pdf"));
    assert!(!s.types.is_on("video"));
    assert!(locked.contains(&("types", "pdf")) && locked.contains(&("security", "sandbox")));
}

#[test]
fn test_copy_folders() {
    use qlite::test_copy::{is_test, main_of, move_to, test_of};
    use std::path::{Path, PathBuf};
    let main = PathBuf::from("Program Files").join("qlite");
    let test = PathBuf::from("Program Files").join("qlite-test");
    let both = |_: &Path| true;
    let none = |_: &Path| false;
    let main_only = |d: &Path| d.ends_with("qlite");
    assert!(!is_test(&main, both) && is_test(&test, both));
    assert_eq!(test_of(&main, both), test);
    assert_eq!(test_of(&test, both), test);
    assert_eq!(main_of(&test, both), main);
    assert_eq!(main_of(&main, both), main);
    // A folder that only ends in -test, with no main copy beside it, is a main copy itself.
    let lone = PathBuf::from("dist").join("admin-panel-test");
    assert!(!is_test(&lone, main_only));
    assert_eq!(main_of(&lone, main_only), lone);
    assert_eq!(test_of(&lone, main_only), PathBuf::from("dist").join("admin-panel-test-test"));
    // A listed user on the main copy moves to the test copy, if it is there.
    assert_eq!(move_to(&main, true, both), Some(test.clone()));
    assert_eq!(move_to(&main, true, none), None);
    // An unlisted user on the test copy goes back; everyone else stays.
    assert_eq!(move_to(&test, false, both), Some(main.clone()));
    assert_eq!(move_to(&test, true, both), None);
    assert_eq!(move_to(&main, false, both), None);
}

#[test]
fn test_users_and_channel() {
    use qlite::test_copy::{channel, listed, parse_names, users, users_value};
    use qlite::update::Channel;
    let admin = "[admin]\nlock = [\"apps\"]\ntest_users = [\"alice\", \"CONTOSO\\\\bob\"]\ntest_channel = \"test\"\n";
    let list = users(admin);
    assert_eq!(list, vec!["alice".to_string(), "CONTOSO\\bob".to_string()]);
    assert!(listed(&list, "ANY", "Alice"));
    assert!(listed(&list, "contoso", "BOB"));
    assert!(!listed(&list, "OTHER", "bob"));
    assert_eq!(channel(admin), Channel::Test);
    assert_eq!(channel("[admin]\ntest_channel = \"stable\"\n"), Channel::Beta);
    assert_eq!(channel(""), Channel::Beta);
    // The lock list still reads alongside.
    assert_eq!(qlite::settings::admin_locks(admin), vec!["apps"]);
    // Written and read back the same.
    let names = parse_names("alice, CONTOSO\\bob;\n alice ,,");
    assert_eq!(names, list);
    let text = qlite::settings::apply_edits("", &[Edit::Set { section: "admin", key: "test_users", value: users_value(&names) }]);
    assert_eq!(users(&text), list);
}
