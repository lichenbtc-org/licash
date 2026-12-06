//! Watching with the window closed: what closing the window does, and what
//! the person chose of it. The host's rounds never depend on the window (they
//! run on threads of their own), so watching with it closed is only the app
//! staying alive: closing hides the window to the tray icon, which is always
//! there to open it again or to quit.
//!
//! Chosen in Settings, kept in `background.json` beside the wallet:
//! "Keep watching when closed" (on if never chosen), and whether the notice of
//! the first hiding was shown. Starting at login is the system's own entry
//! (the autostart plugin), not kept here.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

/// The argument a launch at login carries: start in the tray, window hidden.
pub const HIDDEN_ARG: &str = "--hidden";

/// What closing the window comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    /// The window hides; the app goes on from the tray icon.
    Hide,
    /// Held back, and the view asks first: a forced close is under way.
    Ask,
    /// The window closes and the app quits.
    Quit,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    keep_watching: bool,
    notice_shown: bool,
}

impl Default for Saved {
    /// Absent, as in the directory of an earlier version: watching on, and
    /// the notice not yet shown.
    fn default() -> Self {
        Self {
            keep_watching: true,
            notice_shown: false,
        }
    }
}

/// What the person chose, kept in `background.json`.
pub struct Prefs {
    path: PathBuf,
    saved: Saved,
}

impl Prefs {
    /// The choices kept in `dir`: the defaults if there are none or they cannot be read.
    pub fn in_dir(dir: &Path) -> Self {
        let path = dir.join("background.json");
        let saved = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self { path, saved }
    }

    fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(&self.saved).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, text).map_err(|e| e.to_string())
    }
}

/// Whether the app can go on with its window hidden, and what is chosen.
pub struct Background {
    prefs: Mutex<Prefs>,
    /// Whether the tray icon was made: without it a hidden window cannot be got back.
    tray: bool,
}

impl Background {
    pub fn new(prefs: Prefs, tray: bool) -> Self {
        Self {
            prefs: Mutex::new(prefs),
            tray,
        }
    }

    fn prefs(&self) -> std::sync::MutexGuard<'_, Prefs> {
        self.prefs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the tray icon exists.
    pub fn tray(&self) -> bool {
        self.tray
    }

    /// Whether "Keep watching when closed" is on.
    pub fn keep_watching(&self) -> bool {
        self.prefs().saved.keep_watching
    }

    /// Whether the app watches with its window closed: chosen, and there is a tray to get back by.
    pub fn watches_closed(&self) -> bool {
        self.tray && self.keep_watching()
    }

    pub fn set_keep_watching(&self, on: bool) -> Result<(), String> {
        let mut prefs = self.prefs();
        prefs.saved.keep_watching = on;
        prefs.save()
    }

    /// What closing the window comes to, given `held` (a forced close needs the app running, so
    /// the view asks first), the choice and the tray: hidden only where it can be got back.
    pub fn close(&self, held: bool) -> Close {
        close_action(held, self.keep_watching(), self.tray)
    }

    /// Whether the first hiding is now: true once, ever, and remembered before it is told. If
    /// it cannot be written down, once a launch.
    pub fn take_notice(&self) -> bool {
        let mut prefs = self.prefs();
        if prefs.saved.notice_shown {
            return false;
        }
        prefs.saved.notice_shown = true;
        if let Err(e) = prefs.save() {
            eprintln!("the first hiding was not written down: {e}");
        }
        true
    }
}

/// What closing the window comes to: hidden if watching is chosen and the tray exists (a window
/// hidden with no icon would be lost, so with none closing quits, as with watching off), else
/// asked about first if a forced close needs the app, else the app quits.
pub fn close_action(held: bool, keep_watching: bool, tray: bool) -> Close {
    if keep_watching && tray {
        Close::Hide
    } else if held {
        Close::Ask
    } else {
        Close::Quit
    }
}

