//! Media keys and the system's "now playing" display.

use std::time::Duration;

use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::engine::{Cmd, Playback};

pub struct Media {
    controls: MediaControls,
    shown: Option<Playback>,
}

impl Media {
    pub fn new(tx: UnboundedSender<Cmd>) -> Option<Self> {
        let hwnd = crate::platform::media_window();
        if cfg!(windows) && hwnd.is_none() {
            log::warn!("media keys: no window for them");
            return None;
        }
        let config = PlatformConfig {
            display_name: "Sotto",
            dbus_name: "sotto",
            hwnd,
        };
        let mut controls = MediaControls::new(config)
            .inspect_err(|e| log::warn!("media keys: {e:?}"))
            .ok()?;
        controls
            .attach(move |event| {
                let cmd = match event {
                    MediaControlEvent::Play => Cmd::Resume,
                    MediaControlEvent::Pause | MediaControlEvent::Stop => Cmd::Pause,
                    MediaControlEvent::Toggle => Cmd::Toggle,
                    MediaControlEvent::Next | MediaControlEvent::Seek(SeekDirection::Forward) => {
                        Cmd::Next
                    }
                    MediaControlEvent::Previous
                    | MediaControlEvent::Seek(SeekDirection::Backward) => Cmd::Previous,
                    MediaControlEvent::SetPosition(p) => Cmd::Seek(p.0.as_millis() as u32),
                    MediaControlEvent::SetShuffle(on) => Cmd::Shuffle(on),
                    _ => return,
                };
                let _ = tx.send(cmd);
            })
            .inspect_err(|e| log::warn!("media keys: {e:?}"))
            .ok()?;
        Some(Self {
            controls,
            shown: None,
        })
    }

    pub fn show(&mut self, now: &Playback) {
        // What plays elsewhere is that device's to show
        if now.remote.is_some() || now.track.uri.is_empty() {
            if self.shown.take().is_some() {
                let _ = self.controls.set_playback(MediaPlayback::Stopped);
            }
            return;
        }
        let old = self.shown.as_ref();
        if old.is_none_or(|o| o.track != now.track) {
            let _ = self.controls.set_metadata(MediaMetadata {
                title: Some(&now.track.name),
                artist: Some(&now.track.by),
                album: Some(&now.track.album),
                cover_url: (!now.track.image.is_empty()).then_some(&now.track.image),
                duration: Some(Duration::from_millis(now.track.ms as u64)),
            });
        }
        if old.is_none_or(|o| (o.playing, o.at, &o.track) != (now.playing, now.at, &now.track)) {
            let progress = Some(MediaPosition(Duration::from_millis(now.position() as u64)));
            let _ = self.controls.set_playback(if now.playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            });
        }
        self.shown = Some(now.clone());
    }
}
