//! Who updates a copy of qlite, and so what it offers: decided once, from facts Windows gives
//! (`win::update::this_copy`), for the settings window's About tab, a plain start as
//! administrator and the administrator's own update.

use crate::phrase;

/// What this process may do to its copy's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rights {
    /// Not an administrator.
    Everyday,
    /// An administrator whose rights wait for a yes to Windows' prompt.
    CanElevate,
    /// Running as administrator now.
    Elevated,
}

/// The facts about a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copy {
    /// Installed from the Microsoft Store.
    pub store: bool,
    /// In a folder the user can't change without elevation. False when it can't be told.
    pub shared: bool,
    pub rights: Rights,
    /// The administrator's file turned update checks off.
    pub checks_off: bool,
}

/// Who updates a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Updater {
    /// The Microsoft Store: qlite offers nothing and never goes online.
    Store,
    /// The user, with Update now.
    User,
    /// This user, for everyone, in the administrator's window (asks for elevation).
    ThisAdministrator,
    /// Someone else: the user can't.
    AnAdministrator,
}

/// Said on a Store copy, whatever else is set.
pub const STORE: &str = phrase!("Updates come from the Microsoft Store.");
/// Said where the administrator turned update checks off.
pub const MANAGED: &str = phrase!("Updates are managed by your administrator.");
/// Said in Update now's place to a user who can't update a shared copy.
pub const ASK: &str = phrase!("Your administrator updates this copy of qlite.");

/// What the About tab offers on a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub updater: Updater,
    /// Whether it checks for updates at all.
    pub checks: bool,
}

impl Copy {
    pub fn offer(self) -> Offer {
        let updater = match (self.store, self.shared, self.rights) {
            (true, ..) => Updater::Store,
            // Running as administrator, the folder is this process's to change.
            (_, false, _) | (_, _, Rights::Elevated) => Updater::User,
            (_, true, Rights::CanElevate) => Updater::ThisAdministrator,
            (_, true, Rights::Everyday) => Updater::AnAdministrator,
        };
        Offer { updater, checks: !self.store && !self.checks_off }
    }

    /// Whether a plain start as administrator opens the administrator's window instead of the
    /// tray: on a shared copy, unless the Store updates it, when that window could do nothing.
    pub fn starts_admin_window(self) -> bool {
        self.shared && self.rights == Rights::Elevated && !self.store
    }
}

impl Offer {
    /// The status line that stands whatever a check would find, where there is no check.
    pub fn standing(self) -> Option<&'static str> {
        match self.updater {
            Updater::Store => Some(STORE),
            _ if !self.checks => Some(MANAGED),
            _ => None,
        }
    }

    /// Whether Update now shows. `newer`: a check found a newer version. `refused`: an update
    /// was refused here before.
    pub fn update_now(self, newer: bool, refused: bool) -> bool {
        self.checks && self.updater == Updater::User && newer && !refused
    }
}
