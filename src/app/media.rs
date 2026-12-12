//! Media keys, Now Playing and track notifications: the system's side of
//! the transport.
//!
//! Commands arrive from the platform layer and drive the same actions as
//! the buttons. Now Playing is republished only when something a listener
//! would notice changes — the track, its art, playing versus paused, or a
//! jump in position — since the system extrapolates the clock by itself.
//!
//! Cover art is read off the main thread as each track starts: from its
//! tags, or an image beside it. A track without any shows Lantern's own, cut
//! to fill Now Playing's square where the app icon, margin and all, looked
//! small. The notification waits for the art, so it can carry it.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use lantern_audio::engine::{Command, Engine};

use super::App;
use super::shuffle::{Key, key};
use crate::ui::main_window::Playback;

/// Now Playing's art for a track without its own.
#[cfg(target_os = "macos")]
const FALLBACK_ART: &[u8] = include_bytes!("../../macos/NowPlaying.png");

/// The state last published, to spot changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Published {
    title: String,
    playback: Option<Playback>,
    /// Bumped on every open and seek.
    position_epoch: u64,
    /// Whether the track's own art was in hand.
    art: bool,
}

/// The playing track's cover art.
#[derive(Default)]
pub(crate) struct Art {
    /// The track it is for, once asked: cue tracks in one file are each
    /// announced, and share its art.
    track: Option<Key>,
    /// The art, once read; `None` too while reading or if there is none.
    bytes: Option<Arc<[u8]>>,
    /// The read under way.
    reading: Option<Receiver<Option<Vec<u8>>>>,
    /// The track still to be announced, once its art is read.
    announce: bool,
}

impl App {
    /// Start listening to the system's media controls. `wake` nudges the
    /// event loop when a command arrives while it sleeps.
    #[cfg(target_os = "macos")]
    pub(crate) fn install_media(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.media = Some(crate::platform::macos::MediaRemote::install(wake));
        if self.notify {
            crate::platform::macos::request_notifications();
        }
    }

    /// Turn track notifications on or off; on asks the system's leave,
    /// which it asks the user for only the first time.
    pub(super) fn toggle_notifications(&mut self) {
        self.notify = !self.notify;
        #[cfg(target_os = "macos")]
        if self.notify {
            crate::platform::macos::request_notifications();
        }
    }

    /// The playing entry, while something plays or is paused.
    fn playing_track(&self) -> Option<Key> {
        if self.playback() == Playback::Stopped {
            return None;
        }
        let i = self.playlist.current()?;
        Some(key(self.playlist.get(i)?))
    }

    /// Start reading the art for a new track, and take in a read finished.
    fn service_art(&mut self) {
        let track = self.playing_track();
        if track != self.art.track {
            let same_file = track.as_ref().map(|t| &t.0) == self.art.track.as_ref().map(|t| &t.0);
            let bytes = self.art.bytes.take().filter(|_| same_file);
            self.art = Art {
                track: track.clone(),
                announce: track.is_some(),
                bytes,
                ..Art::default()
            };
            if let Some((path, _)) = track.filter(|_| !same_file) {
                let (tx, rx) = channel();
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(lantern_audio::tags::cover_art(&path));
                    if let Some(proxy) = proxy {
                        let _ = proxy.send_event(());
                    }
                });
                self.art.reading = Some(rx);
            }
        }
        if let Some(rx) = &self.art.reading
            && let Ok(art) = rx.try_recv()
        {
            self.art.reading = None;
            self.art.bytes = art.map(Arc::from);
        }
        // Announced once the art is in hand, so it can show it.
        if self.art.reading.is_none() && std::mem::take(&mut self.art.announce) {
            self.announce();
        }
    }

    /// The playing track's title, as artist and title where tags give
    /// "Artist - Title".
    fn now_playing_title(&self) -> (Option<String>, String) {
        let title = self
            .playlist
            .current()
            .and_then(|i| self.playlist.get(i))
            .map(|e| e.display_title())
            .unwrap_or_default();
        match title.split_once(" - ") {
            Some((a, t)) => (Some(a.to_string()), t.to_string()),
            None => (None, title),
        }
    }

    /// A notification for the track just started, if they are on and it
    /// is playing — not for a track skipped to while paused.
    fn announce(&self) {
        if !self.notify || self.playback() != Playback::Playing {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let (artist, title) = self.now_playing_title();
            crate::platform::macos::notify(&crate::platform::macos::Notice {
                title: &title,
                subtitle: artist.as_deref(),
                artwork: self.art.bytes.as_deref(),
            });
        }
    }

    /// Act on media commands, and republish Now Playing if it changed.
    #[cfg(target_os = "macos")]
    pub(super) fn service_media(&mut self) {
        use crate::platform::macos::{MediaCommand, NowPlaying};

        let commands = self.media.as_ref().map(|m| m.poll()).unwrap_or_default();
        for command in commands {
            match command {
                MediaCommand::Play => self.play(),
                MediaCommand::Pause => {
                    if self.playback() == Playback::Playing {
                        self.toggle_pause();
                    }
                }
                MediaCommand::TogglePlayPause => match self.playback() {
                    Playback::Stopped => self.play(),
                    _ => self.toggle_pause(),
                },
                MediaCommand::Stop => self.send(Command::Stop),
                MediaCommand::Next => self.skip(true),
                MediaCommand::Previous => self.skip(false),
                MediaCommand::Seek(secs) => self.send(Command::Seek { seconds: secs }),
            }
        }

        self.service_art();
        let playback = self.playback();
        let (artist, title) = self.now_playing_title();
        let state = Published {
            title: format!("{}/{title}", artist.as_deref().unwrap_or_default()),
            playback: Some(playback),
            position_epoch: self.position_epoch.get(),
            art: self.art.bytes.is_some(),
        };
        if self.published.as_ref() == Some(&state) {
            return;
        }
        self.published = Some(state);
        let Some(media) = &self.media else { return };
        if playback == Playback::Stopped {
            media.publish(None);
            return;
        }
        let artwork = self
            .art
            .bytes
            .clone()
            .unwrap_or_else(|| Arc::clone(fallback_art()));
        media.publish(Some(&NowPlaying {
            title,
            artist,
            duration_secs: self.info.as_ref().and_then(|i| i.duration_secs),
            elapsed_secs: self.engine.as_ref().map_or(0.0, Engine::position_secs),
            playing: playback == Playback::Playing,
            artwork: Some(artwork),
        }));
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn service_media(&mut self) {
        self.service_art();
    }
}

/// The fallback art, shared, so Now Playing sees the same bytes each time
/// and keeps the image it made of them.
#[cfg(target_os = "macos")]
fn fallback_art() -> &'static Arc<[u8]> {
    static ART: std::sync::OnceLock<Arc<[u8]>> = std::sync::OnceLock::new();
    ART.get_or_init(|| Arc::from(FALLBACK_ART))
}
