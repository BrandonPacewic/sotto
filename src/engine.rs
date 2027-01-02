//! The part that talks to Spotify, on a thread of its own: session, playback, Spotify Connect.
//! It takes [`Cmd`]s and answers with [`Event`]s, and sleeps in between.

use std::{
    path::PathBuf,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures_util::StreamExt;
use http::Method;
use librespot_core::{
    Session, SessionConfig,
    authentication::Credentials,
    cache::Cache,
    dealer::protocol::{Message, PayloadValue},
};
use librespot_protocol::connect::{Cluster, ClusterUpdate};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{
    api::{Api, Result},
    images,
    model::{self, Card, Friend, Hero, Jam, Lyrics, Shelf, Track, TrackPage},
    settings::{Order, Settings},
    soloist::{self, Said, Setup, Soloist},
};

const REDIRECT: &str = "http://127.0.0.1:8898/login";
pub const PAGE: usize = 50;
pub const LIKED: &str = "spotify:collection:tracks";
/// Spotify's DJ: a playlist that picks its songs as it goes, and talks between them.
pub const DJ: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";
/// What the DJ says, as an item that plays.
const SPOKEN: &str = "spotify:media:";

/// A place in the app.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Home,
    Browse,
    New,
    Settings,
    Search(Box<str>),
    /// Album, playlist, artist, show, liked songs, category, or a home section.
    Uri(Box<str>),
}

#[derive(Debug, Default)]
pub struct Content {
    pub title: Box<str>,
    pub hero: Option<Hero>,
    pub tracks: Option<TrackPage>,
    /// Cards that fill the width in as many rows as it takes.
    pub grid: Vec<Card>,
    pub shelves: Vec<Shelf>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub id: Box<str>,
    pub name: Box<str>,
    pub kind: Box<str>,
    pub active: bool,
    pub this: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub track: Track,
    pub context: Box<str>,
    pub playing: bool,
    pub loading: bool,
    pub shuffle: bool,
    /// 0 off, 1 context, 2 track
    pub repeat: u8,
    pub volume: u16,
    pub position_ms: u32,
    /// Position is as of this instant.
    pub at: Option<Instant>,
    /// Plays on another device, with this name.
    pub remote: Option<Box<str>>,
    /// The DJ is talking.
    pub talking: bool,
    /// The DJ can be asked for something else now.
    pub can_jump: bool,
    /// What the stream is like: "Lossless", or nothing when that is not known.
    pub quality: &'static str,
}

impl Playback {
    pub fn position(&self) -> u32 {
        let passed = match self.at {
            Some(at) if self.playing => at.elapsed().as_millis() as u32,
            _ => 0,
        };
        (self.position_ms.saturating_add(passed)).min(self.track.ms)
    }
}

#[derive(Debug)]
pub enum Cmd {
    Login,
    Logout,
    Open(Place),
    More {
        place: Place,
        offset: usize,
    },
    Image(images::Key),
    /// Play a context from a track in it, or the tracks alone.
    Play {
        context: Box<str>,
        track: Option<Box<str>>,
        shuffle: Option<bool>,
    },
    Radio(Box<str>),
    Toggle,
    Pause,
    Resume,
    Next,
    Previous,
    Seek(u32),
    Volume(u16),
    Shuffle(bool),
    Repeat(u8),
    Queue(Box<str>),
    Transfer(Box<str>),
    Save {
        uri: Box<str>,
        on: bool,
    },
    AddTo {
        playlist: Box<str>,
        uri: Box<str>,
    },
    RemoveFrom {
        playlist: Box<str>,
        uid: Box<str>,
    },
    Create {
        name: Box<str>,
        track: Option<Box<str>>,
    },
    Delete(Box<str>),
    Rename {
        playlist: Box<str>,
        name: Box<str>,
        about: Box<str>,
    },
    /// Puts a song of a playlist before another, or at the end.
    Move {
        playlist: Box<str>,
        uid: Box<str>,
        before: Option<Box<str>>,
        /// The page has it in its new place already.
        shown: bool,
    },
    /// The same for a playlist in the library.
    Arrange {
        playlist: Box<str>,
        before: Option<Box<str>>,
    },
    Order(Order),
    Lyrics(Box<str>),
    Friends,
    /// Opens the user's own profile.
    Me,
    StartJam,
    JoinJam {
        link: Box<str>,
        /// To hear it here, and not from the host's speaker.
        here: bool,
    },
    /// Ends it for everyone when the user started it.
    LeaveJam,
    Invite,
    Uninvite(Box<str>),
    QueueOnly(bool),
    Settings(Settings),
    /// Has the DJ play something else.
    Jump,
    /// Download the player, or start it again.
    GetPlayer,
    /// The user's key for it.
    PlayerKey(Box<str>),
    /// Asks for the key anew.
    ChangeKey,
    Quit,
}

#[derive(Debug)]
pub enum Event {
    SignedOut(Option<String>),
    Connecting,
    SignedIn,
    Offline,
    Library(Vec<Card>),
    Opened(Place, Result<Box<Content>>),
    More(Place, TrackPage),
    Image(images::Key, Option<images::Pixels>),
    Playback(Box<Playback>),
    Queue(Vec<Track>),
    Devices(Vec<Device>),
    Saved(Vec<(Box<str>, bool)>),
    Lyrics(Box<str>, Option<Lyrics>),
    Friends(Result<Vec<Friend>>),
    Jam(Option<Jam>),
    /// A link for others to join the Jam with.
    Invitation(String),
    /// A playlist changed: show it anew.
    Changed(Box<str>),
    Notice(String),
    Player(Setup),
    /// Something was to play, but the player isn't set up.
    NeedsPlayer,
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Dirs {
    pub data: PathBuf,
    pub cache: PathBuf,
}

/// Starts the thread. It ends, and the player with it, on [`Cmd::Quit`].
pub fn spawn(
    dirs: Dirs,
    settings: Settings,
    emit: Emit,
) -> (mpsc::UnboundedSender<Cmd>, JoinHandle<()>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let thread = std::thread::Builder::new()
        .name("engine".into())
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .thread_keep_alive(Duration::from_secs(2))
                .build()
                .expect("a tokio runtime")
                .block_on(run(dirs, settings, emit, rx));
        })
        .expect("a thread");
    (tx, thread)
}

/// What requests need, shared with the tasks that make them.
struct Shared {
    session: Session,
    api: Api,
    images: PathBuf,
    order: std::sync::Mutex<Order>,
    emit: Emit,
}

enum End {
    Logout,
    Quit,
    Lost,
}

/// The program that plays, across connections.
struct Player {
    files: Arc<soloist::Files>,
    running: Option<Soloist>,
    setup: Setup,
    /// It was downloaded since Sotto started: do that once by itself, not over and over.
    fetched: bool,
    /// When it was last started, to not do that over and over.
    started: Option<Instant>,
    said: (mpsc::UnboundedSender<Said>, mpsc::UnboundedReceiver<Said>),
    id: Option<Box<str>>,
    emit: Emit,
}

impl Player {
    fn new(dirs: &Dirs, emit: &Emit) -> Self {
        let files = soloist::Files::new(&dirs.data, &dirs.cache);
        Self {
            setup: files.setup(),
            files: Arc::new(files),
            running: None,
            started: None,
            fetched: false,
            said: mpsc::unbounded_channel(),
            id: None,
            emit: emit.clone(),
        }
    }

    fn is(&mut self, setup: Setup) {
        log::info!("player: {setup:?}");
        self.setup = setup.clone();
        (self.emit)(Event::Player(setup));
    }

    fn start(&mut self, settings: &Settings) {
        let setup = self.files.setup();
        self.is(setup.clone());
        if setup != Setup::Starting || self.running.is_some() {
            return;
        }
        self.started = Some(Instant::now());
        let options = soloist::Options {
            name: settings.device_name.clone(),
            volume: settings.volume,
            normalise: settings.normalise,
            cache_mb: settings.cache_mb,
        };
        self.running = Some(Soloist::start(
            self.files.clone(),
            options,
            self.said.0.clone(),
        ));
    }

    async fn stop(&mut self) {
        if let Some(player) = self.running.take() {
            player.stop().await;
            // What it said last is about a player that is gone
            while self.said.1.try_recv().is_ok() {}
        }
    }

