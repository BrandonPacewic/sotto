//! Sotto on a Linux desktop's message bus: one copy at a time, media keys and "now playing".

use std::{collections::HashMap, sync::OnceLock};

use tokio::sync::mpsc::UnboundedSender;
use zbus::{
    block_on,
    blocking::{Connection, object_server::InterfaceRef},
    fdo::RequestNameFlags,
    interface,
    zvariant::{ObjectPath, OwnedValue, Value},
};

use crate::{
    engine::{Cmd, Playback},
    platform::APP_ID,
};

const APP: &str = "/app/sotto/Sotto";
const PLAYER: &str = "/org/mpris/MediaPlayer2";

static BUS: OnceLock<Connection> = OnceLock::new();

/// Only one Sotto runs at a time. A second one has the first show its window, and is told `false`.
pub fn first() -> bool {
    let first = || -> zbus::Result<bool> {
        let bus = Connection::session()?;
        bus.object_server().at(APP, Application)?;
        match bus.request_name_with_flags(APP_ID, RequestNameFlags::DoNotQueue.into()) {
            Ok(_) => {
                let _ = BUS.set(bus);
                Ok(true)
            }
            Err(zbus::Error::NameTaken) => {
                let nothing = HashMap::<&str, Value>::new();
                let to = Some("org.freedesktop.Application");
                bus.call_method(Some(APP_ID), APP, to, "Activate", &(nothing,))?;
                Ok(false)
            }
            Err(e) => Err(e),
        }
    };
    first().unwrap_or_else(|e| {
        log::warn!("no message bus: {e}");
        true
    })
}

fn show() {
    let _ = slint::invoke_from_event_loop(|| crate::app::with(crate::app::App::show));
}

struct Application;

#[interface(name = "org.freedesktop.Application")]
impl Application {
    fn activate(&self, _about: HashMap<String, OwnedValue>) {
        show();
    }
}

pub struct Media {
    player: InterfaceRef<Player>,
}

impl Media {
    pub fn new(tx: UnboundedSender<Cmd>) -> Option<Self> {
        let bus = BUS.get()?;
        let serve = || -> zbus::Result<Self> {
            bus.object_server().at(PLAYER, Root)?;
            bus.object_server().at(PLAYER, Player { tx, now: None })?;
            bus.request_name("org.mpris.MediaPlayer2.sotto")?;
            let player = bus.object_server().interface(PLAYER)?;
            Ok(Self { player })
        };
        serve().inspect_err(|e| log::warn!("media keys: {e}")).ok()
    }

    pub fn show(&mut self, now: &Playback) {
        // What plays elsewhere is that device's to show
        let now = (now.remote.is_none() && !now.track.uri.is_empty()).then(|| now.clone());
        let mut player = self.player.get_mut();
        let old = std::mem::replace(&mut player.now, now);
        let (old, now) = (old.as_ref(), player.now.as_ref());
        let track = old.map(|p| &p.track) != now.map(|p| &p.track);
        let status = old.map(|p| p.playing) != now.map(|p| p.playing);
        let shuffle = old.map(|p| p.shuffle) != now.map(|p| p.shuffle);
        // Players count on by themselves, and are only told when that is off
        let moved = match (old, now) {
            (Some(old), Some(now)) => track || old.position().abs_diff(now.position()) > 1000,
            _ => false,
        };
        let to = self.player.signal_emitter();
        let told = block_on(async {
            if track {
                player.metadata_changed(to).await?;
            }
            if status {
                player.playback_status_changed(to).await?;
            }
            if shuffle {
                player.shuffle_changed(to).await?;
            }
            if moved {
                Player::seeked(to, player.position()).await?;
            }
            zbus::Result::Ok(())
        });
        if let Err(e) = told {
            log::warn!("now playing: {e}");
        }
    }
}

struct Root;

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {
        show();
    }
    fn quit(&self) {
        let _ = slint::quit_event_loop();
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> &str {
        "Sotto"
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        APP_ID
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<&str> {
        vec![]
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<&str> {
        vec![]
    }
}

struct Player {
    tx: UnboundedSender<Cmd>,
    now: Option<Playback>,
}

impl Player {
    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.send(Cmd::Next);
    }
    fn previous(&self) {
        self.send(Cmd::Previous);
    }
    fn pause(&self) {
        self.send(Cmd::Pause);
    }
    fn stop(&self) {
        self.send(Cmd::Pause);
    }
    fn play(&self) {
        self.send(Cmd::Resume);
    }
    fn play_pause(&self) {
        self.send(Cmd::Toggle);
    }
    fn seek(&self, by: i64) {
        let Some(now) = &self.now else { return };
        let to = i64::from(now.position()) + by / 1000;
        if to > i64::from(now.track.ms) {
            self.send(Cmd::Next);
        } else {
            self.send(Cmd::Seek(to.max(0) as u32));
        }
    }
    fn set_position(&self, _track: ObjectPath<'_>, to: i64) {
        let Some(now) = &self.now else { return };
        if (0..=i64::from(now.track.ms)).contains(&(to / 1000)) {
            self.send(Cmd::Seek((to / 1000) as u32));
        }
    }
    #[zbus(signal)]
    async fn seeked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        position: i64,
    ) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        match &self.now {
            Some(now) if now.playing => "Playing",
            Some(_) => "Paused",
            None => "Stopped",
        }
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<&str, Value<'_>> {
        let Some(now) = &self.now else {
            return HashMap::new();
        };
        let track = &now.track;
        let id = ObjectPath::from_static_str_unchecked("/app/sotto/Sotto/track");
        let mut about = HashMap::from([
            ("mpris:trackid", Value::from(id)),
            ("mpris:length", Value::from(i64::from(track.ms) * 1000)),
            ("xesam:title", Value::from(&*track.name)),
            ("xesam:artist", Value::from(vec![&*track.by])),
            ("xesam:album", Value::from(&*track.album)),
        ]);
        if !track.image.is_empty() {
            about.insert("mpris:artUrl", Value::from(&*track.image));
        }
        about
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.now
            .as_ref()
            .map_or(0, |now| i64::from(now.position()) * 1000)
    }
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.now.as_ref().is_some_and(|now| now.shuffle)
    }
    #[zbus(property)]
    fn set_shuffle(&mut self, on: bool) {
        self.send(Cmd::Shuffle(on));
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn volume(&self) -> f64 {
        self.now
            .as_ref()
            .map_or(0.0, |now| f64::from(now.volume) / f64::from(u16::MAX))
    }
    #[zbus(property)]
    fn set_volume(&mut self, to: f64) {
        self.send(Cmd::Volume((to.clamp(0.0, 1.0) * 65_535.0) as u16));
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}
