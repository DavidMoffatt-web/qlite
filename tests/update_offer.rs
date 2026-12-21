//! Who updates a copy of qlite and what it offers, over every combination of facts, and what
//! an administrator's run says when it ends.

use qlite::update::admin_words::{Place, Run};
use qlite::update::offer::{Copy, Rights, Updater, MANAGED, STORE};
use qlite::update::{run::Outcome, Version};

const RIGHTS: [Rights; 3] = [Rights::Everyday, Rights::CanElevate, Rights::Elevated];

fn copies() -> Vec<Copy> {
    let mut all = Vec::new();
    for store in [false, true] {
        for shared in [false, true] {
            for rights in RIGHTS {
                for checks_off in [false, true] {
                    all.push(Copy { store, shared, rights, checks_off });
                }
            }
        }
    }
    all
}

#[test]
fn a_store_copy_is_only_ever_the_stores_to_update() {
    for c in copies().into_iter().filter(|c| c.store) {
        let offer = c.offer();
        assert_eq!((offer.updater, offer.checks), (Updater::Store, false), "{c:?}");
        assert_eq!(offer.standing(), Some(STORE), "also with checks turned off: {c:?}");
        assert!(!offer.update_now(true, false), "{c:?}");
        assert!(!c.starts_admin_window(), "that window's Update would refuse: {c:?}");
    }
}

#[test]
fn a_shared_copy_is_an_administrators_to_update() {
    let shared = |rights| Copy { store: false, shared: true, rights, checks_off: false };
    assert_eq!(shared(Rights::Everyday).offer().updater, Updater::AnAdministrator);
    assert_eq!(shared(Rights::CanElevate).offer().updater, Updater::ThisAdministrator);
    assert_eq!(shared(Rights::Elevated).offer().updater, Updater::User, "elevated, the folder can be changed");
    for rights in [Rights::Everyday, Rights::CanElevate] {
        assert!(!shared(rights).offer().update_now(true, false), "Update now would be refused");
    }
}

#[test]
fn a_users_own_copy_offers_update_now_once_there_is_something_newer() {
    for rights in RIGHTS {
        let offer = Copy { store: false, shared: false, rights, checks_off: false }.offer();
        assert_eq!((offer.updater, offer.checks, offer.standing()), (Updater::User, true, None));
        assert!(offer.update_now(true, false));
        assert!(!offer.update_now(false, false), "nothing newer");
        assert!(!offer.update_now(true, true), "refused here before");
    }
}

#[test]
fn checks_turned_off_offer_no_update_now_but_leave_the_administrators_window() {
    for c in copies().into_iter().filter(|c| c.checks_off && !c.store) {
        let offer = c.offer();
        assert_eq!((offer.checks, offer.standing()), (false, Some(MANAGED)), "{c:?}");
        assert!(!offer.update_now(true, false), "{c:?}");
        assert_eq!(offer.updater, Copy { checks_off: false, ..c }.offer().updater, "{c:?}");
    }
}

#[test]
fn only_an_elevated_start_of_a_shared_copy_opens_the_administrators_window() {
    for c in copies() {
        assert_eq!(c.starts_admin_window(), !c.store && c.shared && c.rights == Rights::Elevated, "{c:?}");
    }
}

fn run(place: Place, test: bool, rollback: bool) -> Run<'static> {
    Run { place, test, rollback, dir: r"C:\qlite", installed: Some(Version(0, 3, 1, None)) }
}

#[test]
fn an_install_names_the_way_back_for_where_it_is_read() {
    let done = Outcome::Installed { to: Version(0, 4, 0, None), left_alone: vec!["LICENSE.txt was left alone".into()] };
    let way = |place, test| run(place, test, false).lines(&done);
    let window = way(Place::Window, false);
    assert_eq!(
        window,
        [
            r"Done. qlite 0.4.0 is in C:\qlite.",
            "Note: LICENSE.txt was left alone.",
            "The previous version is kept as qlite.exe.old and pdfium.dll.old; Roll back goes back to it.",
            "Running copies move over by themselves once their previews are closed.",
        ]
    );
    assert!(way(Place::Console, false)[2].ends_with("; --admin-update --rollback goes back to it."));
    assert!(way(Place::Window, true)[2].ends_with("; Roll back test copy goes back to it."));
    assert!(way(Place::Console, true)[2].ends_with("; --admin-update --test-copy --rollback goes back to it."));
}

#[test]
fn an_older_release_is_compared_with_the_copy_that_was_to_be_updated() {
    let older = Outcome::Older(Version(0, 3, 0, None));
    assert_eq!(
        run(Place::Window, false, false).lines(&older),
        [
            "Not installed: the latest release on GitHub, qlite 0.3.0, is older than the 0.3.1 installed here.",
            "To go back on purpose, use Roll back or Install from zip with that release.",
        ]
    );
    assert_eq!(
        run(Place::Console, false, false).lines(&older)[1],
        "To go back on purpose, use --admin-update --rollback or --admin-update <zip of that release>."
    );
    assert_eq!(run(Place::Window, true, false).lines(&older)[1], "To go back on purpose, use Roll back test copy.");
}

#[test]
fn a_run_that_changed_nothing_says_why() {
    let no = Outcome::NotWritable { to: None };
    assert_eq!(
        run(Place::Window, false, false).lines(&no),
        [r"Can't write to C:\qlite. Close this window and open it again with Run as administrator."]
    );
    assert_eq!(run(Place::Console, false, true).lines(&no), [r"Can't write to C:\qlite. Run this from an administrator command prompt."]);
    let failed = Outcome::Failed { to: None, why: "disk full".into() };
    assert_eq!(run(Place::Console, false, false).lines(&failed), ["Not installed: disk full"]);
    assert_eq!(run(Place::Console, false, true).lines(&failed), ["Not rolled back: disk full"]);
    assert_eq!(run(Place::Console, false, true).lines(&Outcome::NoPrevious("no qlite.exe.old".into())), ["Nothing to roll back to: no qlite.exe.old."]);
}