    /// How far it is set up changed.
    fn heard(&mut self, setup: Setup, settings: &Settings) {
        match setup {
            Setup::Ready | Setup::NotLinked => {
                self.id = self.files.device_id();
                self.is(setup);
            }
            // It ran for a while: a crash, not a fault of the setup
            Setup::Failed(_)
                if self
                    .started
                    .is_some_and(|t| t.elapsed() > Duration::from_secs(60)) =>
            {
                self.running = None;
                self.start(settings);
            }
            _ => {
                self.running = None;
                self.is(setup);
            }
        }
    }

    /// Starts the player, and gets it first where it is missing or too old.
    fn ready(&mut self, settings: &Settings, session: &Session) {
        if self.files.setup() == Setup::Missing && !self.fetched {
            self.download(session);
        } else {
            self.start(settings);
        }
    }

    fn download(&mut self, session: &Session) {
        self.fetched = true;
        self.is(Setup::Downloading);
        let (files, session, said) = (self.files.clone(), session.clone(), self.said.0.clone());
        tokio::spawn(async move {
            let done = async {
                let request = http::Request::get(soloist::ARCHIVE)
                    .body(bytes::Bytes::new())
                    .map_err(|e| e.to_string())?;
                let archive = session
                    .http_client()
                    .request_body(request)
                    .await
                    .map_err(|e| format!("The player couldn't be downloaded. {e}"))?;
                let files = files.clone();
                tokio::task::spawn_blocking(move || files.install(&archive))
                    .await
                    .map_err(|e| e.to_string())?
            };
            let _ = said.send(Said::Installed(done.await));
        });
    }
}

async fn run(dirs: Dirs, mut settings: Settings, emit: Emit, mut rx: mpsc::UnboundedReceiver<Cmd>) {
    let images = dirs.cache.join("images");
    let _ = std::fs::create_dir_all(&images);
    images::trim(&images);
    let mut credentials = credentials_cache(&dirs).and_then(|c| c.credentials());
    let mut failures = 0u32;
    let mut resume: Option<Playback> = None;
    let mut player = Player::new(&dirs, &emit);
    loop {
        let Some(login) = credentials.clone() else {
            emit(Event::SignedOut(None));
            match sign_in(&emit, &mut rx).await {
                Some(c) => credentials = Some(c),
                None => return,
            }
            continue;
        };
        emit(Event::Connecting);
        let started = Instant::now();
        let end = connected(
            &dirs,
            &mut settings,
            login,
            &emit,
            &mut rx,
            &mut resume,
            &mut player,
        )
        .await;
        match end {
            Ok(End::Quit) => {
                player.stop().await;
                return;
            }
            Ok(End::Logout) => {
                let _ = std::fs::remove_file(dirs.data.join("credentials.json"));
                (credentials, resume) = (None, None);
                player.stop().await;
                player.files.forget();
                continue;
            }
            Ok(End::Lost) => emit(Event::Offline),
            Err(e)
                if e.kind == librespot_core::error::ErrorKind::PermissionDenied
                    || e.kind == librespot_core::error::ErrorKind::Unauthenticated =>
            {
                log::warn!("sign-in refused: {e}");
                let _ = std::fs::remove_file(dirs.data.join("credentials.json"));
                credentials = None;
                emit(Event::SignedOut(Some(
                    "Spotify refused the saved sign-in.".into(),
                )));
                continue;
            }
            Err(e) => {
                log::warn!("connection: {e}");
                emit(Event::Offline);
            }
        }
        // The saved credentials replace a one-time token after the first connection
        credentials = credentials_cache(&dirs)
            .and_then(|c| c.credentials())
            .or(credentials);
        failures = if started.elapsed() > Duration::from_secs(60) {
            0
        } else {
            failures + 1
        };
        let wait = Duration::from_secs(2u64.pow(failures.min(6)));
        if !pause(wait, &mut rx).await {
            player.stop().await;
            return;
        }
    }
}

/// Waits before the next attempt. Being used cuts it short; `false` when the app quits.
async fn pause(wait: Duration, rx: &mut mpsc::UnboundedReceiver<Cmd>) -> bool {
    let until = tokio::time::Instant::now() + wait;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return true,
            cmd = rx.recv() => match cmd {
                None | Some(Cmd::Quit) => return false,
                Some(Cmd::Toggle | Cmd::Resume | Cmd::Open(_) | Cmd::Login) => return true,
                Some(_) => {}
            },
        }
    }
}

fn credentials_cache(dirs: &Dirs) -> Option<Cache> {
    Cache::new(Some(&dirs.data), None, None, None).ok()
}

async fn sign_in(emit: &Emit, rx: &mut mpsc::UnboundedReceiver<Cmd>) -> Option<Credentials> {
    loop {
        match rx.recv().await? {
            Cmd::Login => {}
            Cmd::Quit => return None,
            _ => continue,
        }
        let answer = tokio::task::spawn_blocking(|| {
            librespot_oauth::OAuthClientBuilder::new(
                &SessionConfig::default().client_id,
                REDIRECT,
                vec!["streaming"],
            )
            .open_in_browser()
            .with_custom_message(
                "<body style='font:20px system-ui;background:#101113;color:#eee;\
                 display:grid;place-items:center;height:90vh'>\
                 You are signed in. Go back to Sotto.</body>",
            )
            .build()
            .and_then(|c| c.get_access_token())
        })
        .await;
        match answer {
            Ok(Ok(token)) => return Some(Credentials::with_access_token(token.access_token)),
            Ok(Err(e)) => emit(Event::SignedOut(Some(e.to_string()))),
            Err(e) => emit(Event::SignedOut(Some(e.to_string()))),
        }
    }
}

