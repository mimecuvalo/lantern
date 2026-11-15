//! The equaliser window's behaviour.

use lantern_audio::engine::{Command, TrackInfo};
use lantern_audio::eq::BAND_FREQUENCIES;

use super::auto_eq::{Levels, track_key};
use super::{App, PaneKind};
use crate::ui::WidgetId;
use crate::ui::eq_window::{self, EqView};

impl App {
    pub(super) fn eq_view(&self) -> EqView {
        EqView {
            focused: self.pane(PaneKind::Equalizer).is_some_and(|p| p.focused),
            enabled: self.eq.enabled,
            auto: self.eq_auto,
            preamp: eq_window::level_from_db(self.eq.preamp_db),
            bands: self.eq.band_gains_db.map(eq_window::level_from_db),
        }
    }

    /// Load `preset`'s levels, and switch the EQ on: picking one means
    /// wanting to hear it.
    pub(super) fn apply_eq_preset(&mut self, preset: &lantern_audio::eqf::Preset) {
        self.apply_eq_levels(Levels {
            preamp_db: preset.preamp_db,
            bands_db: preset.band_gains_db,
        });
    }

    /// Chosen levels: the EQ switches on, and Auto has nothing to go back
    /// to — these are now the user's own.
    pub(super) fn apply_eq_levels(&mut self, levels: Levels) {
        levels.apply_to(&mut self.eq);
        self.auto_eq.forget_before();
        self.switch_eq_on();
        self.push_eq();
    }

    fn switch_eq_on(&mut self) {
        self.eq.enabled = true;
        if let Some(w) = self.widget_mut(PaneKind::Equalizer, eq_window::ON) {
            w.active = true;
        }
    }

    /// Flat, as Winamp's Reset; the EQ stays as on or off as it was.
    pub(super) fn reset_eq(&mut self) {
        Levels::of(&lantern_audio::eq::EqSettings::default()).apply_to(&mut self.eq);
        self.auto_eq.forget_before();
        self.push_eq();
    }

    /// The playing track's key for Auto mode, if anything is playing.
    pub(super) fn auto_eq_key(&self) -> Option<String> {
        self.info.as_ref().map(|i| track_key(&i.path, i.start_secs))
    }

    /// A track started: with Auto on, load its preset, or the Default. Its
    /// own preset switches the EQ on, as picking one does.
    pub(super) fn auto_load_eq(&mut self, info: &TrackInfo) {
        if !self.eq_auto {
            return;
        }
        let key = track_key(&info.path, info.start_secs);
        if let Some((levels, own)) = self.auto_eq.for_track(&key, Levels::of(&self.eq)) {
            levels.apply_to(&mut self.eq);
            if own {
                self.switch_eq_on();
            }
            self.push_eq();
        }
    }

    /// Save the levels as the playing track's own, and switch Auto on so
    /// they load next time.
    pub(super) fn save_auto_eq(&mut self) {
        let Some(key) = self.auto_eq_key() else {
            return;
        };
        self.auto_eq.set_track(key, Levels::of(&self.eq));
        self.set_eq_auto(true);
    }

    pub(super) fn delete_auto_eq(&mut self) {
        if let Some(key) = self.auto_eq_key() {
            self.auto_eq.remove_track(&key);
        }
    }

    fn set_eq_auto(&mut self, on: bool) {
        self.eq_auto = on;
        if let Some(w) = self.widget_mut(PaneKind::Equalizer, eq_window::AUTO) {
            w.active = on;
        }
        self.request_redraw(PaneKind::Equalizer);
    }

    fn push_eq(&self) {
        self.send(Command::SetEq(self.eq));
        self.request_redraw(PaneKind::Equalizer);
    }

    /// An EQ slider dragged to logical y `y`.
    pub(super) fn drag_eq_slider(&mut self, id: WidgetId, x: i32, y: i32) {
        let Some(rect) = self
            .pane(PaneKind::Equalizer)
            .and_then(|p| p.widgets.iter().find(|w| w.id == id))
            .map(|w| w.rect)
        else {
            return;
        };
        match id {
            eq_window::SHADE_VOLUME => {
                self.set_volume(eq_window::shade_fraction_from_x(x - rect.x, rect.w));
                self.request_redraw(PaneKind::Main);
                return;
            }
            eq_window::SHADE_BALANCE => {
                let f = eq_window::shade_fraction_from_x(x - rect.x, rect.w);
                let b = f * 2.0 - 1.0;
                // Snap to centre, as the main balance slider does.
                self.set_balance(if b.abs() < 0.1 { 0.0 } else { b });
                self.request_redraw(PaneKind::Main);
                return;
            }
            _ => {}
        }
        let db = eq_window::db_from_level(eq_window::level_from_y(y - rect.y));
        // Levels set by hand are the user's own: Auto has nothing to go
        // back to after them.
        self.auto_eq.forget_before();
        if id == eq_window::PREAMP {
            self.eq.preamp_db = eq_window::snap_preamp(db);
        } else if let Some(i) = eq_window::band_index(id) {
            self.eq.band_gains_db[i] = db;
        } else {
            return;
        }
        self.push_eq();
        // The marquee narrates the drag.
        self.request_redraw(PaneKind::Main);
    }

    /// While an EQ slider is held, the main window's marquee reads it out,
    /// as Winamp's does.
    pub(super) fn eq_marquee_text(&self) -> Option<String> {
        let id = self.pane(PaneKind::Equalizer)?.input.active?;
        let fmt = |db: f32| format!("{}{db:.1} DB", if db >= 0.0 { "+" } else { "" });
        if id == eq_window::PREAMP {
            return Some(format!("PREAMP: {}", fmt(self.eq.preamp_db)));
        }
        let i = eq_window::band_index(id)?;
        let hz = BAND_FREQUENCIES[i];
        let label = if hz >= 1000.0 {
            format!("{}KHZ", hz / 1000.0)
        } else {
            format!("{hz}HZ")
        };
        Some(format!("EQ: {label}: {}", fmt(self.eq.band_gains_db[i])))
    }

    pub(super) fn activate_eq(&mut self, id: WidgetId) {
        let eq = PaneKind::Equalizer;
        match id {
            eq_window::CLOSE => self.set_visible(eq, false),
            eq_window::ON => {
                self.eq.enabled = self.toggle(eq, id);
                self.push_eq();
            }
            // Switched on mid-track, Auto loads for the track playing.
            eq_window::AUTO => {
                self.eq_auto = self.toggle(eq, id);
                if let Some(info) = self.info.clone() {
                    self.auto_load_eq(&info);
                }
            }
            eq_window::PRESETS => self.show_menu(super::menus::MenuKind::Presets, eq),
            eq_window::SHADE => self.toggle_shade(eq),
            _ => {}
        }
    }
}
