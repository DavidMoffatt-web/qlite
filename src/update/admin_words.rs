//! What an administrator's update or rollback says once it has ended, from the
//! [`Outcome`]: in a console (`--admin-update`) or in the administrator's window, whose
//! buttons stand in for the command line's flags.

use super::{run::Outcome, Version};

/// Where the words are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Console,
    Window,
}

/// The run that ended.
#[derive(Clone, Copy, Debug)]
pub struct Run<'a> {
    pub place: Place,
    /// It was the test copy's.
    pub test: bool,
    pub rollback: bool,
    /// The copy's folder ("" when there is none).
    pub dir: &'a str,
    /// The version that was installed before the run, if it could be read.
    pub installed: Option<Version>,
}

impl Run<'_> {
    /// The lines for `outcome`, in order.
    pub fn lines(&self, outcome: &Outcome) -> Vec<String> {
        let dir = self.dir;
        let (done, not) = if self.rollback { ("rolled back", "Not rolled back") } else { ("updated", "Not installed") };
        match outcome {
            Outcome::NotQliteCopy => vec![format!("Can't find qlite.exe's folder, or this copy isn't named qlite.exe, so it can't be {done}.")],
            Outcome::NoRelease { why, .. } | Outcome::Failed { why, .. } => vec![format!("{not}: {why}")],
            Outcome::UpToDate(v) => vec![format!("qlite {v} is already installed: nothing to do.")],
            Outcome::Older(v) => {
                let installed = self.installed.map_or_else(|| "?".to_string(), |v| v.to_string());
                vec![
                    format!("Not installed: the latest release on GitHub, qlite {v}, is older than the {installed} installed here."),
                    self.go_back(),
                ]
            }
            Outcome::NotWritable { .. } => vec![format!("Can't write to {dir}. {}", as_admin(self.place))],
            Outcome::Installed { to, left_alone } => {
                let mut lines = vec![format!("Done. qlite {to} is in {dir}.")];
                lines.extend(left_alone.iter().map(|note| format!("Note: {note}.")));
                lines.push(format!("The previous version is kept as qlite.exe.old and pdfium.dll.old; {} goes back to it.", self.roll_back()));
                lines.push(MOVE_OVER.to_string());
                lines
            }
            Outcome::NoPrevious(why) => vec![format!("Nothing to roll back to: {why}.")],
            Outcome::RolledBack => vec![
                "Done. qlite.exe and pdfium.dll are the previous version again.".to_string(),
                format!("What you rolled back from is kept as .old; {} again returns to it.", self.roll_back()),
                MOVE_OVER.to_string(),
            ],
        }
    }

    /// What rolls this copy back.
    fn roll_back(&self) -> &'static str {
        match (self.place, self.test) {
            (Place::Window, false) => "Roll back",
            (Place::Window, true) => "Roll back test copy",
            (Place::Console, false) => "--admin-update --rollback",
            (Place::Console, true) => "--admin-update --test-copy --rollback",
        }
    }

    fn go_back(&self) -> String {
        let zip = match (self.place, self.test) {
            (Place::Window, false) => " or Install from zip with that release",
            // The window installs a zip only over the main copy.
            (Place::Window, true) => "",
            (Place::Console, false) => " or --admin-update <zip of that release>",
            (Place::Console, true) => " or --admin-update --test-copy <zip of that release>",
        };
        format!("To go back on purpose, use {}{zip}.", self.roll_back())
    }
}

const MOVE_OVER: &str = "Running copies move over by themselves once their previews are closed.";

/// How to try again with the rights it needs.
pub fn as_admin(place: Place) -> &'static str {
    match place {
        Place::Window => "Close this window and open it again with Run as administrator.",
        Place::Console => "Run this from an administrator command prompt.",
    }
}