async fn connected(
    dirs: &Dirs,
    settings: &mut Settings,
    login: Credentials,
    emit: &Emit,
    rx: &mut mpsc::UnboundedReceiver<Cmd>,
    resume: &mut Option<Playback>,
    player: &mut Player,
) -> std::result::Result<End, librespot_core::Error> {
    // A stable ID, so that Spotify sees one computer and not a new one at every start
    let config = SessionConfig {
        device_id: settings.device_id.clone(),
        ..Default::default()
    };
    let session = Session::new(config, credentials_cache(dirs));
    let mut clusters = session.dealer().listen_for(
        "hm://connect-state/v1/cluster",
        Message::from_raw::<ClusterUpdate>,
    )?;
    let mut connections = session
        .dealer()
        .listen_for("hm://pusher/v1/connections/", |m| {
            m.headers
                .get("Spotify-Connection-Id")
                .cloned()
                .ok_or_else(|| librespot_core::Error::invalid_argument("no connection ID"))
        })?;
    let mut jams = session
        .dealer()
        .listen_for("social-connect/v2/session_update", |m| match m.payload {
            PayloadValue::Json(text) => Ok(serde_json::from_str::<Value>(&text)?),
            PayloadValue::Raw(bytes) => Ok(serde_json::from_slice(&bytes)?),
            PayloadValue::Empty => Ok(Value::Null),
        })?;
    let connect = async {
        session.connect(login, true).await?;
        session.dealer().start().await
    };
    tokio::time::timeout(Duration::from_secs(30), connect)
        .await
        .map_err(|_| librespot_core::Error::deadline_exceeded("connecting took too long"))??;

    let shared = Arc::new(Shared {
        session: session.clone(),
        api: Api::new(dirs.data.join("queries.json")),
        images: dirs.cache.join("images"),
        order: settings.order.into(),
        emit: emit.clone(),
    });
    emit(Event::SignedIn);
    let (first_tx, mut first) = mpsc::unbounded_channel();
    let mut state = State {
        shared: shared.clone(),
        now: Playback {
            volume: settings.volume,
            ..resume.take().unwrap_or_default()
        },
        local: false,
        device: None,
        queue: vec![],
        liked: "".into(),
        resolved: mpsc::unbounded_channel(),
        jam: None,
        jams: mpsc::unbounded_channel(),
    };
    state.now.playing = false;
    state.now.remote = None;
    state.announce();
    let of = shared.clone();
    tokio::spawn(async move { library(&of).await });
    match &player.running {
        Some(running) => running.send("get_state", soloist::no_fields()),
        None => player.ready(settings, &session),
    }
    let mut alive = tokio::time::interval(Duration::from_secs(60));

    let end = loop {
        tokio::select! {
            _ = alive.tick() => {}
            id = connections.next() => match id {
                Some(Ok(id)) => {
                    session.set_connection_id(&id);
                    // What plays elsewhere is only told when it changes; ask once
                    state.find_jam();
                    let (of, tx) = (shared.clone(), first_tx.clone());
                    tokio::spawn(async move {
                        if let Some(cluster) = current_cluster(&of).await {
                            let _ = tx.send(cluster);
                        }
                    });
                }
                Some(Err(e)) => log::warn!("connection: {e}"),
                None => break End::Lost,
            },
            cluster = clusters.next() => match cluster {
                Some(Ok(update)) => if let Some(cluster) = update.cluster.into_option() {
                    state.cluster(&cluster, player);
                },
                Some(Err(e)) => log::warn!("cluster update: {e}"),
                None => break End::Lost,
            },
            news = jams.next() => match news {
                Some(Ok(news)) => state.jam_news(&news),
                Some(Err(e)) => log::warn!("jam: {e}"),
                None => break End::Lost,
            },
            Some(jam) = state.jams.1.recv() => state.in_jam(jam),
            Some(cluster) = first.recv() => state.cluster(&cluster, player),
            Some(track) = state.resolved.1.recv() => state.track_resolved(track),
            Some(said) = player.said.1.recv() => match said {
                Said::Setup(Setup::Missing) => {
                    // Too old: each works for 90 days
                    player.running = None;
                    player.files.expired();
                    player.ready(settings, &session);
                }
                Said::Setup(setup) => {
                    player.heard(setup, settings)
                }
                Said::Installed(Ok(())) => player.start(settings),
                Said::Installed(Err(e)) => player.is(Setup::Failed(e)),
                Said::Json(v) => {
                    state.said(&v);
                    if state.local {
                        settings.volume = state.now.volume;
                    }
                }
            },
            cmd = rx.recv() => match cmd {
                None | Some(Cmd::Quit) => break End::Quit,
                Some(Cmd::Logout) => break End::Logout,
                Some(Cmd::Settings(new)) => {
                    let restart = settings.needs_restart(&new);
                    *settings = new;
                    if restart && player.running.is_some() {
                        player.stop().await;
                        player.start(settings);
                    }
                }
                Some(Cmd::GetPlayer) => match player.files.setup() {
                    Setup::Missing => player.download(&session),
                    _ => player.start(settings),
                },
                Some(Cmd::ChangeKey) => {
                    player.stop().await;
                    player.is(Setup::NoKey);
                }
                Some(Cmd::PlayerKey(key)) => match player.files.save_key(&key) {
                    Ok(()) => player.start(settings),
                    Err(e) => emit(Event::Notice(e)),
                },
                Some(cmd) => {
                    if let Cmd::Volume(v) = cmd && state.device.is_none() {
                        settings.volume = v;
                    }
                    state.command(cmd, player);
                }
            },
        }
        if session.is_invalid() {
            break End::Lost;
        }
    };
    if matches!(end, End::Quit)
        && state.local
        && state.now.playing
        && let Some(running) = &player.running
    {
        // Spotify keeps the place in a song when it is paused, not when its player just goes
        running.send("pause", soloist::no_fields());
        tokio::time::sleep(Duration::from_millis(900)).await;
    }
    session.dealer().close().await;
    session.shutdown();
    let mut last = state.now;
    last.position_ms = last.position();
    last.playing = false;
    *resume = Some(last);
    Ok(end)
}

/// The place the music comes from, as Sotto names it.
fn context(uri: &str, url: &str, liked: &str) -> Box<str> {
    if url.starts_with("hm://lexicon-session-provider/")
        || uri.starts_with("hm://lexicon-session-provider/")
    {
        DJ.into()
    } else if uri.ends_with(":collection") || (!liked.is_empty() && uri == liked) {
        LIKED.into()
    } else if let Some((_, id)) = uri.split_once(":artist_") {
        // An artist's popular songs are a list with a name of its own
        format!("spotify:artist:{id}").into()
    } else {
        uri.into()
    }
}

