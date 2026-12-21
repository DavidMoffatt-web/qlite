//! Whether a file's permission list lets a Viewer in the AppContainer load it: the check the
//! Helper makes on qlite.exe and pdfium.dll before it starts Viewers there.

use qlite::launch::{packages_may_run, ALL_PACKAGES_SID, READ_EXECUTE};
use qlite::settings::Ace;

const CONTAINER: &str = "S-1-15-2-111-222-333";
const USERS: &str = "S-1-5-32-545";
const ADMINS: &str = "S-1-5-32-544";

fn allow(sid: &str, mask: u32) -> Ace<'_> {
    Ace { allow: true, inherit_only: false, mask, sid }
}

fn check(aces: &[Ace<'_>]) -> bool {
    packages_may_run(Some(aces.iter().copied()), CONTAINER)
}

#[test]
fn program_files_rights_let_packages_run() {
    assert!(check(&[allow(ADMINS, 0x1F01FF), allow(USERS, READ_EXECUTE), allow(ALL_PACKAGES_SID, READ_EXECUTE)]));
}

#[test]
fn a_test_copy_folder_made_without_packages_does_not() {
    // What the test copy got before: SYSTEM, Administrators, Users read. Users doesn't count
    // for a package, so the contained Viewer couldn't load.
    assert!(!check(&[allow("S-1-5-18", 0x1F01FF), allow(ADMINS, 0x1F01FF), allow(USERS, READ_EXECUTE)]));
}

#[test]
fn an_entry_for_the_container_itself_counts() {
    assert!(check(&[allow(CONTAINER, READ_EXECUTE)]));
    assert!(check(&[allow(&CONTAINER.to_lowercase(), READ_EXECUTE)]));
}

#[test]
fn generic_read_and_execute_count() {
    assert!(check(&[allow(ALL_PACKAGES_SID, 0x8000_0000 | 0x2000_0000)]));
    assert!(check(&[allow(ALL_PACKAGES_SID, 0x1000_0000)]));
}

#[test]
fn read_without_execute_is_not_enough() {
    assert!(!check(&[allow(ALL_PACKAGES_SID, 0x0012_0089)]));
}

#[test]
fn an_inherit_only_entry_does_not_apply_to_the_file() {
    assert!(!check(&[Ace { allow: true, inherit_only: true, mask: READ_EXECUTE, sid: ALL_PACKAGES_SID }]));
}

#[test]
fn a_deny_entry_takes_the_right_away() {
    assert!(!check(&[Ace { allow: false, inherit_only: false, mask: 0x20, sid: ALL_PACKAGES_SID }, allow(ALL_PACKAGES_SID, READ_EXECUTE)]));
}

#[test]
fn no_list_at_all_lets_anyone() {
    assert!(packages_may_run(None::<[Ace<'_>; 0]>, CONTAINER));
}
