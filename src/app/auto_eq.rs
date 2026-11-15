//! The EQ's Auto mode: presets that load themselves as their track starts,
//! as Winamp's did.
//!
//! A preset belongs to a track — its file, and for a cue sheet's track, where
//! in the file it starts. A track without one gets the Default preset, if
//! one is saved; failing that, the levels from before an auto preset took
//! over, so a track's curve never carries on into the next.
//!
//! They live in `eq-auto.txt` beside the settings, a line each: the track,
//! a tab, then the preamp and the ten bands in dB. `*` is the Default.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lantern_audio::eq::EqSettings;

/// A preset's levels: preamp, then ten bands, in dB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub preamp_db: f32,
    pub bands_db: [f32; 10],
}

impl Levels {
    pub fn of(eq: &EqSettings) -> Self {
        Self {
            preamp_db: eq.preamp_db,
            bands_db: eq.band_gains_db,
        }
    }

    pub fn apply_to(self, eq: &mut EqSettings) {
        eq.preamp_db = self.preamp_db;
        eq.band_gains_db = self.bands_db;
    }

    fn to_text(self) -> String {
        std::iter::once(self.preamp_db)
            .chain(self.bands_db)
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(",")
    }

    fn from_text(text: &str) -> Option<Self> {
        let v: Vec<f32> = text
            .split(',')
            .map(|v| v.trim().parse().ok())
            .collect::<Option<_>>()?;
        let (&preamp_db, bands) = v.split_first()?;
        Some(Self {
            preamp_db: preamp_db.clamp(-12.0, 12.0),
            bands_db: <[f32; 10]>::try_from(bands)
                .ok()?
                .map(|b| b.clamp(-12.0, 12.0)),
        })
    }
}

const DEFAULT_KEY: &str = "*";

/// Which track a preset belongs to: the file, and for a track that starts
/// partway in (a cue sheet's), where.
pub fn track_key(path: &Path, start_secs: f64) -> String {
    let path = path.to_string_lossy();
    if start_secs < 1e-3 {
        path.into_owned()
    } else {
        format!("{path}#t={start_secs:.3}")
    }
}

#[derive(Debug, Default)]
pub struct AutoPresets {
    tracks: BTreeMap<String, Levels>,
    default: Option<Levels>,
    /// The levels an auto preset replaced, to go back to for a track with
    /// none when no Default is saved.
    before: Option<Levels>,
    file: Option<PathBuf>,
}

impl AutoPresets {
    /// Those saved in `dir`, or none.
    pub fn load(dir: Option<&Path>) -> Self {
        let file = dir.map(|d| d.join("eq-auto.txt"));
        let text = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        let mut presets = Self::from_text(&text);
        presets.file = file;
        presets
    }

    fn from_text(text: &str) -> Self {
        let mut out = Self::default();
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let Some((key, levels)) = line.rsplit_once('\t') else {
                continue;
            };
            let Some(levels) = Levels::from_text(levels) else {
                continue;
            };
            if key == DEFAULT_KEY {
                out.default = Some(levels);
            } else {
                out.tracks.insert(key.to_string(), levels);
            }
        }
        out
    }

    fn to_text(&self) -> String {
        let mut out = String::from(
            "# Lantern's auto-load EQ presets: the track, a tab, then the preamp and\n\
             # ten bands in dB. * is the Default, for tracks without their own.\n",
        );
        let lines = self
            .default
            .iter()
            .map(|l| (DEFAULT_KEY, l))
            .chain(self.tracks.iter().map(|(k, l)| (k.as_str(), l)));
        for (key, levels) in lines {
            out.push_str(&format!("{key}\t{}\n", levels.to_text()));
        }
        out
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(file, self.to_text()));
        if let Err(e) = written {
            eprintln!("could not save {}: {e}", file.display());
        }
    }

    pub fn has_track(&self, key: &str) -> bool {
        self.tracks.contains_key(key)
    }

    pub fn has_default(&self) -> bool {
        self.default.is_some()
    }

    pub fn default_levels(&self) -> Option<Levels> {
        self.default
    }

    pub fn set_track(&mut self, key: String, levels: Levels) {
        self.tracks.insert(key, levels);
        self.save();
    }

    pub fn remove_track(&mut self, key: &str) {
        if self.tracks.remove(key).is_some() {
            self.save();
        }
    }

    pub fn set_default(&mut self, levels: Option<Levels>) {
        self.default = levels;
        self.save();
    }

    /// What a track starting should load over `current`, and whether it is
    /// the track's own preset. `None`: leave the levels alone.
    pub fn for_track(&mut self, key: &str, current: Levels) -> Option<(Levels, bool)> {
        if let Some(&own) = self.tracks.get(key) {
            self.before.get_or_insert(current);
            return Some((own, true));
        }
        let fallback = self.default.or(self.before.take());
        self.before = None;
        fallback.map(|l| (l, false))
    }

    /// The user took the levels in hand; there is nothing to go back to.
    pub fn forget_before(&mut self) {
        self.before = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(db: f32) -> Levels {
        Levels {
            preamp_db: 0.0,
            bands_db: [db; 10],
        }
    }

    #[test]
    fn keys_tell_cue_tracks_apart() {
        let p = Path::new("/music/album.flac");
        assert_eq!(track_key(p, 0.0), "/music/album.flac");
        assert_eq!(track_key(p, 241.5), "/music/album.flac#t=241.500");
    }

    #[test]
    fn text_round_trips() {
        let mut a = AutoPresets::default();
        a.tracks.insert("/a\tb.mp3".into(), flat(3.0));
        a.tracks.insert("/c.mp3#t=1.000".into(), flat(-2.5));
        a.default = Some(flat(1.0));
        let b = AutoPresets::from_text(&a.to_text());
        assert_eq!(b.tracks, a.tracks, "a tab in a path survives");
        assert_eq!(b.default, a.default);
    }

    #[test]
    fn bad_lines_are_skipped() {
        let a =
            AutoPresets::from_text("/x.mp3\t1,2,3\n/y.mp3\tloud\n/z.mp3\t0,0,0,0,0,0,0,0,0,0,0\n");
        assert_eq!(a.tracks.len(), 1);
        assert!(a.has_track("/z.mp3"));
    }

    #[test]
    fn a_track_without_a_preset_goes_back() {
        let mut a = AutoPresets::default();
        a.tracks.insert("/rock.mp3".into(), flat(6.0));
        let mine = flat(-1.0);
        // Nothing to load, nothing to go back to: leave mine alone.
        assert_eq!(a.for_track("/other.mp3", mine), None);
        assert_eq!(a.for_track("/rock.mp3", mine), Some((flat(6.0), true)));
        // Two in a row keep the first "before".
        assert_eq!(a.for_track("/rock.mp3", flat(6.0)), Some((flat(6.0), true)));
        assert_eq!(a.for_track("/other.mp3", flat(6.0)), Some((mine, false)));
        assert_eq!(a.for_track("/other.mp3", mine), None);
    }

    #[test]
    fn the_default_wins_over_going_back() {
        let mut a = AutoPresets::default();
        a.tracks.insert("/rock.mp3".into(), flat(6.0));
        a.default = Some(flat(2.0));
        assert_eq!(
            a.for_track("/other.mp3", flat(-1.0)),
            Some((flat(2.0), false))
        );
        a.for_track("/rock.mp3", flat(2.0));
        assert_eq!(
            a.for_track("/other.mp3", flat(6.0)),
            Some((flat(2.0), false))
        );
    }
}