struct State {
    shared: Arc<Shared>,
    now: Playback,
    /// Sotto's own player is the one in use.
    local: bool,
    /// The other device in use, if any.
    device: Option<Box<str>>,
    queue: Vec<String>,
    /// Spotify plays the liked songs from a hidden playlist, each user's own.
    liked: Box<str>,
    resolved: (mpsc::UnboundedSender<Track>, mpsc::UnboundedReceiver<Track>),
    jam: Option<Jam>,
    jams: (
        mpsc::UnboundedSender<Option<Jam>>,
        mpsc::UnboundedReceiver<Option<Jam>>,
    ),
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl State {
    fn announce(&self) {
        (self.shared.emit)(Event::Playback(Box::new(self.now.clone())));
    }

    fn position(&mut self, ms: u32, playing: bool) {
        self.now.position_ms = ms;
        self.now.at = Some(Instant::now());
        self.now.playing = playing;
        self.now.loading = false;
    }

    /// Another item plays, of which only this much is known so far.
    fn plays(&mut self, uri: &str, name: &str, by: &str) {
        self.now.talking = uri.starts_with(SPOKEN);
        if *self.now.track.uri == *uri {
            return;
        }
        self.now.track = Track {
            uri: uri.into(),
            name: name.into(),
            by: by.into(),
            playable: true,
            ..Default::default()
        };
        if self.now.talking {
            (self.now.track.name, self.now.track.by) = ("Up next".into(), "DJ".into());
            self.now.can_jump = false;
        } else if !uri.is_empty() {
            self.resolve(uri);
        }
    }

    /// Sotto's own player tells what it does, sooner than Spotify does.
    fn said(&mut self, v: &Value) {
        if let Some(active) = v["is_active"].as_bool() {
            self.local = active;
            if active {
                self.device = None;
                self.now.remote = None;
            }
        }
        if v["type"] == "error" {
            log::warn!("player: {}", v["message"]);
            return;
        }
        if !self.local {
            return;
        }
        match v["type"].as_str().unwrap_or_default() {
            "playback_state" => {
                let item = &v["item"];
                let about = &item["decorations"];
                let uri = item["uri"].as_str().unwrap_or_default();
                if uri.is_empty() {
                    return;
                }
                let name = |v: &Value| {
                    v["identity"]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                };
                let by = about["creators"].as_array().into_iter().flatten();
                let by: Vec<String> = by.map(|c| name(&c["entity"]["decorations"])).collect();
                self.plays(uri, &name(about), &by.join(", "));
                let ms = about["playback"]["duration_ms"].as_u64().unwrap_or(0) as u32;
                self.now.track.ms = if self.now.talking { 0 } else { ms };
                self.now.volume = soloist::from_percent(&v["volume"]);
                self.now.quality = match v["audio_quality"]["tier"].as_str() {
                    Some("lossless") => "Lossless",
                    Some("very_high") => "Very high",
                    Some("high") => "High",
                    Some("normal") => "Normal",
                    Some("low") => "Low",
                    _ => "",
                };
                let from = &v["context"];
                if let Some(uri) = from["uri"].as_str().filter(|u| !u.is_empty()) {
                    if name(&from["decorations"]) == "Liked Songs"
                        && uri.starts_with("spotify:playlist:37i9")
                    {
                        self.liked = uri.into();
                    }
                    self.now.context = context(uri, "", &self.liked);
                }
                self.options(&v["options"]);
                let status = v["status"].as_str().unwrap_or_default();
                self.anchor(&v["position"], matches!(status, "playing" | "buffering"));
                self.now.loading = status == "buffering" && !self.now.talking;
            }
            "position_sync" => {
                let loading = self.now.loading;
                self.anchor(&v["position"], self.now.playing);
                self.now.loading = loading;
            }
            "volume_changed" => self.now.volume = soloist::from_percent(&v["volume"]),
            "options_changed" => self.options(&v["options"]),
            _ => return,
        }
        self.announce();
    }

    fn options(&mut self, options: &Value) {
        self.now.shuffle = options["shuffle"] == true;
        self.now.repeat = match options["repeat"].as_str() {
            Some("track") => 2,
            Some("context") => 1,
            _ => 0,
        };
    }

    /// Where the song is, as of a moment that has passed.
    fn anchor(&mut self, position: &Value, playing: bool) {
        let ms = position["position_ms"].as_i64().unwrap_or(0);
        let moving = position["speed"].as_f64().unwrap_or(0.0) > 0.0;
        let since = now_ms() - position["timestamp_ms"].as_i64().unwrap_or(0);
        let since = if moving { since.clamp(0, 3_600_000) } else { 0 };
        self.position((ms + since).max(0) as u32, playing);
    }

    /// What Spotify says plays, and where.
    fn cluster(&mut self, cluster: &Cluster, player: &Player) {
        let me = player.id.as_deref().unwrap_or_default();
        let active = cluster.active_device_id.as_str();
        let mut devices: Vec<Device> = cluster
            .device
            .iter()
            .filter(|(_, d)| d.can_play && !d.is_offline)
            .map(|(id, d)| Device {
                id: id.as_str().into(),
                name: d.name.as_str().into(),
                kind: format!("{:?}", d.device_type.enum_value_or_default())
                    .to_lowercase()
                    .into(),
                active: id == active,
                this: id == me,
            })
            .collect();
        devices.sort_by(|a, b| b.this.cmp(&a.this).then_with(|| a.name.cmp(&b.name)));
        (self.shared.emit)(Event::Devices(devices));

        let state = &cluster.player_state;
        self.local = !active.is_empty() && active == me;
        self.device = (!active.is_empty() && !self.local).then(|| active.into());
        log::debug!(
            "cluster: active {active}, me {me}, context {:?} {:?}, signals {:?}",
            state.context_uri,
            state.context_url,
            state.signals
        );
        // These the player itself doesn't tell, or not as fully
        if !state.context_uri.is_empty() {
            self.now.context = context(&state.context_uri, &state.context_url, &self.liked);
        }
        self.now.can_jump = state.signals.iter().any(|s| s == "jump") && !self.now.talking;
        self.show_queue(state.next_tracks.iter().map(|t| t.uri.clone()).collect());
        if self.local {
            self.now.remote = None;
            self.announce();
            return;
        }

        let device = cluster.device.get(active);
        self.now.remote = device.map(|d| d.name.as_str().into());
        self.now.quality = "";
        if let Some(d) = device {
            self.now.volume = d.volume.min(u16::MAX as u32) as u16;
        }
        let track = &state.track;
        if !track.uri.is_empty() {
            let of = |key: &str| track.metadata.get(key).map_or("", String::as_str);
            self.plays(&track.uri, of("title"), of("artist_name"));
            self.now.track.ms = if self.now.talking {
                0
            } else {
                state.duration.max(0) as u32
            };
        }
        let playing = state.is_playing && !state.is_paused && self.device.is_some();
        let since = if playing {
            (now_ms() - state.timestamp).max(0)
        } else {
            0
        };
        self.position(
            (state.position_as_of_timestamp + since).max(0) as u32,
            playing,
        );
        let options = &state.options;
        self.now.shuffle = options.shuffling_context;
        self.now.repeat = if options.repeating_track {
            2
        } else {
            u8::from(options.repeating_context)
        };
        self.announce();
    }

    fn resolve(&mut self, uri: &str) {
        let (shared, uri, tx) = (
            self.shared.clone(),
            uri.to_string(),
            self.resolved.0.clone(),
        );
        tokio::spawn(async move {
            match describe(&shared, &[uri]).await {
                Ok(mut found) => {
                    if let Some(track) = found.pop() {
                        saved(&shared, vec![track.uri.clone()]).await;
                        let _ = tx.send(track);
                    }
                }
                Err(e) => log::warn!("track details: {e}"),
            }
        });
    }

    fn track_resolved(&mut self, track: Track) {
        if self.now.track.uri != track.uri {
            return;
        }
        let ms = self.now.track.ms;
        self.now.track = track;
        if ms > 0 {
            self.now.track.ms = ms;
        }
        self.announce();
    }

    fn show_queue(&mut self, next: Vec<String>) {
        let next: Vec<String> = next
            .into_iter()
            .take_while(|uri| uri != "spotify:delimiter")
            .filter(|uri| uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:"))
            .take(PAGE)
            .collect();
        if next == self.queue {
            return;
        }
        self.queue.clone_from(&next);
        let shared = self.shared.clone();
        tokio::spawn(async move {
            match describe(&shared, &next).await {
                Ok(tracks) => (shared.emit)(Event::Queue(tracks)),
                Err(e) => log::warn!("queue: {e}"),
            }
        });
    }

    /// Runs a request in the background; what goes wrong is shown.
    fn spawn<F>(&self, work: impl FnOnce(Arc<Shared>) -> F)
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let emit = self.shared.emit.clone();
        let work = work(self.shared.clone());
        tokio::spawn(async move {
            if let Err(e) = work.await {
                emit(Event::Notice(e));
            }
        });
    }

    // ---- Jam ----

    fn in_jam(&mut self, jam: Option<Jam>) {
        if let (Some(new), Some(old)) = (&jam, &self.jam) {
            if new.older_than(old) {
                return;
            }
            if new.id == old.id {
                let came = new
                    .people
                    .iter()
                    .find(|p| !p.me && !old.people.iter().any(|o| o.id == p.id));
                if let Some(p) = came {
                    (self.shared.emit)(Event::Notice(format!("{} joined the Jam", p.name)));
                }
            }
        }
        self.jam = jam;
        (self.shared.emit)(Event::Jam(self.jam.clone()));
    }

    fn jam_news(&mut self, news: &Value) {
        let (jam, reason) = (
            &news["session"],
            news["reason"].as_str().unwrap_or_default(),
        );
        log::info!("jam: {reason}");
        let over = match reason {
            "SESSION_DELETED" => "The Jam has ended",
            "YOU_LEFT" => "",
            "YOU_WERE_KICKED" => "The host removed you from the Jam",
            "YOU_WERE_REMOVED_UNSUPPORTED_CONTENT" => {
                "You left the Jam: it plays something Spotify doesn't offer you"
            }
            _ => {
                if let Some(jam) = model::jam(jam) {
                    self.in_jam(Some(jam));
                }
                return;
            }
        };
        let Some(was) = &self.jam else { return };
        if jam["session_id"] != *was.id {
            return;
        }
        if !was.hosting && !over.is_empty() {
            (self.shared.emit)(Event::Notice(over.into()));
        }
        self.in_jam(None);
    }

    /// Looks up the Jam the user is in, which another of their devices may have started.
    fn find_jam(&self) {
        let (shared, tx) = (self.shared.clone(), self.jams.0.clone());
        tokio::spawn(async move {
            let path = "/social-connect/v2/sessions/current";
            match shared
                .api
                .find(&shared.session, Method::GET, path, None)
                .await
            {
                Ok(found) => {
                    let _ = tx.send(found.as_ref().and_then(model::jam));
                }
                Err(e) => log::warn!("jam: {e}"),
            }
        });
    }

    /// Changes the Jam; Spotify answers with what it is then.
    fn change_jam(&self, method: Method, path: String) {
        let tx = self.jams.0.clone();
        self.spawn(|s| async move {
            let body = (method != Method::DELETE).then(|| json!({}));
            let now = s.api.find(&s.session, method, &path, body).await?;
            if let Some(jam) = now.as_ref().and_then(model::jam) {
                let _ = tx.send(Some(jam));
            }
            Ok(())
        });
    }

    /// Has the Jam do something, for everyone in it. `false` outside of one.
    fn relay(&self, player: &Player, command: &Value) -> bool {
        let Some(jam) = self.jam.as_ref().filter(|j| j.relayed) else {
            return false;
        };
        let what = command["endpoint"].as_str().unwrap_or_default();
        if jam.queue_only && !jam.hosting && !["add_to_queue", "pause", "resume"].contains(&what) {
            (self.shared.emit)(Event::Notice(
                "Only the host can change what plays. You can add songs to the queue.".into(),
            ));
            return true;
        }
        let from = player
            .id
            .as_deref()
            .unwrap_or(self.shared.session.device_id());
        let path = format!(
            "/social-connect/v2/sessions/{}/commands/from/{from}",
            jam.id
        );
        let (body, tx) = (json!({ "command": command }), self.jams.0.clone());
        self.spawn(|s| async move {
            let done = s
                .api
                .find(&s.session, Method::POST, &path, Some(body))
                .await?;
            if done.is_none() {
                let _ = tx.send(None);
            }
            Ok(())
        });
        true
    }

    /// Asks a device by way of Spotify, like Spotify's own apps do.
    fn ask(&self, to: &str, command: Value) {
        let to = to.to_string();
        self.spawn(|s| async move {
            let path = format!(
                "/connect-state/v1/player/command/from/{}/to/{to}",
                s.session.device_id()
            );
            s.api
                .service(
                    &s.session,
                    Method::POST,
                    &path,
                    Some(json!({ "command": command })),
                )
                .await
                .map(drop)
        });
    }

    /// Starts something, on the device in use or else here.
    fn play(&self, player: &Player, command: Value) {
        if self.relay(player, &command) {
            return;
        }
        if let Some(to) = &self.device {
            self.ask(to, command);
        } else if let (Some(running), Some(id), Setup::Ready) =
            (&player.running, &player.id, &player.setup)
        {
            if !self.local {
                running.send("activate", soloist::no_fields());
            }
            self.ask(id, command);
        } else {
            (self.shared.emit)(Event::NeedsPlayer);
        }
    }

    /// Tells the device in use: its name for the command, or the player's and its fields.
    fn tell(&self, player: &Player, remote: Value, here: &str, fields: Value) {
        if self.relay(player, &remote) {
            return;
        }
        if let Some(to) = &self.device {
            self.ask(to, remote);
        } else if let (Some(running), Setup::Ready) = (&player.running, &player.setup) {
            running.send(here, fields);
        } else {
            (self.shared.emit)(Event::NeedsPlayer);
        }
    }

    fn command(&mut self, cmd: Cmd, player: &Player) {
        let none = soloist::no_fields;
        match cmd {
            Cmd::Play {
                context,
                track,
                shuffle,
            } => {
                let mut options = json!({});
                if let Some(track) = &track {
                    options["skip_to"] = json!({ "track_uri": track });
                }
                // The DJ has an order of its own
                if *context != *DJ {
                    let shuffle = shuffle.unwrap_or(self.now.shuffle);
                    options["player_options_override"] = json!({ "shuffling_context": shuffle });
                }
                let context = match &*context {
                    LIKED => format!("spotify:user:{}:collection", self.shared.session.username()),
                    other => other.to_string(),
                };
                let url = format!("context://{context}");
                self.play(player, json!({
                    "endpoint": "play", "context": { "uri": context, "url": url }, "options": options,
                }));
            }
            Cmd::Radio(uri) => {
                let emit = self.shared.emit.clone();
                self.spawn(|s| async move {
                    let path =
                        format!("/inspiredby-mix/v2/seed_to_playlist/{uri}?response-format=json");
                    let found = s.api.service(&s.session, Method::GET, &path, None).await?;
                    match found["mediaItems"][0]["uri"].as_str() {
                        Some(playlist) => emit(Event::Changed(format!("open:{playlist}").into())),
                        None => return Err("Spotify has no radio for this.".into()),
                    }
                    Ok(())
                });
            }
            Cmd::Toggle if self.now.playing => self.command(Cmd::Pause, player),
            Cmd::Toggle => self.command(Cmd::Resume, player),
            Cmd::Pause => self.tell(player, json!({ "endpoint": "pause" }), "pause", none()),
            Cmd::Resume => self.tell(player, json!({ "endpoint": "resume" }), "play", none()),
            Cmd::Next => self.tell(
                player,
                json!({ "endpoint": "skip_next" }),
                "skip_next",
                none(),
            ),
            Cmd::Previous => self.tell(
                player,
                json!({ "endpoint": "skip_prev" }),
                "skip_prev",
                none(),
            ),
            Cmd::Jump => {
                let target = self
                    .device
                    .as_ref()
                    .or(player.id.as_ref().filter(|_| self.local));
                if let Some(to) = target.filter(|_| self.now.can_jump) {
                    self.ask(to, json!({ "endpoint": "signal", "signal_id": "jump" }));
                }
            }
            Cmd::Seek(ms) => {
                self.position(ms, self.now.playing);
                self.announce();
                self.tell(
                    player,
                    json!({ "endpoint": "seek_to", "value": ms }),
                    "seek",
                    json!({ "position_ms": ms }),
                );
            }
            Cmd::Volume(volume) => {
                self.now.volume = volume;
                if let Some(to) = self.device.clone() {
                    self.spawn(|s| async move {
                        let path = format!(
                            "/connect-state/v1/connect/volume/from/{}/to/{to}",
                            s.session.device_id()
                        );
                        s.api
                            .service(
                                &s.session,
                                Method::PUT,
                                &path,
                                Some(json!({ "volume": volume })),
                            )
                            .await
                            .map(drop)
                    });
                } else if let Some(running) = &player.running {
                    running.send("set_volume", json!({ "volume": soloist::percent(volume) }));
                }
            }
            Cmd::Shuffle(on) => {
                self.now.shuffle = on;
                self.announce();
                let remote = json!({ "endpoint": "set_shuffling_context", "value": on });
                self.tell(player, remote, "set_shuffle", json!({ "enabled": on }));
            }
            Cmd::Repeat(mode) => {
                self.now.repeat = mode;
                self.announce();
                // The one to go off first: they exclude each other
                let mut both = [("context", mode == 1), ("track", mode == 2)];
                both.sort_by_key(|(_, on)| *on);
                for (what, on) in both {
                    let remote =
                        json!({ "endpoint": format!("set_repeating_{what}"), "value": on });
                    self.tell(
                        player,
                        remote,
                        &format!("set_repeat_{what}"),
                        json!({ "enabled": on }),
                    );
                }
            }
            Cmd::Queue(uri) => {
                if self.device.is_none() && !self.local && self.jam.is_none() {
                    return self.command(
                        Cmd::Play {
                            context: uri,
                            track: None,
                            shuffle: Some(false),
                        },
                        player,
                    );
                }
                let remote = json!({ "endpoint": "add_to_queue", "track": { "uri": uri } });
                self.tell(player, remote, "add_to_queue", json!({ "uri": uri }));
                (self.shared.emit)(Event::Notice("Added to queue".into()));
            }
            Cmd::Transfer(to) => self.spawn(|s| async move {
                s.session
                    .spclient()
                    .transfer(s.session.device_id(), &to, None)
                    .await
                    .map(drop)
                    .map_err(|e| e.to_string())
            }),
            Cmd::Open(place) => {
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    let content = open(&shared, &place).await;
                    let uris = content
                        .as_ref()
                        .ok()
                        .and_then(|c| c.tracks.as_ref())
                        .map(unknown);
                    (shared.emit)(Event::Opened(place, content.map(Box::new)));
                    saved(&shared, uris.unwrap_or_default()).await;
                });
            }
            Cmd::More { place, offset } => {
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    match more(&shared, &place, offset).await {
                        Ok(page) => {
                            let uris = unknown(&page);
                            (shared.emit)(Event::More(place, page));
                            saved(&shared, uris).await;
                        }
                        Err(e) => {
                            // An empty page lets it be asked for again
                            (shared.emit)(Event::More(
                                place,
                                TrackPage {
                                    offset,
                                    ..Default::default()
                                },
                            ));
                            (shared.emit)(Event::Notice(e));
                        }
                    }
                });
            }
            Cmd::Image(key) => {
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    let pixels = picture(&shared, &key).await;
                    (shared.emit)(Event::Image(key, pixels));
                });
            }
            Cmd::Save { uri, on } => self.spawn(|s| async move {
                let (op, variables) = if on {
                    (
                        "addToLibrary",
                        json!({ "libraryItemUris": [uri], "interactionId": null }),
                    )
                } else {
                    ("removeFromLibrary", json!({ "libraryItemUris": [uri] }))
                };
                let result = if uri.starts_with("spotify:playlist:") {
                    follow(&s, &uri, on).await
                } else if let Some(name) = uri.strip_prefix("spotify:user:") {
                    let op = if on { "followUsers" } else { "unfollowUsers" };
                    let variables = json!({ "usernames": [name] });
                    s.api.query(&s.session, op, variables).await.map(drop)
                } else {
                    s.api.query(&s.session, op, variables).await.map(drop)
                };
                if let Err(e) = result {
                    // It was shown as done already
                    (s.emit)(Event::Saved(vec![(uri, !on)]));
                    return Err(e);
                }
                let elsewhere = ["spotify:track:", "spotify:episode:", "spotify:user:"];
                if !elsewhere.iter().any(|kind| uri.starts_with(kind)) {
                    library(&s).await;
                }
                Ok(())
            }),
            Cmd::AddTo { playlist, uri } => self.spawn(|s| async move {
                add_to(&s, &playlist, &uri).await?;
                (s.emit)(Event::Notice("Added to playlist".into()));
                (s.emit)(Event::Changed(playlist));
                Ok(())
            }),
            Cmd::RemoveFrom { playlist, uid } => self.spawn(|s| async move {
                let variables = json!({ "playlistUri": playlist, "uids": [uid] });
                s.api
                    .query(&s.session, "removeFromPlaylist", variables)
                    .await?;
                (s.emit)(Event::Changed(playlist));
                Ok(())
            }),
            Cmd::Create { name, track } => self.spawn(|s| async move {
                let attributes = json!({ "values": { "name": name } });
                let ops = json!({ "ops": [{
                    "kind": "UPDATE_LIST_ATTRIBUTES",
                    "updateListAttributes": { "newAttributes": attributes },
                }] });
                let made = s
                    .api
                    .service(&s.session, Method::POST, "/playlist/v2/playlist", Some(ops))
                    .await?;
                let uri: Box<str> = made["uri"]
                    .as_str()
                    .ok_or("Spotify made no playlist.")?
                    .into();
                follow(&s, &uri, true).await?;
                if let Some(track) = track {
                    add_to(&s, &uri, &track).await?;
                }
                library(&s).await;
                (s.emit)(Event::Notice(format!("Created {name}")));
                Ok(())
            }),
            Cmd::Delete(uri) => self.spawn(|s| async move {
                follow(&s, &uri, false).await?;
                library(&s).await;
                Ok(())
            }),
            Cmd::Rename {
                playlist,
                name,
                about,
            } => self.spawn(|s| async move {
                let mut values = json!({ "name": name });
                let mut none = vec![];
                if about.is_empty() {
                    none.push("LIST_DESCRIPTION");
                } else {
                    values["description"] = json!(about);
                }
                let op = json!({
                    "kind": "UPDATE_LIST_ATTRIBUTES",
                    "updateListAttributes": { "newAttributes": { "values": values, "noValue": none } },
                });
                let id = playlist.rsplit(':').next().unwrap_or_default();
                change(&s, &format!("playlist/{id}"), op).await?;
                library(&s).await;
                (s.emit)(Event::Changed(playlist));
                Ok(())
            }),
            Cmd::Move {
                playlist,
                uid,
                before,
                shown,
            } => self.spawn(|s| async move {
                let to = match before {
                    Some(uid) => json!({ "moveType": "BEFORE_UID", "fromUid": uid }),
                    None => json!({ "moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null }),
                };
                let variables = json!({ "playlistUri": playlist, "uids": [uid], "newPosition": to });
                let done = s
                    .api
                    .query(&s.session, "moveItemsInPlaylist", variables)
                    .await;
                if done.is_err() || !shown {
                    (s.emit)(Event::Changed(playlist));
                }
                done.map(drop)
            }),
            Cmd::Arrange { playlist, before } => self.spawn(|s| async move {
                let mut mov = json!({ "items": [{ "uri": playlist }] });
                match before {
                    Some(uri) => mov["addBeforeItem"] = json!({ "uri": uri }),
                    None => mov["addLast"] = true.into(),
                }
                let done = change_library(&s, json!({ "kind": "MOV", "mov": mov })).await;
                if done.is_err() {
                    library(&s).await;
                }
                done
            }),
            Cmd::Order(order) => {
                *self.shared.order.lock().unwrap() = order;
                let shared = self.shared.clone();
                tokio::spawn(async move { library(&shared).await });
            }
            Cmd::Me => (self.shared.emit)(Event::Changed(
                format!("open:spotify:user:{}", self.shared.session.username()).into(),
            )),
            Cmd::StartJam => {
                let (Some(id), Setup::Ready) = (&player.id, &player.setup) else {
                    (self.shared.emit)(Event::Jam(None));
                    return (self.shared.emit)(Event::NeedsPlayer);
                };
                let host = self.device.as_ref().unwrap_or(id);
                let path = format!(
                    "/social-connect/v2/sessions/current_or_new?activate=true&type=REMOTE&local_device_id={host}"
                );
                let tx = self.jams.0.clone();
                self.spawn(|s| async move {
                    let made = s.api.service(&s.session, Method::GET, &path, None).await;
                    let jam = made.as_ref().ok().and_then(model::jam);
                    let none = jam.is_none();
                    let _ = tx.send(jam);
                    match made {
                        Err(e) => Err(e),
                        Ok(_) if none => Err("Spotify started no Jam.".into()),
                        Ok(_) => Ok(()),
                    }
                });
            }
            Cmd::JoinJam { link, here } => {
                let (Some(id), Setup::Ready) = (player.id.clone(), &player.setup) else {
                    return (self.shared.emit)(Event::NeedsPlayer);
                };
                let tx = self.jams.0.clone();
                self.spawn(|s| async move {
                    let token = invitation(&link).await?;
                    let body = json!({
                        "join_token": token,
                        "join_type": "deeplinking",
                        "playback_control": if here { "LISTEN_AND_CONTROL" } else { "CONTROL" },
                        "local_device_id": id,
                        "join_attempt_id": attempt(),
                        "permission_mode": "FULL",
                    });
                    let path = "/social-connect/v3/sessions/join";
                    let joined = s
                        .api
                        .find(&s.session, Method::POST, path, Some(body))
                        .await?;
                    let jam = joined
                        .as_ref()
                        .and_then(model::jam)
                        .ok_or("This Jam is over, or the link is wrong.")?;
                    (s.emit)(Event::Notice(format!("Joined {}", jam.title())));
                    let _ = tx.send(Some(jam));
                    Ok(())
                });
            }
            Cmd::LeaveJam => {
                let Some(jam) = self.jam.clone() else { return };
                let path = format!("/social-connect/v3/sessions/{}", jam.id);
                if jam.hosting {
                    self.change_jam(Method::DELETE, path);
                } else {
                    self.change_jam(Method::POST, format!("{path}/leave"));
                }
                self.in_jam(None);
            }
            Cmd::Uninvite(member) => {
                if let Some(jam) = &self.jam {
                    let path = format!("/social-connect/v3/sessions/{}/member/{member}/kick", jam.id);
                    self.change_jam(Method::POST, path);
                }
            }
            Cmd::QueueOnly(on) => {
                let on = if on { "enabled" } else { "disabled" };
                self.change_jam(
                    Method::PUT,
                    format!("/social-connect/v2/sessions/current/queue_only_mode/{on}"),
                );
            }
            Cmd::Invite => {
                let Some(token) = self.jam.as_ref().map(|j| j.token.clone()) else {
                    return;
                };
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    let link = invite(&shared, &token).await;
                    (shared.emit)(Event::Invitation(link));
                });
            }
            Cmd::Lyrics(uri) => {
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    let id = uri.rsplit(':').next().unwrap_or_default();
                    let path =
                        format!("/color-lyrics/v2/track/{id}?format=json&vocalRemoval=false");
                    // Not found is how Spotify says there are none
                    let found = shared
                        .api
                        .service(&shared.session, Method::GET, &path, None)
                        .await;
                    let lyrics = found.ok().and_then(|v| model::lyrics(&v));
                    (shared.emit)(Event::Lyrics(uri, lyrics));
                });
            }
            Cmd::Friends => {
                let shared = self.shared.clone();
                tokio::spawn(async move {
                    let path = "/presence-view/v1/buddylist";
                    let found = shared
                        .api
                        .service(&shared.session, Method::GET, path, None)
                        .await;
                    (shared.emit)(Event::Friends(found.map(|v| model::friends(&v))));
                });
            }
            Cmd::Login
            | Cmd::Logout
            | Cmd::Settings(_)
            | Cmd::GetPlayer
            | Cmd::PlayerKey(_)
            | Cmd::ChangeKey
            | Cmd::Quit => {}
        }
    }
}

