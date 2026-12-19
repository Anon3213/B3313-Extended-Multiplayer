//! Putting the panel's own preferences into effect and keeping them: the interface's size
//! and colors, the clock, the tables' sorting and the Log's filters, and the file they are
//! saved in.

use super::Panel;
use super::messages::Undo;
use crate::format;
use crate::preferences::{self, Preferences};
use crate::theme::{Mode, Theme, ThemeName};
use crate::widgets::TooltipDuration;
use crate::zoom::Zoom;
use gpui::{Context, Window, px};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

impl Panel {
    /// Everything on the Preferences page back to its default, offering to put it back.
    pub(super) fn reset_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let yours = self.preferences.reset();
        let yours = std::mem::replace(&mut self.preferences, yours);
        self.apply_preferences(window, cx);
        self.save_preferences();
        self.show_undoable(
            "Preferences back to their defaults".to_owned(),
            Undo::RestorePreferences(Box::new(yours)),
        );
        cx.notify();
    }

    /// Puts into effect what the preferences say, after they changed all at once.
    pub(super) fn apply_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_rem_size(px(self.preferences.zoom.rem_size()));
        self.apply_theme(window, cx);
        cx.set_global(TooltipDuration(Duration::from_secs(u64::from(
            self.preferences.tooltip_seconds,
        ))));
        format::set_rate_unit(self.preferences.rate_unit);
        self.hour24 = self.preferences.uses_24_hour();
        self.mask_fields(cx);
        self.load_views();
    }

    /// The tables' sorting and the Log's filters as last kept.
    fn load_views(&mut self) {
        self.player_sort = self.preferences.player_sort;
        self.log_sort = self.preferences.log_sort;
        self.ban_order = self.preferences.ban_order;
        self.log_kinds.clone_from(&self.preferences.log_kinds);
    }

    /// Keeps the tables' sorting and the Log's filters for next time, if the user wants them
    /// kept; called whenever one changes.
    pub(super) fn remember_views(&mut self) {
        if !self.preferences.remember_views {
            return;
        }
        self.preferences.player_sort = self.player_sort;
        self.preferences.log_sort = self.log_sort;
        self.preferences.ban_order = self.ban_order;
        self.preferences.log_kinds.clone_from(&self.log_kinds);
        self.save_preferences();
    }

    /// Whether to keep the tables' sorting and the Log's filters. Turned off, the ones kept go
    /// back to the defaults, so the next run starts afresh.
    pub(super) fn set_remember_views(&mut self, on: bool, cx: &mut Context<Self>) {
        self.preferences.remember_views = on;
        let defaults = Preferences::default();
        if on {
            self.remember_views();
        } else {
            self.preferences.player_sort = defaults.player_sort;
            self.preferences.log_sort = defaults.log_sort;
            self.preferences.ban_order = defaults.ban_order;
            self.preferences.log_kinds = defaults.log_kinds;
        }
        self.save_preferences();
        cx.notify();
    }

    /// Writes times of day on the 24-hour clock or the 12-hour one, and remembers it.
    pub(super) fn set_clock(&mut self, hour24: bool, cx: &mut Context<Self>) {
        self.hour24 = hour24;
        self.preferences.clock_24h = Some(hour24);
        self.save_preferences();
        cx.notify();
    }

    /// Draws everything at `zoom` from now on, and remembers it for the next run.
    pub(super) fn set_zoom(&mut self, zoom: Zoom, window: &mut Window, cx: &mut Context<Self>) {
        if zoom == self.preferences.zoom {
            return;
        }
        self.preferences.zoom = zoom;
        window.set_rem_size(px(zoom.rem_size()));
        self.save_preferences();
        cx.notify();
    }

    /// Colors everything in `theme` from now on, and remembers it for the next run.
    pub(super) fn set_theme(
        &mut self,
        theme: ThemeName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if theme == self.preferences.theme {
            return;
        }
        self.preferences.theme = theme;
        self.apply_theme(window, cx);
        self.save_preferences();
    }

    /// Draws light, dark, or as the system is set, from now on, and remembers it.
    pub(super) fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if mode == self.preferences.mode {
            return;
        }
        self.preferences.mode = mode;
        self.apply_theme(window, cx);
        self.save_preferences();
    }

    /// Colors the panel as the preferences and the system's settings now say.
    pub(super) fn apply_theme(&mut self, window: &Window, cx: &mut Context<Self>) {
        let preferences = &self.preferences;
        cx.set_global(Theme::for_user(
            preferences.theme,
            preferences.mode,
            window.appearance(),
            self.high_contrast,
        ));
        cx.notify();
    }

    /// Has the preferences saved once they have gone unchanged for `SAVE_AFTER`: see
    /// `save_preferences_when_quiet`.
    pub(super) fn save_preferences(&mut self) {
        if !self.preferences_file.unread {
            self.preferences_file.changed = Some(Instant::now());
        }
    }

    /// Writes the preferences changed since they were last written, off the panel's thread,
    /// once they have gone unchanged for `SAVE_AFTER`; called as the panel polls.
    pub(super) fn save_preferences_when_quiet(&mut self, cx: &mut Context<Self>) {
        let file = &mut self.preferences_file;
        if file.changed.is_none_or(|at| at.elapsed() < SAVE_AFTER) {
            return;
        }
        file.changed = None;
        let Some(path) = preferences::path() else {
            return;
        };
        let snapshot = file.snapshot(&self.preferences);
        let written = cx
            .background_executor()
            .spawn(async move { snapshot.write(&path) });
        cx.spawn(async move |this, cx| {
            if let Err(message) = written.await {
                let _ = this.update(cx, |this, cx| {
                    this.report_problem(message);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Writes the preferences now if the file is behind them, as the panel closes: a write left
    /// waiting would never be made, and one that failed would leave the change lost.
    pub(super) fn flush_preferences(&mut self) {
        if !self.preferences_file.take_unwritten() {
            return;
        }
        if let Some(path) = preferences::path() {
            let snapshot = self.preferences_file.snapshot(&self.preferences);
            if let Err(message) = snapshot.write(&path) {
                self.report_problem(message);
            }
        }
    }
}

/// How long the preferences must go unchanged before they are written: a column's width held
/// on an arrow key, the interface sized by the wheel, or the sidebar dragged changes them many
/// times a second, and each write is a file replaced and flushed to the disk.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// The preferences' file, and their changes not yet written to it.
#[derive(Debug, Default)]
pub(super) struct PreferencesFile {
    /// Whether the file could not be read as the panel started: it is then never written, as
    /// the usual preferences would replace whatever it has.
    unread: bool,
    /// When the preferences last changed, while that is not yet written.
    changed: Option<Instant>,
    /// Snapshots taken so far, numbering each.
    taken: u64,
    /// The number of the snapshot last written, which is newer than any written before it.
    written: Arc<Mutex<u64>>,
}

impl PreferencesFile {
    pub(super) fn new(unread: bool) -> Self {
        Self {
            unread,
            ..Self::default()
        }
    }

    /// Whether the file is behind the preferences, ending any wait for a timed write. It is
    /// behind while a change waits, and also while the last snapshot taken is not written: a
    /// timed write that failed, or one still under way, which the close must not count on.
    fn take_unwritten(&mut self) -> bool {
        let waiting = self.changed.take().is_some();
        let written = *self.written.lock().unwrap_or_else(PoisonError::into_inner);
        waiting || written < self.taken
    }

    /// `preferences` as they are now, numbered after every snapshot taken before.
    fn snapshot(&mut self, preferences: &Preferences) -> Snapshot {
        self.taken += 1;
        Snapshot {
            preferences: preferences.clone(),
            number: self.taken,
            written: Arc::clone(&self.written),
        }
    }
}

/// The preferences as they were at one moment, to be written on any thread.
struct Snapshot {
    preferences: Preferences,
    number: u64,
    written: Arc<Mutex<u64>>,
}

impl Snapshot {
    /// Writes the snapshot to `path`, unless a newer one has been written already: writes run
    /// on the background executor, and one taken later may finish first.
    fn write(self, path: &Path) -> Result<(), String> {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if *written < self.number {
            self.preferences.save(path)?;
            *written = self.number;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::PreferencesFile;
    use crate::preferences::Preferences;

    /// Preferences that tell one snapshot from another by their name for the player.
    fn named(name: &str) -> Preferences {
        Preferences {
            player_name: name.to_owned(),
            ..Preferences::default()
        }
    }

    /// The player's name the file at `path` keeps, as the panel would read it next time.
    fn kept_name(path: &std::path::Path) -> Result<String, String> {
        Ok(Preferences::load(path)?.player_name)
    }

    #[test]
    fn a_snapshot_written_late_never_replaces_a_newer_one() -> Result<(), String> {
        let folder = std::env::temp_dir().join(format!("b3313-saving-{}", std::process::id()));
        let path = folder.join("panel.conf");
        let mut file = PreferencesFile::new(false);
        let older = file.snapshot(&named("Older"));
        let newer = file.snapshot(&named("Newer"));
        newer.write(&path)?;
        older.write(&path)?;
        let kept = kept_name(&path);
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(kept?, "Newer");
        Ok(())
    }

    #[test]
    fn a_snapshot_that_cannot_be_written_says_so_and_a_later_one_still_is() -> Result<(), String> {
        let blocked = std::env::temp_dir().join(format!("b3313-unsaved-{}", std::process::id()));
        // A file where the preferences' folder would be: nothing can be written inside it.
        std::fs::write(&blocked, "").map_err(|error| error.to_string())?;
        let mut file = PreferencesFile::new(false);
        let failed = file
            .snapshot(&named("Lost"))
            .write(&blocked.join("panel.conf"));
        let _ = std::fs::remove_file(&blocked);
        assert!(failed.is_err(), "{failed:?}");
        // The failure took nothing from the next snapshot's turn.
        let folder = std::env::temp_dir().join(format!("b3313-resaved-{}", std::process::id()));
        let path = folder.join("panel.conf");
        let written = file.snapshot(&named("Kept")).write(&path);
        let kept = kept_name(&path);
        let _ = std::fs::remove_dir_all(&folder);
        written?;
        assert_eq!(kept?, "Kept");
        Ok(())
    }

    #[test]
    fn preferences_a_timed_write_failed_to_save_are_still_written_as_the_panel_closes()
    -> Result<(), String> {
        let blocked = std::env::temp_dir().join(format!("b3313-unflushed-{}", std::process::id()));
        std::fs::write(&blocked, "").map_err(|error| error.to_string())?;
        let mut file = PreferencesFile::new(false);
        // A timed write, which has taken the change it waited for (`changed` is `None`).
        let failed = file
            .snapshot(&named("Lost"))
            .write(&blocked.join("panel.conf"));
        let _ = std::fs::remove_file(&blocked);
        assert!(failed.is_err(), "{failed:?}");
        assert!(file.take_unwritten(), "the closing write is passed over");

        // Once a later snapshot is written, nothing is left for the close.
        let folder = std::env::temp_dir().join(format!("b3313-flushed-{}", std::process::id()));
        let written = file
            .snapshot(&named("Kept"))
            .write(&folder.join("panel.conf"));
        let _ = std::fs::remove_dir_all(&folder);
        written?;
        assert!(!file.take_unwritten());
        Ok(())
    }
}
