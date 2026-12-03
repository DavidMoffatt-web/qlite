//! The one way a Viewer writes the settings file.

use std::path::Path;

use qlite::handover::{save_message, SAVE_SETTING};
use qlite::settings::{self, Change};

/// Makes `change` in the settings file. The Helper writes it when one is running: a
/// sandboxed Viewer can't, and one writer keeps saves in order and off this window's thread.
/// With no Helper (or one that didn't take it), an unsandboxed Viewer writes the file itself.
pub fn save(change: Change) {
    if let (Some(helper), Some(data)) = (super::instance::helper_window(), save_message(&change)) {
        if super::instance::send(helper, SAVE_SETTING, Some(Path::new(&data))) {
            return;
        }
    }
    if super::sandbox::active() {
        return;
    }
    if let Some(path) = settings::default_path() {
        let _ = settings::save(&path, &change);
    }
}