/// The state of all devices, without taking part in it.
async fn current_cluster(s: &Shared) -> Option<Cluster> {
    use librespot_protocol::connect::{
        Capabilities, Device as ConnectDevice, DeviceInfo, MemberType, PutStateReason,
        PutStateRequest,
    };
    // Observers register under an ID of their own and are answered with the cluster
    let id = format!("hobs_{}", s.session.device_id());
    let request = PutStateRequest {
        member_type: MemberType::CONNECT_STATE.into(),
        put_state_reason: PutStateReason::NEW_DEVICE.into(),
        device: Some(ConnectDevice {
            device_info: Some(DeviceInfo {
                capabilities: Some(Capabilities {
                    can_be_player: false,
                    hidden: true,
                    needs_full_player_state: true,
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            })
            .into(),
            ..Default::default()
        })
        .into(),
        ..Default::default()
    };
    let mut headers = http::HeaderMap::new();
    headers.insert(
        "X-Spotify-Connection-Id",
        s.session.connection_id().parse().ok()?,
    );
    let path = format!("/connect-state/v1/devices/{id}");
    let answer = s
        .session
        .spclient()
        .request_with_protobuf(&Method::PUT, &path, Some(headers), &request)
        .await
        .inspect_err(|e| log::info!("cluster: {e}"))
        .ok()?;
    <Cluster as protobuf::Message>::parse_from_bytes(&answer).ok()
}

fn unknown(page: &TrackPage) -> Vec<Box<str>> {
    page.tracks
        .iter()
        .filter(|t| !t.saved && t.uri.starts_with("spotify:track:"))
        .map(|t| t.uri.clone())
        .collect()
}

/// Looks up which of these are saved.
async fn saved(s: &Shared, uris: Vec<Box<str>>) {
    let mut out = vec![];
    for some in uris.chunks(PAGE) {
        match s
            .api
            .query(&s.session, "areEntitiesInLibrary", json!({ "uris": some }))
            .await
        {
            Ok(data) => {
                let found = data["lookup"].as_array().into_iter().flatten();
                out.extend(
                    some.iter()
                        .cloned()
                        .zip(found.map(|f| f["data"]["saved"] == true)),
                );
            }
            Err(e) => log::warn!("saved: {e}"),
        }
    }
    if !out.is_empty() {
        (s.emit)(Event::Saved(out));
    }
}

async fn describe(s: &Shared, uris: &[String]) -> Result<Vec<Track>> {
    let of = |kind: &str| -> Vec<&String> { uris.iter().filter(|u| u.starts_with(kind)).collect() };
    let (tracks, episodes) = (of("spotify:track:"), of("spotify:episode:"));
    let mut found: Vec<Track> = vec![];
    if !tracks.is_empty() {
        let data = s
            .api
            .query(
                &s.session,
                "decorateContextTracks",
                json!({ "uris": tracks }),
            )
            .await?;
        found.extend(
            data["tracks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(model::track),
        );
    }
    if !episodes.is_empty() {
        let variables = json!({ "uris": episodes, "includeEpisodeContentRatingsV2": false });
        let data = s
            .api
            .query(&s.session, "decorateContextEpisodesOrChapters", variables)
            .await?;
        found.extend(
            data["episodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(model::track),
        );
    }
    // In the order asked for; the same track may come up more than once
    Ok(uris
        .iter()
        .filter_map(|u| found.iter().find(|t| *t.uri == **u).cloned())
        .collect())
}

async fn library(s: &Shared) {
    let order = *s.order.lock().unwrap();
    let all = match order {
        Order::Recent => listed(s, json!([]), "Recents").await,
        Order::Added => listed(s, json!([]), "Recently Added").await,
        Order::Name => listed(s, json!([]), "Alphabetical").await,
        // Spotify has this order for playlists alone: the rest comes after
        Order::Own => {
            match tokio::try_join!(
                listed(s, json!(["Playlists"]), "Custom Order"),
                listed(s, json!([]), "Recents")
            ) {
                Ok((mut all, rest)) => {
                    let more = rest
                        .into_iter()
                        .filter(|c| !all.iter().any(|a| a.uri == c.uri))
                        .collect::<Vec<_>>();
                    all.extend(more);
                    Ok(all)
                }
                Err(e) => Err(e),
            }
        }
    };
    (s.emit)(match all {
        Ok(all) => Event::Library(all),
        Err(e) => Event::Notice(e),
    });
}

async fn listed(s: &Shared, filters: Value, order: &str) -> Result<Vec<Card>> {
    let mut all = vec![];
    loop {
        let variables = json!({
            "filters": filters, "order": order, "textFilter": null,
            "features": ["LIKED_SONGS", "YOUR_EPISODES_V2"],
            "limit": 200, "offset": all.len(), "flatten": true,
            "expandedFolders": [], "folderUri": null, "includeFoldersWhenFlattening": false,
        });
        let data = s.api.query(&s.session, "libraryV3", variables).await?;
        let page = model::library(&data);
        let done = page.len() < 150 || all.len() > 3000;
        all.extend(page);
        if done {
            return Ok(all);
        }
    }
}

async fn add_to(s: &Shared, playlist: &str, uri: &str) -> Result<()> {
    let variables = json!({
        "playlistUri": playlist,
        "playlistItemUris": [uri],
        "newPosition": { "moveType": "BOTTOM_OF_PLAYLIST", "fromUid": null },
        "interactionId": null,
    });
    s.api
        .query(&s.session, "addToPlaylist", variables)
        .await
        .map(drop)
}

/// Puts a playlist into the library, or takes it out: for one's own, that deletes it.
async fn follow(s: &Shared, uri: &str, on: bool) -> Result<()> {
    let op = if on {
        let item = json!({ "uri": uri, "attributes": { "timestamp": now_ms().to_string() } });
        json!({ "kind": "ADD", "add": { "items": [item], "addFirst": true } })
    } else {
        json!({ "kind": "REM", "rem": { "items": [{ "uri": uri }], "itemsAsKey": true } })
    };
    change_library(s, op).await
}

async fn change_library(s: &Shared, op: Value) -> Result<()> {
    change(s, &format!("user/{}/rootlist", s.session.username()), op).await
}

async fn change(s: &Shared, list: &str, op: Value) -> Result<()> {
    let changes =
        json!({ "deltas": [{ "ops": [op], "info": { "source": { "client": "WEBPLAYER" } } }] });
    let path = format!("/playlist/v2/{list}/changes");
    s.api
        .service(&s.session, Method::POST, &path, Some(changes))
        .await
        .map(drop)
}

/// A new ID for each try to join a Jam.
fn attempt() -> String {
    librespot_core::SessionConfig::default().device_id
}

/// The token in a link to a Jam, which a short link only leads to.
async fn invitation(link: &str) -> Result<String> {
    if let Some(token) = model::jam_token(link) {
        return Ok(token.into());
    }
    let Some(short) = model::short_link(link) else {
        return Err("This is no link to a Jam.".into());
    };
    let page = tokio::task::spawn_blocking(move || crate::web::get(&short, "Mozilla/5.0"))
        .await
        .map_err(|e| e.to_string())??;
    model::jam_token(&String::from_utf8_lossy(&page))
        .map(Into::into)
        .ok_or("This is no link to a Jam.".into())
}

/// The link Spotify's apps share, or else the plain one.
async fn invite(s: &Shared, token: &str) -> String {
    let body = json!({
        "spotify_uri": format!("spotify:socialsession:{token}"),
        "custom_data": [
            { "key": "ssp", "value": "1" },
            { "key": "app_destination", "value": "socialsession" },
        ],
        "link_preview": {
            "title": "Join my Jam on Spotify",
            "image_url": format!("https://shareables.scdn.co/publish/socialsession/{token}"),
        },
        "utm_parameters": { "utm_medium": "share-link", "utm_source": "share-options-sheet" },
    });
    let path = "/url-dispenser/v1/generate-url";
    let made = s
        .api
        .service(&s.session, Method::POST, path, Some(body))
        .await
        .inspect_err(|e| log::warn!("short link: {e}"))
        .unwrap_or_default();
    match made["shareable_url"].as_str() {
        Some(link) => link.into(),
        None => format!("https://open.spotify.com/socialsession/{token}"),
    }
}

const FROM_WEB: &str = "INTEGRATION_WEB_PLAYER";

async fn open(s: &Shared, place: &Place) -> Result<Content> {
    let q = |op: &'static str, variables: Value| s.api.query(&s.session, op, variables);
    let mut c = Content::default();
    match place {
        Place::Settings => {}
        Place::Home => {
            let data = q("home", home_variables("", 20)).await?;
            let (title, shelves) = model::home(&data);
            (c.title, c.shelves) = (title.into(), shelves);
        }
        Place::Browse => {
            let data = q(
                "browseAll",
                json!({
                    "pagePagination": { "offset": 0, "limit": 10 },
                    "sectionPagination": { "offset": 0, "limit": 99 },
                    "browseEndUserIntegration": FROM_WEB, "includeEpisodeContentRatingsV2": false,
                }),
            )
            .await?;
            (c.title, c.grid) = ("Browse all".into(), model::categories(&data));
        }
        Place::New => {
            let data = q(
                "queryWhatsNewFeed",
                json!({
                    "offset": 0, "limit": 50, "onlyUnPlayedItems": false,
                    "includedContentTypes": [], "includeEpisodeContentRatingsV2": false,
                }),
            )
            .await?;
            let (albums, episodes) = model::whats_new(&data);
            c.title = "What's new".into();
            c.grid = albums;
            c.tracks = Some(whole(episodes));
        }
        Place::Search(term) => {
            let data = q(
                "searchDesktop",
                json!({
                    "searchTerm": term, "offset": 0, "limit": 20,
                    "numberOfTopResults": 5, "includeAudiobooks": false,
                }),
            )
            .await?;
            let found = model::search(&data);
            c.title = format!("Results for “{term}”").into();
            c.tracks = Some(whole(found.tracks));
            c.shelves = found.shelves;
        }
        Place::Uri(uri) => {
            let gone = || "Spotify doesn't have this any more.".to_string();
            let kind = uri.split(':').nth(1).unwrap_or_default();
            match kind {
                "collection" => {
                    let page = more(s, place, 0).await?;
                    c.hero = Some(Hero {
                        uri: LIKED.into(),
                        kind: "Playlist".into(),
                        title: "Liked Songs".into(),
                        sub: format!("{} songs", model::thousands(page.total as u64)).into(),
                        color: 0x5a3ec8,
                        owned: true,
                        ..Default::default()
                    });
                    c.tracks = Some(page);
                }
                "playlist" => {
                    let data = q("fetchPlaylist", playlist_variables(uri, 0)).await?;
                    let (hero, page) =
                        model::playlist(&data, &s.session.username()).ok_or_else(gone)?;
                    (c.hero, c.tracks) = (Some(hero), Some(page));
                }
                "album" => {
                    let data = q(
                        "getAlbum",
                        json!({ "uri": uri, "locale": "", "offset": 0, "limit": PAGE }),
                    )
                    .await?;
                    let (hero, page, shelves) = model::album(&data).ok_or_else(gone)?;
                    (c.hero, c.tracks, c.shelves) = (Some(hero), Some(page), shelves);
                }
                "artist" if uri.ends_with(":discography") => {
                    let artist = uri.trim_end_matches(":discography");
                    let data = q(
                        "queryArtistDiscographyAll",
                        json!({
                            "uri": artist, "offset": 0, "limit": 100, "order": "DATE_DESC",
                        }),
                    )
                    .await?;
                    (c.title, c.grid) = ("Discography".into(), model::discography(&data));
                }
                "artist" => {
                    let data = q("queryArtistOverview", json!({
                        "uri": uri, "locale": "", "preReleaseV2": false, "includeMusicVideoPreviews": false,
                    }))
                    .await?;
                    let (hero, top, shelves) = model::artist(&data).ok_or_else(gone)?;
                    (c.hero, c.tracks, c.shelves) = (Some(hero), Some(whole(top)), shelves);
                }
                "show" => {
                    let show = q(
                        "queryShowMetadataV2",
                        json!({
                            "uri": uri, "includeContentCapabilityTrait": false, "includeEpisodeContentRatingsV2": false,
                        }),
                    );
                    let (show, page) = tokio::join!(show, more(s, place, 0));
                    c.hero = Some(model::show(&show?).ok_or_else(gone)?);
                    c.tracks = Some(page?);
                }
                "user" => {
                    let name = uri.trim_start_matches("spotify:user:");
                    let at = |rest: &str| format!("/user-profile-view/v3/profile/{name}{rest}");
                    let get = |path: String| async move {
                        s.api.find(&s.session, Method::GET, &path, None).await
                    };
                    let (about, following, followers) = tokio::join!(
                        get(at("?playlist_limit=60&artist_limit=20")),
                        get(at("/following")),
                        get(at("/followers")),
                    );
                    // Who follows whom may be private
                    let or_none = |v: Result<Option<Value>>| v.ok().flatten().unwrap_or_default();
                    let (hero, shelves) = model::profile(
                        &about?.ok_or_else(gone)?,
                        &or_none(following),
                        &or_none(followers),
                    )
                    .ok_or_else(gone)?;
                    (c.hero, c.shelves) = (Some(hero), shelves);
                }
                "section" => {
                    let data = q("homeSection", home_variables(uri, 40)).await?;
                    let shelf = model::section(&data);
                    (c.title, c.grid) = (shelf.title, shelf.cards);
                }
                "page" | "genre" => {
                    let data = q("browsePage", json!({
                        "uri": uri,
                        "pagePagination": { "offset": 0, "limit": 20 },
                        "sectionPagination": { "offset": 0, "limit": 20 },
                        "browseEndUserIntegration": FROM_WEB, "includeEpisodeContentRatingsV2": false,
                    }))
                    .await?;
                    let (title, shelves) = model::category(&data);
                    (c.title, c.shelves) = (title.into(), shelves);
                }
                "songs" => {
                    let term = uri.trim_start_matches("spotify:songs:");
                    let data = q(
                        "searchTracks",
                        json!({
                            "searchTerm": term, "offset": 0, "limit": 100,
                            "numberOfTopResults": 20, "includeAudiobooks": false,
                        }),
                    )
                    .await?;
                    c.title = format!("Songs for “{term}”").into();
                    c.tracks = Some(whole(model::search(&data).tracks));
                }
                _ => return Err("Sotto can't show this.".into()),
            }
        }
    }
    Ok(c)
}

fn whole(tracks: Vec<Track>) -> TrackPage {
    TrackPage {
        offset: 0,
        total: tracks.len(),
        tracks,
    }
}

fn home_variables(section: &str, limit: usize) -> Value {
    let mut v = json!({
        "includeHomeChapterVideoCards": false, "homeEndUserIntegration": FROM_WEB,
        "timeZone": time_zone(), "sp_t": "", "sectionItemsLimit": limit,
        "includeEpisodeContentRatingsV2": false,
    });
    if section.is_empty() {
        v["facet"] = "".into();
    } else {
        v["uri"] = section.into();
        v["sectionItemsOffset"] = 0.into();
    }
    v
}

/// Home greets and recommends by the time of day.
fn time_zone() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into())
}

fn playlist_variables(uri: &str, offset: usize) -> Value {
    json!({
        "uri": uri, "offset": offset, "limit": PAGE,
        "enableWatchFeedEntrypoint": false, "includeEpisodeContentRatingsV2": false,
    })
}

async fn more(s: &Shared, place: &Place, offset: usize) -> Result<TrackPage> {
    let Place::Uri(uri) = place else {
        return Ok(TrackPage::default());
    };
    let q = |op: &'static str, variables: Value| s.api.query(&s.session, op, variables);
    let mut page = match uri.split(':').nth(1).unwrap_or_default() {
        "collection" => model::liked(&q("fetchLibraryTracks", json!({ "offset": offset, "limit": PAGE })).await?),
        "playlist" => model::playlist_tracks(&q("fetchPlaylist", playlist_variables(uri, offset)).await?),
        "album" => model::album_tracks(
            &q("queryAlbumTracks", json!({ "uri": uri, "offset": offset, "limit": PAGE })).await?,
            offset,
        ),
        "show" => model::episodes(
            &q("queryPodcastEpisodes", json!({
                "uri": uri, "offset": offset, "limit": PAGE, "includeEpisodeContentRatingsV2": false,
            }))
            .await?,
            offset,
        ),
        _ => TrackPage::default(),
    };
    page.offset = offset;
    Ok(page)
}

async fn picture(s: &Shared, key: &images::Key) -> Option<images::Pixels> {
    let file = images::file(&s.images, &key.url);
    let bytes = match std::fs::read(&file) {
        Ok(bytes) => bytes.into(),
        Err(_) => {
            let bytes = s
                .api
                .image(&s.session, &key.url)
                .await
                .inspect_err(|e| log::info!("{}: {e}", key.url))
                .ok()?;
            let _ = std::fs::write(&file, &bytes);
            bytes
        }
    };
    images::decode(&bytes, key.size, key.radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_go_by_the_names_sotto_has_for_them() {
        let name =
            |uri: &str, url: &str| context(uri, url, "spotify:playlist:37i9liked").to_string();
        assert_eq!(name("spotify:user:me:collection", ""), LIKED);
        assert_eq!(name("spotify:playlist:37i9liked", ""), LIKED);
        assert_eq!(
            name("x", "hm://lexicon-session-provider/context-resolve"),
            DJ
        );
        let popular = "spotify:list:popular-release-segments-main-roles:artist_4Z8W";
        assert_eq!(name(popular, ""), "spotify:artist:4Z8W");
        assert_eq!(name("spotify:album:a", ""), "spotify:album:a");
    }
}