/// Whether a launch with `args` starts in the tray, window hidden: asked to (at login), and the
/// tray exists to get the window back from.
pub fn starts_hidden(args: impl IntoIterator<Item = String>, tray: bool) -> bool {
    tray && args.into_iter().any(|arg| arg == HIDDEN_ARG)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("licash-bg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn closing_hides_only_where_the_window_can_be_got_back() {
        // Watching on, a tray: hidden, even while a forced close runs (the app goes on).
        assert_eq!(close_action(false, true, true), Close::Hide);
        assert_eq!(close_action(true, true, true), Close::Hide);
        // No tray (Linux without the library): never hidden, so never lost.
        assert_eq!(close_action(false, true, false), Close::Quit);
        assert_eq!(close_action(true, true, false), Close::Ask);
        // Watching off: quits, asking first while a forced close needs the app.
        assert_eq!(close_action(false, false, true), Close::Quit);
        assert_eq!(close_action(true, false, true), Close::Ask);
        assert_eq!(close_action(false, false, false), Close::Quit);
        assert_eq!(close_action(true, false, false), Close::Ask);
    }

    #[test]
    fn a_launch_at_login_starts_hidden_only_with_a_tray() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(starts_hidden(args(&["licash-desktop", "--hidden"]), true));
        assert!(!starts_hidden(args(&["licash-desktop", "--hidden"]), false));
        assert!(!starts_hidden(args(&["licash-desktop"]), true));
        assert!(!starts_hidden(
            args(&["licash-desktop", "bitcoin:bc1q"]),
            true
        ));
        assert!(!starts_hidden(
            args(&["licash-desktop", "--hidden-ish"]),
            true
        ));
    }

    #[test]
    fn watching_is_on_if_never_chosen_and_the_choice_is_kept() {
        let dir = dir("choice");
        let background = Background::new(Prefs::in_dir(&dir), true);
        assert!(background.keep_watching() && background.watches_closed());
        background.set_keep_watching(false).unwrap();
        assert!(!background.keep_watching() && !background.watches_closed());
        // Read again, as the next launch does.
        assert!(!Background::new(Prefs::in_dir(&dir), true).keep_watching());
        background.set_keep_watching(true).unwrap();
        assert!(Background::new(Prefs::in_dir(&dir), true).keep_watching());
    }

    #[test]
    fn watching_closed_needs_the_tray() {
        let dir = dir("tray");
        let background = Background::new(Prefs::in_dir(&dir), false);
        assert!(background.keep_watching() && !background.watches_closed());
        assert_eq!(background.close(false), Close::Quit);
    }

    #[test]
    fn a_file_unreadable_or_of_an_earlier_version_is_the_defaults() {
        let dir = dir("unreadable");
        std::fs::write(dir.join("background.json"), "not json").unwrap();
        assert!(Prefs::in_dir(&dir).saved.keep_watching);
        std::fs::write(dir.join("background.json"), "{}").unwrap();
        let prefs = Prefs::in_dir(&dir);
        assert!(prefs.saved.keep_watching && !prefs.saved.notice_shown);
    }

    #[test]
    fn the_first_hiding_is_told_once_ever() {
        let dir = dir("notice");
        let background = Background::new(Prefs::in_dir(&dir), true);
        assert!(background.take_notice());
        assert!(!background.take_notice());
        // Not again after a restart.
        let again = Background::new(Prefs::in_dir(&dir), true);
        assert!(!again.take_notice());
        // Nor when the choice is changed after.
        again.set_keep_watching(false).unwrap();
        assert!(!Background::new(Prefs::in_dir(&dir), true).take_notice());
    }

    #[test]
    fn the_notice_is_told_once_a_launch_if_it_cannot_be_written_down() {
        let dir = dir("unwritable");
        let background = Background::new(Prefs::in_dir(&dir.join("missing")), true);
        assert!(background.take_notice());
        assert!(!background.take_notice());
    }
}
