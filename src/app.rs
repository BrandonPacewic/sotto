//! The app as the user sees it: everything here runs on the main thread.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, Timer, TimerMode, VecModel};
use tokio::sync::mpsc::UnboundedSender;

#[cfg(target_os = "linux")]
use crate::bus::Media;
#[cfg(not(target_os = "linux"))]
use crate::media::Media;
use crate::{
    App as Ui, CardData, DeviceData, FriendData, HeroData, MainWindow, MenuEntry, PersonData,
    RowData,
    engine::{Cmd, Content, DJ, Event, LIKED, PAGE, Place, Playback},
    images::Key,
    list::{GRID, Kind, Line, List},
    model::{self, Card, Friend, Jam, Lyrics, Track, clock},
    platform,
    settings::{Order, Settings},
    soloist::Setup,
    update::{self, Update},
};

/// Decoded pictures kept when nothing shows them.
const PICTURES: usize = 6 << 20;
/// Pages kept to go back to without loading.
const PAGES: usize = 3;
const CARD: f32 = 156.0;
/// Room to breathe at the end of a page.
const END: f32 = 16.0;
/// How often friends are looked up while they are shown.
const FRIENDS: Duration = Duration::from_secs(60);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs on the app; later, when it is busy, as callbacks may come from inside it.
pub fn with(f: impl FnOnce(&mut App) + 'static) {
    let f = APP.with(|app| match app.try_borrow_mut() {
        Ok(mut app) => {
            if let Some(app) = app.as_mut() {
                f(app);
            }
            None
        }
        Err(_) => Some(f),
    });
    if let Some(f) = f {
        Timer::single_shot(Duration::ZERO, move || with(f));
    }
}

#[derive(Default)]
struct Pictures {
    all: HashMap<Key, (Image, usize)>,
    pending: HashSet<Key>,
    missing: HashSet<Key>,
    used: VecDeque<Key>,
    bytes: usize,
}

impl Pictures {
    fn clear(&mut self) {
        *self = Self {
            pending: std::mem::take(&mut self.pending),
            ..Self::default()
        };
    }

    fn insert(&mut self, key: Key, image: Image) {
        let size = key.size as usize * key.size as usize * 4;
        self.bytes += size;
        self.used.push_back(key.clone());
        self.all.insert(key, (image, size));
        while self.bytes > PICTURES && self.used.len() > 1 {
            if let Some((_, size)) = self.used.pop_front().and_then(|k| self.all.remove(&k)) {
                self.bytes -= size;
            }
        }
    }
}

struct Page {
    place: Place,
    content: Content,
    tracks: Vec<Option<Track>>,
    asked: HashSet<usize>,
    offset: f32,
}

pub struct App {
    engine: Option<JoinHandle<()>>,
    window: Option<MainWindow>,
    tx: UnboundedSender<Cmd>,
    settings: Settings,
    settings_file: PathBuf,
    cache: PathBuf,
    update: Update,
    /// Quitting to start again as the new version.
    again: bool,
    looked: Option<Instant>,
    media: Option<Media>,

    page: Option<Page>,
    /// What is shown, or about to be.
    place: Place,
    failure: String,
    back: Vec<(Place, f32)>,
    forward: Vec<(Place, f32)>,
    kept: Vec<Page>,
    /// Where to scroll once the page is there.
    restore: f32,
    width: f32,
    list: List,

    library: Vec<Card>,
    filter: i32,
    side: List,
    side_cards: Vec<usize>,

    now: Playback,
    queue: Vec<Track>,
    queue_list: List,
    saved: HashMap<Box<str>, bool>,
    unmute: u16,

    panel: &'static str,
    lyrics: Option<(Box<str>, Option<Lyrics>)>,
    jam: Option<Jam>,
    jam_busy: bool,
    friends: Result<Vec<Friend>, String>,
    friends_timer: Timer,
    stage: i32,
    player: Setup,
    /// The set-up was offered since the app started.
    offered: bool,
    /// Looks for the key in the clipboard while that is asked for.
    watch: Timer,
    /// What the clipboard held before.
    clipboard: String,
    menu_for: Option<Target>,

    pictures: Pictures,
    visible: bool,
    tick: Timer,
    toast: Timer,
    typing: Timer,
    tidy: Timer,
}

/// What a menu is about.
#[derive(Clone)]
enum Target {
    Track(Box<Track>, bool),
    Card(Card),
    Sort,
}

pub fn start(
    tx: UnboundedSender<Cmd>,
    engine: JoinHandle<()>,
    settings: Settings,
    settings_file: PathBuf,
    cache: PathBuf,
) {
    let app = App {
        engine: Some(engine),
        window: None,
        tx,
        media: None,
        settings,
        settings_file,
        cache,
        update: Update::default(),
        again: false,
        looked: None,
        page: None,
        place: Place::Home,
        failure: String::new(),
        back: vec![],
        forward: vec![],
        kept: vec![],
        restore: 0.0,
        width: 0.0,
        list: List::new(),
        library: vec![],
        filter: 0,
        side: List::new(),
        side_cards: vec![],
        now: Playback::default(),
        queue: vec![],
        queue_list: List::new(),
        saved: HashMap::new(),
        unmute: 0,
        panel: "",
        lyrics: None,
        jam: None,
        jam_busy: false,
        friends: Err("Loading…".into()),
        friends_timer: Timer::default(),
        stage: 0,
        player: Setup::Starting,
        offered: false,
        watch: Timer::default(),
        clipboard: String::new(),
        menu_for: None,
        pictures: Pictures::default(),
        visible: false,
        tick: Timer::default(),
        toast: Timer::default(),
        typing: Timer::default(),
        tidy: Timer::default(),
    };
    APP.with(|a| *a.borrow_mut() = Some(app));
    with(App::show);
}

/// Ends the app, and the player with it. A second call does nothing.
pub fn finish() {
    let app = APP.with(|a| a.borrow_mut().take());
    if let Some(mut app) = app {
        app.remember_size();
        app.settings.save(&app.settings_file);
        app.send(Cmd::Quit);
        if let Some(engine) = app.engine.take() {
            let _ = engine.join();
        }
        if let Update::Ready(ready) = &app.update
            && (app.settings.updates || app.again)
            && let Err(e) = update::install(ready, app.again)
        {
            log::warn!("update: {e}");
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn rgb(c: u32) -> Color {
    if c == 0 {
        Color::default()
    } else {
        Color::from_argb_encoded(0xff00_0000 | c)
    }
}

fn place_name(place: &Place) -> &'static str {
    match place {
        Place::Home => "home",
        Place::Browse => "browse",
        Place::New => "new",
        Place::Settings => "settings",
        Place::Search(_) => "search",
        Place::Uri(_) => "page",
    }
}

/// A Spotify link or URI, as people paste it into the search field.
pub fn link(text: &str) -> Option<String> {
    let text = text.trim();
    const KINDS: [&str; 5] = ["track", "album", "artist", "playlist", "show"];
    let known = |kind: &str, id: &str| {
        let plain = id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        plain && !id.is_empty() && (kind == "user" || KINDS.contains(&kind) && id.len() == 22)
    };
    if let Some(rest) = text.strip_prefix("spotify:") {
        let mut parts = rest.split(':');
        let (kind, id) = (parts.next()?, parts.next()?);
        return (known(kind, id) && parts.next().is_none()).then(|| text.to_string());
    }
    let (_, path) = text.split_once("open.spotify.com/")?;
    let mut parts = path.split(['?', '#']).next()?.split('/');
    let mut kind = parts.next()?;
    if kind.starts_with("intl-") {
        kind = parts.next()?;
    }
    let id = parts.next()?;
    known(kind, id).then(|| format!("spotify:{kind}:{id}"))
}

fn web_address(uri: &str) -> String {
    let path: Vec<&str> = uri.split(':').skip(1).collect();
    format!("https://open.spotify.com/{}", path.join("/"))
}

impl App {
    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    fn ui(&self) -> Option<Ui<'_>> {
        self.window.as_ref().map(MainWindow::global::<Ui>)
    }

    fn scale(&self) -> f32 {
        self.window
            .as_ref()
            .map_or(1.0, |w| w.window().scale_factor())
    }

    // ---- the window ----

    pub fn show(&mut self) {
        if let Some(window) = &self.window {
            platform::to_front(window.window());
            return;
        }
        let window = match MainWindow::new() {
            Ok(w) => w,
            Err(e) => {
                log::error!("no window: {e}");
                let _ = slint::quit_event_loop();
                return;
            }
        };
        window.set_start_width((self.settings.width / 2.0).round() * 2.0);
        window.set_start_height(self.settings.height);
        let ui = window.global::<Ui>();
        ui.set_mac(cfg!(target_os = "macos"));
        ui.set_linux(cfg!(target_os = "linux"));
        ui.set_version(env!("CARGO_PKG_VERSION").into());
        ui.on_act(|what, arg, n| with(move |a| a.act(&what, &arg, n)));
        ui.on_scrolled(|which, y| with(move |a| a.scrolled(&which, y)));
        ui.on_resized(|w, h| with(move |a| a.resized(w, h)));
        ui.on_set_volume(|v| with(move |a| a.volume(v)));
        ui.on_seek(|v| {
            with(move |a| {
                let ms = (v * a.now.track.ms as f32) as u32;
                a.send(Cmd::Seek(ms));
            });
        });
        ui.on_open_menu(|what, i, x, y| with(move |a| a.open_menu(&what, i, x, y)));
        ui.on_pick(|id| with(move |a| a.pick(&id)));
        ui.on_set(|name, v| with(move |a| a.set(&name, v)));
        ui.on_move(|list, from, to| with(move |a| a.moved(&list, from as usize, to as usize)));
        let weak = window.as_weak();
        ui.on_clock(move |part| {
            let ms = weak
                .upgrade()
                .map_or(0, |w| w.global::<Ui>().get_length_ms());
            clock((part * ms as f32) as u32).into()
        });
        ui.set_rows(self.list.rows.clone().into());
        ui.set_library(self.side.rows.clone().into());
        ui.set_queue(self.queue_list.rows.clone().into());

        window.window().on_close_requested(|| {
            Timer::single_shot(Duration::ZERO, || with(App::closed));
            slint::CloseRequestResponse::KeepWindowShown
        });
        platform::watch(window.window(), |visible| with(move |a| a.seen(visible)));
        if let Some((x, y)) = self.settings.place {
            window
                .window()
                .set_position(slint::PhysicalPosition::new(x, y));
        }
        if let Err(e) = window.show() {
            log::error!("no window: {e}");
            let _ = slint::quit_event_loop();
            return;
        }
        window.invoke_focus_keys();
        // The screen it was on may be gone
        Timer::single_shot(Duration::from_millis(100), || {
            with(|a| {
                if let Some(w) = &a.window {
                    platform::on_screen(w.window());
                }
            });
        });
        // What was told while the window was made came before there was anyone to listen
        (self.width, self.list.view) = (window.get_page_width(), window.get_page_height());
        self.window = Some(window);
        self.visible = true;
        if self.media.is_none() {
            self.media = Media::new(self.tx.clone());
        }
        self.show_stage(None);
        self.show_settings();
        self.show_player();
        self.show_update();
        self.look_for_update(false);
        self.show_library();
        self.show_panel();
        self.show_people();
        self.show_playback();
        self.show_page();
        if self.page.is_none() && self.stage == 3 {
            self.load();
        }
    }

    fn remember_size(&mut self) {
        if let Some(w) = &self.window {
            let size = w.window().size().to_logical(w.window().scale_factor());
            if size.width > 100.0 && size.height > 100.0 {
                (self.settings.width, self.settings.height) = (size.width, size.height);
                let at = w.window().position();
                // A minimised window is far off every screen on Windows
                if !w.window().is_minimized() {
                    self.settings.place = Some((at.x, at.y));
                }
            }
        }
    }

    fn closed(&mut self) {
        self.remember_size();
        self.settings.save(&self.settings_file);
        if !self.settings.background || self.stage == 1 {
            let _ = slint::quit_event_loop();
            return;
        }
        // Without its window the app is only a player: let go of all that is for showing
        platform::pool(|| {
            if let Some(window) = self.window.take() {
                let _ = window.hide();
            }
        });
        self.visible = false;
        self.tick.stop();
        self.friends_timer.stop();
        if let Some(page) = &self.page {
            self.restore = page.offset;
        }
        self.page = None;
        self.kept = vec![];
        self.pictures = Pictures::default();
        self.lyrics = None;
        self.list = List::new();
        self.side = List::new();
        self.queue_list = List::new();
        self.width = 0.0;
        self.tidy_soon();
    }

    /// The window came into view, or is covered or minimised: then nothing needs drawing.
    fn seen(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        self.progress();
        self.watch_friends();
        if visible {
            self.look_for_update(false);
        }
    }

    fn resized(&mut self, w: f32, h: f32) {
        // A window that comes or goes has no size for a moment
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        self.list.view = h;
        if (self.width - w).abs() > 0.5 {
            self.width = w;
            let offset = self.list.offset;
            self.lay_out();
            self.list.offset = offset;
        }
        self.fill_page(false);
    }

    fn scrolled(&mut self, which: &str, y: f32) {
        let height = |w: &MainWindow| w.window().size().height as f32 / w.window().scale_factor();
        let view = self.window.as_ref().map_or(800.0, height);
        match which {
            "page" => {
                self.list.offset = y;
                if let Some(page) = &mut self.page {
                    page.offset = y;
                }
                self.fill_page(false);
            }
            "library" => {
                (self.side.offset, self.side.view) = (y, view);
                self.fill_library(false);
            }
            _ => {
                (self.queue_list.offset, self.queue_list.view) = (y, view);
                self.fill_queue(false);
            }
        }
    }

    /// Gives memory back once things are quiet.
    fn tidy_soon(&self) {
        self.tidy.start(
            TimerMode::SingleShot,
            Duration::from_secs(3),
            platform::release_memory,
        );
    }

    // ---- pages ----

    fn load(&mut self) {
        self.failure.clear();
        if self.place != Place::Settings {
            self.send(Cmd::Open(self.place.clone()));
        }
        self.show_page();
    }

    fn keep_page(&mut self) {
        if let Some(page) = self.page.take() {
            self.kept.retain(|p| p.place != page.place);
            self.kept.push(page);
            if self.kept.len() > PAGES {
                self.kept.remove(0);
            }
        }
    }

    fn go(&mut self, place: Place) {
        if place == self.place && self.failure.is_empty() {
            self.scroll_to(0.0);
            return;
        }
        let at = self.page.as_ref().map_or(0.0, |p| p.offset);
        // One step of history for a search, however often it was refined
        let refined = matches!((&self.place, &place), (Place::Search(_), Place::Search(_)));
        if !refined {
            self.back.push((self.place.clone(), at));
            if self.back.len() > 50 {
                self.back.remove(0);
            }
        }
        self.forward.clear();
        self.arrive(place, 0.0);
    }

    fn arrive(&mut self, place: Place, offset: f32) {
        self.keep_page();
        if matches!(self.place, Place::Search(_))
            && !matches!(place, Place::Search(_))
            && let Some(w) = &self.window
        {
            w.invoke_set_search("".into());
            // The keyboard is for the player again, not for the field
            w.invoke_focus_keys();
        }
        self.place = place;
        self.restore = offset;
        self.failure.clear();
        if let Some(i) = self.kept.iter().position(|p| p.place == self.place) {
            let page = self.kept.remove(i);
            self.page = Some(page);
            self.show_page();
        } else {
            self.load();
        }
        self.tidy_soon();
    }

    fn step(&mut self, back: bool) {
        let at = self.page.as_ref().map_or(0.0, |p| p.offset);
        let here = (self.place.clone(), at);
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        if let Some((place, offset)) = from.pop() {
            to.push(here);
            self.arrive(place, offset);
        }
    }

    fn scroll_to(&mut self, y: f32) {
        self.list.offset = y;
        if let Some(page) = &mut self.page {
            page.offset = y;
        }
        if let Some(w) = &self.window {
            w.invoke_scroll_to(y);
        }
        self.fill_page(false);
    }

    fn opened(&mut self, place: Place, result: Result<Box<Content>, String>) {
        if place != self.place {
            return;
        }
        match result {
            Ok(mut content) => {
                let mut tracks = vec![];
                let mut asked = HashSet::new();
                if let Some(page) = content.tracks.take() {
                    asked.insert(0);
                    tracks = page.tracks.into_iter().map(Some).collect();
                    tracks.resize(page.total.max(tracks.len()), None);
                }
                // Shown again after a change: stay where the user was
                let offset = match &self.page {
                    Some(p) if p.place == place => p.offset,
                    _ => self.restore,
                };
                self.restore = offset;
                self.page = Some(Page {
                    place,
                    content: *content,
                    tracks,
                    asked,
                    offset,
                });
                self.failure.clear();
            }
            Err(e) if self.page.as_ref().is_some_and(|p| p.place == place) => self.notice(&e),
            Err(e) => self.failure = e,
        }
        self.show_page();
        self.tidy_soon();
    }

    fn more(&mut self, place: &Place, page: crate::model::TrackPage) {
        let Some(here) = self.page.as_mut().filter(|p| p.place == *place) else {
            return;
        };
        if page.tracks.is_empty() {
            here.asked.remove(&(page.offset / PAGE));
            return;
        }
        // Albums don't repeat what their tracks have in common
        let album = here
            .content
            .hero
            .as_ref()
            .filter(|h| h.uri.starts_with("spotify:album:"))
            .and(here.tracks.first().cloned().flatten());
        for (i, mut track) in page.tracks.into_iter().enumerate() {
            if let Some(a) = &album {
                track.image = a.image.clone();
                track.album = a.album.clone();
                track.album_uri = a.album_uri.clone();
            }
            if let Some(place) = here.tracks.get_mut(page.offset + i) {
                *place = Some(track);
            }
        }
        self.list.invalidate();
        self.fill_page(false);
    }

    /// Everything about the page except the rows themselves.
    fn show_page(&mut self) {
        let here = self.page.as_ref().is_some_and(|p| p.place == self.place);
        let Some(ui) = self.ui() else { return };
        ui.set_place(place_name(&self.place).into());
        ui.set_can_back(!self.back.is_empty());
        ui.set_can_forward(!self.forward.is_empty());
        ui.set_busy(
            !here && self.failure.is_empty() && self.place != Place::Settings && self.stage == 3,
        );
        ui.set_failure(self.failure.as_str().into());
        self.lay_out();
        let (offset, height) = (self.restore, self.list.height());
        let offset = offset.min((height + END - self.list.view).max(0.0));
        self.scroll_to(offset);
        self.show_hero();
    }

    fn show_hero(&mut self) {
        let Some(hero) = self.page.as_ref().and_then(|p| p.content.hero.clone()) else {
            return;
        };
        let round = person(&hero.uri);
        let (img, _) = self.picture(&hero.image, 168.0, if round { 84.0 } else { 8.0 });
        let Some(ui) = self.ui() else { return };
        ui.set_hero(HeroData {
            kind: hero.kind.as_ref().into(),
            title: hero.title.as_ref().into(),
            sub: hero.sub.as_ref().into(),
            about: hero.about.as_ref().into(),
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            round,
            glyph: if &*hero.uri == LIKED {
                1
            } else if round {
                2
            } else {
                0
            },
            tint: rgb(if hero.color == 0 {
                0x3a3d44
            } else {
                hero.color
            }),
            saved: hero.saved,
            owned: hero.owned,
            playing: self.is_context(&hero.uri),
            uri: hero.uri.as_ref().into(),
        });
    }

    /// Whether what plays comes from here.
    fn is_context(&self, uri: &str) -> bool {
        let c = &*self.now.context;
        !uri.is_empty() && (c == uri || (uri == LIKED && c.ends_with(":collection")))
    }

    fn lay_out(&mut self) {
        self.list.clear();
        let Some(page) = self.page.as_ref().filter(|p| p.place == self.place) else {
            self.set_total();
            return;
        };
        let (c, list) = (&page.content, &mut self.list);
        let heading = |text: &str, uri: &str| Kind::Heading {
            text: text.into(),
            uri: uri.into(),
            page: false,
        };
        // Cards sit 16 from the edge, at least 8 apart, and share out what is left
        let room = (self.width - 32.0).max(CARD);
        let columns = (((room + 8.0) / (CARD + 8.0)) as usize).max(1);
        let stride = if columns > 1 {
            (room - CARD) / (columns - 1) as f32
        } else {
            CARD
        };
        let cards = |list: &mut List, shelf: usize, n: usize, rows: usize| {
            let mut from = 0;
            for _ in 0..rows {
                if from >= n {
                    break;
                }
                let to = (from + columns).min(n);
                list.push(
                    Kind::Cards {
                        shelf,
                        from,
                        to,
                        stride,
                    },
                    216.0,
                );
                from = to;
            }
        };

        let artist = c
            .hero
            .as_ref()
            .is_some_and(|h| h.uri.starts_with("spotify:artist:"));
        match &c.hero {
            Some(_) => list.push(Kind::Hero, 216.0),
            None if !c.title.is_empty() => list.push(
                Kind::Heading {
                    text: c.title.clone(),
                    uri: "".into(),
                    page: true,
                },
                48.0,
            ),
            None => {}
        }
        cards(list, GRID, c.grid.len(), usize::MAX);
        if !page.tracks.is_empty() {
            let episodes = page
                .tracks
                .iter()
                .flatten()
                .next()
                .is_some_and(Track::is_episode);
            let mut n = page.tracks.len();
            if artist {
                list.push(heading("Popular", ""), 52.0);
                n = n.min(10);
            } else if let Place::Search(term) = &page.place {
                n = n.min(6);
                list.push(heading("Songs", &format!("spotify:songs:{term}")), 52.0);
            } else if episodes && c.hero.is_none() {
                list.push(heading("Episodes", ""), 52.0);
            }
            for i in 0..n {
                if episodes {
                    list.push(Kind::Episode(i), 88.0);
                } else {
                    list.push(Kind::Track(i), 52.0);
                }
            }
        }
        for (i, shelf) in c.shelves.iter().enumerate() {
            if !shelf.title.is_empty() {
                list.push(heading(&shelf.title, &shelf.uri), 52.0);
            }
            // What has no page of its own is shown in full
            let rows = if shelf.uri.is_empty() { 3 } else { 1 };
            cards(list, i, shelf.cards.len(), rows);
        }
        if page.tracks.is_empty()
            && c.grid.is_empty()
            && c.shelves.is_empty()
            && !c.hero.as_ref().is_some_and(|h| &*h.kind == "Profile")
        {
            list.push(heading("Nothing here yet", ""), 52.0);
        }
        self.set_total();
    }

    /// The songs on the page can be put in another order.
    fn movable(&self) -> bool {
        self.page.as_ref().is_some_and(|p| {
            p.content
                .hero
                .as_ref()
                .is_some_and(|h| h.editable && h.uri.starts_with("spotify:playlist:"))
        })
    }

    fn set_total(&self) {
        if let Some(ui) = self.ui() {
            let song = |l: &&Line| matches!(l.kind, Kind::Track(_));
            let songs = self.list.lines.iter().filter(song).count();
            let first = self.list.lines.iter().find(song).map_or(0.0, |l| l.y);
            ui.set_movable(if self.movable() { songs as i32 } else { 0 });
            ui.set_movable_y(first);
            ui.set_total(self.list.height() + END);
        }
    }

    fn fill_page(&mut self, pictures: bool) {
        if self.width == 0.0 || self.window.is_none() {
            return;
        }
        // Ask for the songs in view that are not loaded
        if let Some(page) = &mut self.page {
            let missing: Vec<usize> = self.list.lines[self.list.range()]
                .iter()
                .filter_map(|l| match l.kind {
                    Kind::Track(i) | Kind::Episode(i) if page.tracks[i].is_none() => Some(i / PAGE),
                    _ => None,
                })
                .filter(|p| page.asked.insert(*p))
                .collect();
            let place = page.place.clone();
            for p in missing {
                self.send(Cmd::More {
                    place: place.clone(),
                    offset: p * PAGE,
                });
            }
        }
        let mut list = std::mem::replace(&mut self.list, List::new());
        list.update(pictures, |line| self.row(line));
        self.list = list;
    }

    fn row(&mut self, line: &Line) -> (RowData, bool) {
        match &line.kind {
            Kind::Hero => (
                RowData {
                    kind: 1,
                    ..Default::default()
                },
                false,
            ),
            Kind::Heading { text, uri, page } => (
                RowData {
                    kind: 2,
                    index: i32::from(!page),
                    title: text.as_ref().into(),
                    uri: uri.as_ref().into(),
                    more: !uri.is_empty(),
                    ..Default::default()
                },
                false,
            ),
            Kind::Cards {
                shelf,
                from,
                to,
                stride,
            } => {
                let Some(page) = &self.page else {
                    return Default::default();
                };
                let all = match *shelf {
                    GRID => &page.content.grid,
                    i => &page.content.shelves[i].cards,
                };
                let some = all[*from..*to].to_vec();
                let mut waiting = false;
                let cards: Vec<CardData> =
                    some.iter().map(|c| self.card(c, &mut waiting)).collect();
                (
                    RowData {
                        kind: 3,
                        progress: *stride,
                        cards: ModelRc::new(VecModel::from(cards)),
                        ..Default::default()
                    },
                    waiting,
                )
            }
            Kind::Track(i) | Kind::Episode(i) => {
                let track = self.page.as_ref().and_then(|p| p.tracks[*i].clone());
                let (mut row, waiting) = self.track_row(track.as_ref(), *i);
                if let Kind::Episode(_) = line.kind {
                    row.kind = 5;
                }
                (row, waiting)
            }
            Kind::Entry(i) => {
                let Some(c) = self.side_cards.get(*i).map(|i| self.library[*i].clone()) else {
                    return Default::default();
                };
                let round = c.round();
                let (img, waiting) = self.picture(&c.image, 40.0, if round { 20.0 } else { 4.0 });
                (
                    RowData {
                        kind: 7,
                        index: *i as i32,
                        uri: c.uri.as_ref().into(),
                        title: c.title.as_ref().into(),
                        sub: c.sub.as_ref().into(),
                        has_img: img.is_some(),
                        img: img.unwrap_or_default(),
                        round,
                        glyph: glyph(&c),
                        active: self.is_context(&c.uri),
                        ..Default::default()
                    },
                    waiting,
                )
            }
        }
    }

    fn card(&mut self, c: &Card, waiting: &mut bool) -> CardData {
        let round = c.round();
        let (img, wait) = self.picture(&c.image, 140.0, if round { 70.0 } else { 6.0 });
        *waiting |= wait;
        CardData {
            uri: c.uri.as_ref().into(),
            title: c.title.as_ref().into(),
            sub: c.sub.as_ref().into(),
            has_img: img.is_some(),
            img: img.unwrap_or_default(),
            round,
            tint: rgb(c.color),
            glyph: glyph(c),
            plays: glyph(c) != 3 && !c.uri.starts_with("spotify:user:"),
        }
    }

    fn track_row(&mut self, track: Option<&Track>, index: usize) -> (RowData, bool) {
        let mut row = RowData {
            kind: 4,
            index: index as i32,
            num: slint::format!("{}", index + 1),
            playable: true,
            ..Default::default()
        };
        let Some(t) = track else { return (row, false) };
        let size = if t.is_episode() { 64.0 } else { 40.0 };
        let (img, waiting) = self.picture(&t.image, size, 4.0);
        row.uri = t.uri.as_ref().into();
        row.title = t.name.as_ref().into();
        row.sub = t.by.as_ref().into();
        row.album = t.album.as_ref().into();
        row.note = t.note.as_ref().into();
        row.has_img = img.is_some();
        row.img = img.unwrap_or_default();
        row.explicit = t.explicit;
        row.playable = t.playable;
        row.saved = self.is_saved(t);
        row.active = !t.uri.is_empty() && t.uri == self.now.track.uri;
        if t.is_episode() {
            row.progress = t.played_ms as f32 / t.ms.max(1) as f32;
            let left = t.ms - t.played_ms.min(t.ms);
            let minutes = if left == 0 { t.ms } else { left }.div_ceil(60_000);
            row.time = match (minutes / 60, minutes % 60) {
                (0, m) => slint::format!("{m} min"),
                (h, 0) => slint::format!("{h} hr"),
                (h, m) => slint::format!("{h} hr {m} min"),
            };
        } else if t.ms > 0 {
            row.time = clock(t.ms).into();
        }
        (row, waiting)
    }

    fn is_saved(&self, t: &Track) -> bool {
        self.saved.get(&t.uri).copied().unwrap_or(t.saved)
    }

    /// A picture at a size in logical pixels, and whether it is still to come.
    fn picture(&mut self, url: &str, size: f32, radius: f32) -> (Option<Image>, bool) {
        if url.is_empty() {
            return (None, false);
        }
        let scale = self.scale();
        let key = Key {
            url: url.into(),
            size: (size * scale).round() as u16,
            radius: (radius * scale).round() as u16,
        };
        if let Some((image, _)) = self.pictures.all.get(&key) {
            return (Some(image.clone()), false);
        }
        if self.pictures.missing.contains(&key) {
            return (None, false);
        }
        if self.pictures.pending.insert(key.clone()) {
            self.send(Cmd::Image(key));
        }
        (None, true)
    }

    fn refresh_rows(&mut self) {
        self.list.invalidate();
        self.side.invalidate();
        self.queue_list.invalidate();
        self.fill_page(false);
        self.fill_library(false);
        self.fill_queue(false);
    }

    // ---- library, queue, panel ----

    fn show_library(&mut self) {
        let kinds = [
            "",
            "spotify:playlist:",
            "spotify:album:",
            "spotify:artist:",
            "spotify:show:",
        ];
        let kind = kinds[self.filter.clamp(0, 4) as usize];
        self.side_cards = self
            .library
            .iter()
            .enumerate()
            .filter(|(_, c)| c.uri.starts_with(kind) || (self.filter == 1 && &*c.uri == LIKED))
            .map(|(i, _)| i)
            .collect();
        self.side.clear();
        for i in 0..self.side_cards.len() {
            self.side.push(Kind::Entry(i), 52.0);
        }
        if let Some(ui) = self.ui() {
            // Only playlists have an order of the user's own, and they come first then
            let own = self.settings.order == Order::Own && self.filter <= 1;
            let playlists = self
                .side_cards
                .iter()
                .take_while(|i| arranged(&self.library[**i]));
            ui.set_arrangeable(if own { playlists.count() as i32 } else { 0 });
            ui.set_filter(self.filter);
            ui.set_library_total(self.side.height());
        }
        self.fill_library(false);
    }

    fn fill_library(&mut self, pictures: bool) {
        if self.window.is_none() {
            return;
        }
        let mut list = std::mem::replace(&mut self.side, List::new());
        list.update(pictures, |line| self.row(line));
        self.side = list;
    }

    fn show_queue(&mut self) {
        self.queue_list.clear();
        for i in 0..self.queue.len() {
            self.queue_list.push(Kind::Track(i), 52.0);
        }
        if let Some(ui) = self.ui() {
            ui.set_queue_total(self.queue_list.height());
        }
        self.fill_queue(false);
    }

    fn fill_queue(&mut self, pictures: bool) {
        if self.window.is_none() || self.panel != "queue" {
            return;
        }
        let mut list = std::mem::replace(&mut self.queue_list, List::new());
        list.update(pictures, |line| {
            let Kind::Track(i) = line.kind else {
                return Default::default();
            };
            let track = self.queue.get(i).cloned();
            self.track_row(track.as_ref(), i)
        });
        self.queue_list = list;
    }

    fn show_panel(&mut self) {
        if let Some(ui) = self.ui() {
            ui.set_panel(self.panel.into());
        }
        match self.panel {
            "queue" => self.show_queue(),
            "lyrics" => self.show_lyrics(),
            "friends" => self.show_people(),
            _ => {}
        }
        self.watch_friends();
        self.progress();
    }

    fn show_lyrics(&mut self) {
        if self.panel != "lyrics" {
            self.lyrics = None;
            return;
        }
        let uri = self.now.track.uri.clone();
        let mut lines: Vec<SharedString> = vec![];
        let mut synced = false;
        let note = match &self.lyrics {
            _ if uri.is_empty() => "Play a song to see its lyrics.".to_string(),
            Some((of, Some(l))) if *of == uri => {
                lines = l.lines.iter().map(|(_, t)| t.as_ref().into()).collect();
                synced = l.synced;
                match (&*l.provider, l.synced) {
                    ("", _) => String::new(),
                    (p, true) => format!("Lyrics by {p}"),
                    (p, false) => format!("Lyrics by {p}, not synced"),
                }
            }
            Some((of, None)) if *of == uri => "No lyrics for this one.".to_string(),
            _ => {
                if uri.starts_with("spotify:track:") {
                    self.send(Cmd::Lyrics(uri.clone()));
                    "Loading…".to_string()
                } else {
                    "No lyrics for this one.".to_string()
                }
            }
        };
        if let Some(ui) = self.ui() {
            ui.set_line(-1);
            ui.set_synced(synced);
            ui.set_lyrics(ModelRc::new(VecModel::from(lines)));
            ui.set_lyrics_note(note.as_str().into());
        }
        self.progress();
    }

    // ---- friends ----

    /// Friends' songs go on changing: looked up now and then, while somebody looks.
    fn watch_friends(&self) {
        if self.panel != "friends" || !self.visible || self.stage != 3 {
            self.friends_timer.stop();
            return;
        }
        self.send(Cmd::Friends);
        self.friends_timer.start(TimerMode::Repeated, FRIENDS, || {
            with(|a| a.send(Cmd::Friends))
        });
    }

    fn show_people(&mut self) {
        let jam = self.jam.clone();
        if let Some(ui) = self.ui() {
            ui.set_jam(jam.as_ref().map(Jam::title).unwrap_or_default().into());
            ui.set_jam_busy(self.jam_busy);
            ui.set_jam_hosting(jam.as_ref().is_some_and(|j| j.hosting));
            ui.set_jam_queue_only(jam.as_ref().is_some_and(|j| j.queue_only));
        }
        if self.window.is_none() || self.panel != "friends" {
            return;
        }
        let hosting = jam.as_ref().is_some_and(|j| j.hosting);
        let people: Vec<PersonData> = jam
            .iter()
            .flat_map(|j| &j.people)
            .map(|p| {
                let (img, _) = self.picture(&p.image, 32.0, 16.0);
                PersonData {
                    id: p.id.as_ref().into(),
                    user: p.uri.as_ref().into(),
                    name: p.name.as_ref().into(),
                    tag: match (p.host, p.me) {
                        (true, true) => "You, the host",
                        (true, false) => "Host",
                        (false, true) => "You",
                        _ => "",
                    }
                    .into(),
                    has_img: img.is_some(),
                    img: img.unwrap_or_default(),
                    removable: hosting && !p.me,
                }
            })
            .collect();
        let note = match &self.friends {
            Ok(f) if f.is_empty() => {
                "Nobody is sharing what they listen to. Search for friends by name and follow them: who shares it shows up here."
            }
            Ok(_) => "",
            Err(e) => e,
        };
        let note: SharedString = note.into();
        let now = now_ms();
        let friends: Vec<FriendData> = self
            .friends
            .clone()
            .unwrap_or_default()
            .iter()
            .map(|f| {
                let (img, _) = self.picture(&f.image, 32.0, 16.0);
                FriendData {
                    name: f.name.as_ref().into(),
                    user: f.uri.as_ref().into(),
                    has_img: img.is_some(),
                    img: img.unwrap_or_default(),
                    track: f.track.as_ref().into(),
                    uri: f.track_uri.as_ref().into(),
                    time: match now.saturating_sub(f.at_ms) / 60_000 {
                        0..5 => "now".into(),
                        m @ 5..60 => slint::format!("{m} min"),
                        m @ 60..1440 => slint::format!("{} hr", m / 60),
                        m => slint::format!("{} d", m / 1440),
                    },
                }
            })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_jam_people(ModelRc::new(VecModel::from(people)));
            ui.set_friends(ModelRc::new(VecModel::from(friends)));
            ui.set_friends_note(note);
        }
    }

    fn join(&mut self, link: &str, here: bool) {
        self.send(Cmd::JoinJam {
            link: link.trim().into(),
            here,
        });
        if self.panel != "friends" {
            self.act("panel", "friends", 0);
        }
    }

    // ---- putting things in order ----

    /// Line `from` was dragged to before line `to`.
    fn moved(&mut self, list: &str, from: usize, to: usize) {
        if to == from || to == from + 1 {
            return;
        }
        if list == "page" {
            self.move_song(from, to);
        } else {
            self.move_playlist(from, to);
        }
    }

    fn move_song(&mut self, from: usize, to: usize) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let (Place::Uri(playlist), Some(Some(song))) = (page.place.clone(), page.tracks.get(from))
        else {
            return;
        };
        let before = match page.tracks.get(to) {
            None => None,
            Some(Some(next)) => Some(next.uid.clone()),
            Some(None) => return self.notice("The list is still loading. Try again in a moment."),
        };
        let uid = song.uid.clone();
        let between = &page.tracks[from.min(to)..from.max(to).min(page.tracks.len())];
        let shown = between.iter().all(Option::is_some);
        if shown {
            let song = page.tracks.remove(from);
            page.tracks
                .insert(if to > from { to - 1 } else { to }, song);
        }
        self.send(Cmd::Move {
            playlist,
            uid,
            before,
            shown,
        });
        self.list.invalidate();
        self.fill_page(false);
    }

    fn move_playlist(&mut self, from: usize, to: usize) {
        let all = &self.side_cards;
        let Some(&old) = all.get(from) else { return };
        let card = self.library[old].clone();
        if !card.uri.starts_with("spotify:playlist:") {
            return self.notice("This one keeps its place. Playlists can be moved.");
        }
        let next = all[to.min(all.len())..]
            .iter()
            .map(|i| &self.library[*i])
            .take_while(|c| arranged(c))
            .find(|c| c.uri.starts_with("spotify:playlist:"));
        let before = next.map(|c| c.uri.clone());
        self.library.remove(old);
        let place = match &before {
            Some(uri) => self.library.iter().position(|c| c.uri == *uri),
            None => self.library.iter().position(|c| !arranged(c)),
        };
        let place = place.unwrap_or(self.library.len());
        self.library.insert(place, card.clone());
        self.send(Cmd::Arrange {
            playlist: card.uri,
            before,
        });
        self.show_library();
    }

    // ---- playback ----

    fn show_playback(&mut self) {
        let mut t = self.now.track.clone();
        if self.now.talking
            && let Some(dj) = self.library.iter().find(|c| *c.uri == *DJ)
        {
            t.image = dj.image.clone();
        }
        let (cover, _) = self.picture(&t.image, 52.0, 4.0);
        let saved = self.is_saved(&t);
        let Some(ui) = self.ui() else {
            self.progress();
            return;
        };
        let now = &self.now;
        ui.set_track(t.name.as_ref().into());
        ui.set_track_uri(t.uri.as_ref().into());
        ui.set_by(t.by.as_ref().into());
        ui.set_has_cover(cover.is_some());
        ui.set_cover(cover.unwrap_or_default());
        ui.set_saved(saved);
        ui.set_playing(now.playing);
        ui.set_loading(now.loading);
        ui.set_shuffle(now.shuffle);
        ui.set_repeat(now.repeat as i32);
        ui.set_volume(now.volume as f32 / u16::MAX as f32);
        ui.set_length(if t.ms > 0 {
            clock(t.ms).into()
        } else {
            "".into()
        });
        ui.set_length_ms(t.ms as i32);
        ui.set_dj(&*now.context == DJ);
        ui.set_talking(now.talking);
        ui.set_can_jump(now.can_jump);
        ui.set_sound(now.quality.into());
        ui.set_remote(now.remote.as_deref().unwrap_or_default().into());
        self.progress();
    }

    /// Shows how far the song is, and comes back when that next changes: not while paused, and
    /// not while nobody can see it.
    fn progress(&mut self) {
        let ms = self.now.position();
        let Some(ui) = self.ui() else {
            self.tick.stop();
            return;
        };
        if self.visible {
            let total = self.now.track.ms.max(1);
            ui.set_progress(ms as f32 / total as f32);
            ui.set_elapsed(if self.now.track.uri.is_empty() {
                "".into()
            } else {
                clock(ms).into()
            });
        }
        let mut next = 1000 - ms % 1000;
        if self.panel == "lyrics"
            && let Some((_, Some(l))) = &self.lyrics
            && l.synced
        {
            let after = l.lines.partition_point(|(at, _)| *at <= ms);
            if self.visible {
                ui.set_line(after as i32 - 1);
            }
            if let Some((at, _)) = l.lines.get(after) {
                next = next.min(at - ms);
            }
        }
        if self.now.playing && self.visible && ms < self.now.track.ms {
            // A little late rather than early, which would show the old second again
            let wait = Duration::from_millis(next as u64 + 8);
            self.tick
                .start(TimerMode::SingleShot, wait, || with(App::progress));
        } else {
            self.tick.stop();
        }
    }

    fn volume(&mut self, v: f32) {
        let volume = (v.clamp(0.0, 1.0) * u16::MAX as f32).round() as u16;
        self.now.volume = volume;
        if self.now.remote.is_none() {
            self.settings.volume = volume;
        }
        if let Some(ui) = self.ui() {
            ui.set_volume(v);
        }
        self.send(Cmd::Volume(volume));
    }

    fn play_row(&mut self, list: &str, i: usize) {
        let Some(track) = self.row_track(list, i) else {
            return;
        };
        if !track.playable {
            self.notice("Spotify doesn't offer this where you are.");
            return;
        }
        let from = if list == "queue" {
            if *self.now.context == *DJ {
                // It has an order of its own, and only goes on
                match i {
                    0 => self.send(Cmd::Next),
                    _ => self.notice("The DJ decides what comes after."),
                }
                return;
            }
            Some(self.now.context.clone())
        } else {
            let hero = self.page.as_ref().and_then(|p| p.content.hero.as_ref());
            hero.map(|h| h.uri.clone())
        };
        self.send(play_from(from, &track));
    }

    fn row_track(&self, list: &str, i: usize) -> Option<Track> {
        match list {
            "queue" => self.queue.get(i).cloned(),
            _ => self.page.as_ref()?.tracks.get(i)?.clone(),
        }
    }

    fn save(&mut self, uri: &str, on: bool) {
        self.saved.insert(uri.into(), on);
        self.send(Cmd::Save {
            uri: uri.into(),
            on,
        });
        self.show_saved();
    }

    fn show_saved(&mut self) {
        let saved = self.is_saved(&self.now.track);
        if let Some(ui) = self.ui() {
            ui.set_saved(saved);
        }
        self.refresh_rows();
    }

    // ---- what the user does ----

    fn open_uri(&mut self, uri: &str) {
        if uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:") {
            // A song has no page here: it is played
            self.send(alone(uri));
        } else if uri == DJ {
            // It has no list of songs to show
            self.send(if self.is_context(DJ) {
                Cmd::Toggle
            } else {
                Cmd::Play {
                    context: DJ.into(),
                    track: None,
                    shuffle: None,
                }
            });
        } else if !uri.is_empty() {
            self.go(Place::Uri(uri.into()));
        }
    }

    fn act(&mut self, what: &str, arg: &str, n: i32) {
        let i = n.max(0) as usize;
        match what {
            "login" => {
                self.send(Cmd::Login);
                self.show_stage(Some("Finish signing in in your browser.".into()));
            }
            "look-for-update" => self.look_for_update(true),
            "update" => {
                self.again = true;
                let _ = slint::quit_event_loop();
            }
            "quit" => {
                let _ = slint::quit_event_loop();
            }
            "logout" => self.send(Cmd::Logout),
            "go" => {
                let place = match arg {
                    "home" => Place::Home,
                    "browse" => Place::Browse,
                    "new" => Place::New,
                    _ => Place::Settings,
                };
                self.go(place);
            }
            "open" => self.open_uri(arg),
            "back" => self.step(true),
            "forward" => self.step(false),
            "reload" => self.load(),
            "typed" => {
                let text = arg.trim().to_string();
                if text.chars().count() < 2 {
                    self.typing.stop();
                } else {
                    self.typing.start(
                        TimerMode::SingleShot,
                        Duration::from_millis(350),
                        move || {
                            let text = text.clone();
                            with(move |a| a.search(&text, false));
                        },
                    );
                }
            }
            "search" => {
                self.typing.stop();
                self.search(arg.trim(), true);
            }
            "filter" => {
                self.filter = n;
                self.show_library();
            }
            "play-row" => self.play_row(arg, i),
            "play" | "shuffle-play" => {
                let uri = arg.trim_end_matches(":discography");
                if uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:") {
                    self.open_uri(uri);
                } else {
                    let shuffle = (what == "shuffle-play").then_some(true);
                    self.send(Cmd::Play {
                        context: uri.into(),
                        track: None,
                        shuffle,
                    });
                }
            }
            "play-track" => self.send(alone(arg)),
            "open-artist" | "open-album" => {
                if let Some(t) = self.row_track(arg, i) {
                    let uri = if what == "open-album" || t.artist_uri.is_empty() {
                        t.album_uri
                    } else {
                        t.artist_uri
                    };
                    self.open_uri(&uri);
                }
            }
            "open-playing" => {
                let t = &self.now.track;
                let uri = match arg {
                    "artist" if !t.artist_uri.is_empty() => t.artist_uri.clone(),
                    "context"
                        if ["playlist", "album", "artist", "show"]
                            .iter()
                            .any(|k| self.now.context.starts_with(&format!("spotify:{k}:"))) =>
                    {
                        self.now.context.clone()
                    }
                    "context" if self.now.context.ends_with(":collection") => LIKED.into(),
                    _ => t.album_uri.clone(),
                };
                self.open_uri(&uri);
            }
            "save-row" => {
                if let Some(t) = self.row_track(arg, i).filter(|t| !t.uri.is_empty()) {
                    let on = !self.is_saved(&t);
                    self.save(&t.uri, on);
                }
            }
            "save-playing" => {
                let t = self.now.track.clone();
                let on = !self.is_saved(&t);
                self.save(&t.uri, on);
            }
            "save-page" => {
                let Some(h) = self.page.as_mut().and_then(|p| p.content.hero.as_mut()) else {
                    return;
                };
                h.saved = !h.saved;
                let (uri, on) = (h.uri.clone(), h.saved);
                self.send(Cmd::Save { uri, on });
                self.show_hero();
            }
            "toggle" => self.send(Cmd::Toggle),
            "jump" => self.send(Cmd::Jump),
            "get-player" => self.send(Cmd::GetPlayer),
            "player-key" => self.send(Cmd::PlayerKey(arg.into())),
            "change-key" => self.send(Cmd::ChangeKey),
            "open-spotify" => platform::open_page("spotify:"),
            "key-page" => platform::open_page("https://developer.spotify.com/dashboard/soloist"),
            "next" => self.send(Cmd::Next),
            "previous" => self.send(Cmd::Previous),
            "shuffle" => self.send(Cmd::Shuffle(!self.now.shuffle)),
            "repeat" => self.send(Cmd::Repeat((self.now.repeat + 1) % 3)),
            "mute" => {
                let to = if self.now.volume > 0 {
                    self.unmute = self.now.volume;
                    0
                } else if self.unmute > 0 {
                    self.unmute
                } else {
                    u16::MAX / 2
                };
                self.volume(to as f32 / u16::MAX as f32);
            }
            "panel" => {
                let panel = match arg {
                    "queue" => "queue",
                    "lyrics" => "lyrics",
                    "friends" => "friends",
                    "devices" => "devices",
                    _ => "",
                };
                self.panel = if self.panel == panel { "" } else { panel };
                if self.panel != "lyrics" {
                    self.lyrics = None;
                }
                self.show_panel();
            }
            "line" => {
                if let Some((_, Some(l))) = &self.lyrics
                    && let Some((at, _)) = l.lines.get(i)
                {
                    self.send(Cmd::Seek(*at));
                }
            }
            "transfer" => self.send(Cmd::Transfer(arg.into())),
            "start-jam" => {
                self.jam_busy = true;
                self.show_people();
                self.send(Cmd::StartJam);
            }
            "join-jam" => self.join(arg, n != 0),
            "leave-jam" => self.send(Cmd::LeaveJam),
            "invite" => self.send(Cmd::Invite),
            "uninvite" => self.send(Cmd::Uninvite(arg.into())),
            "queue-only" => self.send(Cmd::QueueOnly(n != 0)),
            "open-me" => self.send(Cmd::Me),
            "name-playlist" => {
                self.menu_for = None;
                self.name_playlist(None);
            }
            "rename" => {
                if let Some(Target::Card(c)) = self.menu_for.take() {
                    let (name, about) = arg.split_once('\n').unwrap_or((arg, ""));
                    self.send(Cmd::Rename {
                        playlist: c.uri,
                        name: name.trim().into(),
                        about: about.trim().into(),
                    });
                }
            }
            "create" => {
                let track = match self.menu_for.take() {
                    Some(Target::Track(t, _)) => Some(t.uri.clone()),
                    _ => None,
                };
                self.send(Cmd::Create {
                    name: arg.trim().into(),
                    track,
                });
            }
            other => log::warn!("unknown action {other}"),
        }
    }

    /// Asks for the name of a new playlist, or of this one.
    fn name_playlist(&self, old: Option<&Card>) {
        if let Some(ui) = self.ui() {
            ui.set_renaming(old.is_some());
            ui.set_old_name(old.map_or("", |c| &c.title).into());
            ui.set_old_about(old.map_or("", |c| &c.about).into());
            ui.set_naming(true);
        }
    }

    fn search(&mut self, text: &str, done: bool) {
        if text.is_empty() {
            return;
        }
        if model::jam_token(text).is_some() || model::short_link(text).is_some() {
            if done {
                if let Some(w) = &self.window {
                    w.invoke_set_search("".into());
                }
                self.join(text, true);
            }
            return;
        }
        if let Some(uri) = link(text) {
            if done {
                if let Some(w) = &self.window {
                    w.invoke_set_search("".into());
                }
                self.open_uri(&uri);
            }
            return;
        }
        let place = Place::Search(text.into());
        if place != self.place {
            self.go(place);
        }
    }

    fn set(&mut self, name: &str, v: i32) {
        let s = &mut self.settings;
        match name {
            "normalise" => s.normalise = v != 0,
            "updates" => s.updates = v != 0,
            "background" => s.background = v != 0,
            "cache" => s.cache_mb = v.max(0) as u32,
            _ => {}
        }
        s.save(&self.settings_file);
        self.send(Cmd::Settings(self.settings.clone()));
        self.show_settings();
    }

    fn show_settings(&self) {
        let (Some(ui), s) = (self.ui(), &self.settings) else {
            return;
        };
        ui.set_normalise(s.normalise);
        ui.set_updates(s.updates);
        ui.set_background(s.background);
        ui.set_cache_mb(s.cache_mb as i32);
    }

    /// By itself once a day at most, and not at all when that is turned off.
    fn look_for_update(&mut self, asked: bool) {
        let due = self.looked.is_none_or(|t| t.elapsed() > update::EVERY);
        let busy = matches!(self.update, Update::Looking | Update::Ready(_));
        if busy || !update::possible() || !(asked || (self.settings.updates && due)) {
            return;
        }
        self.looked = Some(Instant::now());
        self.update = Update::Looking;
        self.show_update();
        let cache = self.cache.clone();
        std::thread::spawn(move || {
            let found = update::look(&cache);
            let _ = slint::invoke_from_event_loop(move || {
                with(move |a| {
                    a.update = found;
                    a.show_update();
                    a.tidy_soon();
                });
            });
        });
    }

    fn show_update(&self) {
        let Some(ui) = self.ui() else { return };
        let (ready, note) = match &self.update {
            _ if !update::possible() => (false, "This copy of Sotto doesn't update itself.".into()),
            Update::Unknown => (false, "New versions come from GitHub.".into()),
            Update::Looking => (false, "Looking for a new version…".into()),
            Update::Latest => (false, "This is the latest version.".into()),
            Update::Ready(r) => (true, format!("Sotto {} is ready.", r.version)),
            Update::Failed(why) => (false, why.clone()),
        };
        ui.set_can_update(update::possible());
        ui.set_update_ready(ready);
        ui.set_update_note(note.as_str().into());
    }

    fn show_player(&self) {
        let Some(ui) = self.ui() else { return };
        let (step, note) = match &self.player {
            Setup::Missing => (0, ""),
            Setup::Downloading => (1, ""),
            Setup::NoKey => (2, ""),
            Setup::Starting => (3, ""),
            Setup::NotLinked => (4, ""),
            Setup::Ready => (5, ""),
            Setup::Failed(why) => (6, why.as_str()),
        };
        if self.player == Setup::NotLinked {
            ui.set_has_spotify(platform::has_spotify());
        }
        ui.set_device_name(self.settings.device_name.as_str().into());
        ui.set_player(step);
        ui.set_player_note(note.into());
    }

    /// Linked: says so, comes back from behind Spotify, and lets the user get on.
    fn all_set(&self) {
        if let Some(w) = &self.window {
            platform::to_front(w.window());
        }
        Timer::single_shot(Duration::from_millis(1800), || {
            with(|a| {
                if let Some(ui) = a.ui() {
                    ui.set_setting_up(false);
                }
            });
        });
    }

    /// Takes the key when the user copies it on Spotify's page. Looks at the clipboard only
    /// while the set-up asks for the key, and only at what is copied from then on.
    fn watch_clipboard(&mut self) {
        if self.player != Setup::NoKey {
            self.watch.stop();
            self.clipboard.clear();
            return;
        }
        self.clipboard = clipboard();
        self.watch
            .start(TimerMode::Repeated, Duration::from_millis(700), || {
                with(|a| {
                    if !a.ui().is_some_and(|ui| ui.get_setting_up()) {
                        return;
                    }
                    let now = clipboard();
                    if now != a.clipboard {
                        if looks_like_key(&now) {
                            a.send(Cmd::PlayerKey(now.trim().into()));
                            if let Some(w) = &a.window {
                                platform::to_front(w.window());
                            }
                        }
                        a.clipboard = now;
                    }
                });
            });
    }

    fn set_up(&self) {
        if let Some(ui) = self.ui() {
            ui.set_setting_up(true);
        }
    }

    // ---- menus ----

    fn open_menu(&mut self, what: &str, i: i32, x: f32, y: f32) {
        let target = if what == "sort" {
            Target::Sort
        } else if i >= 0 {
            let Some(t) = self
                .row_track(what, i as usize)
                .filter(|t| !t.uri.is_empty())
            else {
                return;
            };
            let removable = what == "page"
                && !t.uid.is_empty()
                && self
                    .page
                    .as_ref()
                    .and_then(|p| p.content.hero.as_ref())
                    .is_some_and(|h| h.editable);
            Target::Track(Box::new(t), removable)
        } else {
            let hero = self.page.as_ref().and_then(|p| p.content.hero.as_ref());
            let known = self.library.iter().find(|c| *c.uri == *what).cloned();
            let Some(mut card) = known.or_else(|| {
                Some(Card {
                    uri: what.into(),
                    title: hero
                        .filter(|h| *h.uri == *what)
                        .map(|h| h.title.clone())
                        .unwrap_or_default(),
                    ..Default::default()
                })
            }) else {
                return;
            };
            card.editable &= card.uri.starts_with("spotify:playlist:");
            if card.uri.starts_with("spotify:page:") || card.uri.starts_with("spotify:genre:") {
                return;
            }
            Target::Card(card)
        };
        let mut menu: Vec<(&str, String)> = vec![];
        match &target {
            Target::Track(t, removable) => {
                menu.push(("queue", "Add to queue".into()));
                menu.push((
                    "save",
                    if self.is_saved(t) {
                        "Remove from your library"
                    } else {
                        "Save to your library"
                    }
                    .into(),
                ));
                menu.push(("add", "Add to playlist…".into()));
                if *removable {
                    menu.push(("remove", "Remove from this playlist".into()));
                    menu.push(("top", "Move to the top".into()));
                    menu.push(("bottom", "Move to the end".into()));
                }
                if !t.is_episode() {
                    menu.push(("radio", "Go to song radio".into()));
                    menu.push(("artist", "Go to artist".into()));
                    menu.push(("album", "Go to album".into()));
                } else {
                    menu.push(("album", "Go to podcast".into()));
                }
                menu.push(("copy", "Copy link".into()));
            }
            Target::Sort => {
                let all = Order::ALL.iter().map(|(_, name)| (*name, name.to_string()));
                menu.extend(all);
            }
            Target::Card(c) if c.uri.starts_with("spotify:user:") => {
                menu.push(("copy", "Copy link".into()));
            }
            Target::Card(c) => {
                menu.push(("play", "Play".into()));
                if c.uri.starts_with("spotify:artist:")
                    || c.uri.starts_with("spotify:album:")
                    || c.uri.starts_with("spotify:playlist:")
                {
                    menu.push(("radio", "Go to radio".into()));
                }
                let listed = self.library.iter().any(|l| l.uri == c.uri);
                if &*c.uri != LIKED {
                    match (listed, c.editable) {
                        (true, true) => {
                            menu.push(("edit", "Edit name and description…".into()));
                            menu.push(("delete", "Delete playlist…".into()));
                        }
                        (true, false) => menu.push(("unsave", "Remove from your library".into())),
                        _ => menu.push(("keep", "Save to your library".into())),
                    }
                    menu.push(("copy", "Copy link".into()));
                }
            }
        }
        self.menu_for = Some(target);
        self.show_menu(menu);
        if let Some(ui) = self.ui() {
            ui.set_menu_x(x);
            ui.set_menu_y(y);
        }
    }

    fn show_menu<S: AsRef<str>>(&self, menu: Vec<(S, String)>) {
        let order = Order::ALL.iter().find(|(o, _)| *o == self.settings.order);
        let sorting = matches!(self.menu_for, Some(Target::Sort));
        let entries: Vec<MenuEntry> = menu
            .into_iter()
            .map(|(id, label)| MenuEntry {
                on: sorting && order.is_some_and(|(_, name)| *name == id.as_ref()),
                id: id.as_ref().into(),
                label: label.as_str().into(),
            })
            .collect();
        if let Some(ui) = self.ui() {
            ui.set_menu(ModelRc::new(VecModel::from(entries)));
        }
    }

    fn pick(&mut self, id: &str) {
        self.show_menu::<&str>(vec![]);
        let Some(target) = self.menu_for.take() else {
            return;
        };
        match (target, id) {
            (_, "") => {}
            (Target::Sort, name) => {
                let Some((order, _)) = Order::ALL.iter().find(|(_, n)| *n == name) else {
                    return;
                };
                self.settings.order = *order;
                self.settings.save(&self.settings_file);
                self.send(Cmd::Order(*order));
                if *order == Order::Own {
                    self.notice("Drag playlists to where you want them");
                }
            }
            (Target::Track(t, r), "add") => {
                let mut menu = vec![("new".to_string(), "New playlist…".to_string())];
                menu.extend(
                    self.library
                        .iter()
                        .filter(|c| c.editable)
                        .map(|c| (c.uri.to_string(), c.title.to_string())),
                );
                self.menu_for = Some(Target::Track(t, r));
                self.show_menu(menu);
            }
            (Target::Track(t, r), "new") => {
                self.menu_for = Some(Target::Track(t, r));
                self.name_playlist(None);
            }
            (Target::Track(t, _), playlist) if playlist.starts_with("spotify:playlist:") => {
                self.send(Cmd::AddTo {
                    playlist: playlist.into(),
                    uri: t.uri,
                });
            }
            (Target::Track(t, _), id) => match id {
                "queue" => self.send(Cmd::Queue(t.uri)),
                "save" => {
                    let on = !self.is_saved(&t);
                    self.save(&t.uri, on);
                }
                "remove" => {
                    if let Some(Place::Uri(playlist)) = self.page.as_ref().map(|p| p.place.clone())
                    {
                        self.send(Cmd::RemoveFrom {
                            playlist,
                            uid: t.uid,
                        });
                    }
                }
                "top" | "bottom" => {
                    let tracks = self.page.as_ref().map_or(&[][..], |p| &p.tracks);
                    let at = tracks
                        .iter()
                        .position(|o| o.as_ref().is_some_and(|o| o.uid == t.uid));
                    let to = if id == "top" { 0 } else { tracks.len() };
                    if let Some(at) = at {
                        self.moved("page", at, to);
                    }
                }
                "radio" => self.send(Cmd::Radio(t.uri)),
                "artist" => self.open_uri(&t.artist_uri),
                "album" => self.open_uri(&t.album_uri),
                "copy" => self.copy(&web_address(&t.uri)),
                _ => {}
            },
            (Target::Card(c), id) => match id {
                "play" => self.act("play", &c.uri, 0),
                "radio" => self.send(Cmd::Radio(c.uri)),
                "keep" | "unsave" => self.send(Cmd::Save {
                    uri: c.uri,
                    on: id == "keep",
                }),
                "edit" => {
                    self.name_playlist(Some(&c));
                    self.menu_for = Some(Target::Card(c));
                }
                "delete" => {
                    // Not undone easily: ask once more, in the same place
                    self.show_menu(vec![
                        ("sure", format!("Delete “{}”", c.title)),
                        ("", "Keep it".to_string()),
                    ]);
                    self.menu_for = Some(Target::Card(c));
                }
                "sure" => {
                    let here = Place::Uri(c.uri.clone());
                    self.send(Cmd::Delete(c.uri));
                    if self.place == here {
                        self.go(Place::Home);
                    }
                }
                "copy" => self.copy(&web_address(&c.uri)),
                _ => {}
            },
        }
    }

    fn copy(&mut self, text: &str) {
        if let Some(w) = &self.window {
            w.invoke_copy(text.into());
        }
        self.notice("Link copied");
    }

    fn notice(&self, text: &str) {
        let Some(ui) = self.ui() else { return };
        ui.set_toast(text.into());
        self.toast
            .start(TimerMode::SingleShot, Duration::from_secs(4), || {
                with(|a| {
                    if let Some(ui) = a.ui() {
                        ui.set_toast("".into());
                    }
                });
            });
    }

    fn show_stage(&mut self, note: Option<String>) {
        if let Some(ui) = self.ui() {
            ui.set_stage(self.stage);
            ui.set_sign_in_note(note.unwrap_or_default().as_str().into());
        }
    }

    /// Opens what the README shows, saves the pixels, and quits.
    #[cfg(feature = "demo")]
    pub fn pose(&mut self, file: PathBuf) {
        self.act("open", "spotify:playlist:demo0", 0);
        self.act("panel", "lyrics", 0);
        let save = move |a: &mut App| {
            if let Some(w) = &a.window {
                match w.window().take_snapshot() {
                    Ok(p) => {
                        let size = [p.width().to_le_bytes(), p.height().to_le_bytes()].concat();
                        let _ = std::fs::write(&file, [&size, p.as_bytes()].concat());
                    }
                    Err(e) => log::error!("no picture: {e}"),
                }
            }
            let _ = slint::quit_event_loop();
        };
        Timer::single_shot(Duration::from_secs(3), move || with(save));
    }

    // ---- what the engine says ----

    pub fn event(&mut self, event: Event) {
        match event {
            Event::SignedOut(why) => {
                self.stage = 1;
                self.page = None;
                self.kept.clear();
                self.back.clear();
                self.forward.clear();
                self.place = Place::Home;
                self.library.clear();
                self.saved.clear();
                self.queue.clear();
                self.now = Playback::default();
                self.jam = None;
                self.friends = Err("Loading…".into());
                self.pictures.clear();
                self.show_stage(why);
                self.show_library();
                self.show_queue();
                self.show_playback();
                self.show_people();
                self.show_page();
                if self.window.is_none() {
                    self.show();
                }
            }
            Event::Connecting => {
                if self.stage != 4 {
                    self.stage = 2;
                }
                self.show_stage(None);
            }
            Event::SignedIn => {
                self.stage = 3;
                self.show_stage(None);
                self.watch_friends();
                let shown = self.page.as_ref().is_some_and(|p| p.place == self.place);
                if !shown && self.window.is_some() {
                    self.load();
                }
            }
            Event::Offline => {
                self.stage = 4;
                self.show_stage(None);
            }
            Event::Library(all) => {
                self.library = all;
                self.show_library();
                self.tidy_soon();
            }
            Event::Opened(place, content) => self.opened(place, content),
            Event::More(place, page) => self.more(&place, page),
            Event::Image(key, pixels) => self.pictured(key, pixels),
            Event::Playback(now) => self.playback(*now),
            Event::Queue(tracks) => {
                self.queue = tracks;
                self.show_queue();
            }
            Event::Devices(all) => {
                let all: Vec<DeviceData> = all
                    .iter()
                    .map(|d| DeviceData {
                        id: d.id.as_ref().into(),
                        name: d.name.as_ref().into(),
                        kind: d.kind.as_ref().into(),
                        active: d.active,
                        this: d.this,
                    })
                    .collect();
                if let Some(ui) = self.ui() {
                    ui.set_devices(ModelRc::new(VecModel::from(all)));
                }
            }
            Event::Saved(all) => {
                // Only what differs from what the lists say needs remembering
                self.saved.extend(all.into_iter().filter(|(_, on)| *on));
                self.show_saved();
            }
            Event::Lyrics(uri, lyrics) => {
                if uri == self.now.track.uri && self.panel == "lyrics" {
                    self.lyrics = Some((uri, lyrics));
                    self.show_lyrics();
                }
            }
            Event::Friends(found) => {
                // What was there is better than an error
                if found.is_ok() || self.friends.is_err() {
                    self.friends = found;
                }
                self.show_people();
            }
            Event::Jam(jam) => {
                self.jam_busy = false;
                self.jam = jam;
                self.show_people();
            }
            Event::Invitation(link) => {
                self.copy(&link);
                self.notice("Link copied. Whoever opens it can join.");
            }
            Event::Changed(uri) => {
                if let Some(uri) = uri.strip_prefix("open:") {
                    self.go(Place::Uri(uri.into()));
                    return;
                }
                let place = Place::Uri(uri);
                self.kept.retain(|p| p.place != place);
                if self.place == place {
                    self.send(Cmd::Open(place));
                }
            }
            Event::Notice(text) => self.notice(&text),
            Event::Player(setup) => {
                let was = std::mem::replace(&mut self.player, setup);
                self.show_player();
                self.watch_clipboard();
                match (&was, &self.player) {
                    (Setup::NotLinked, Setup::Ready) => self.all_set(),
                    (_, Setup::NoKey | Setup::NotLinked) if !self.offered => {
                        self.offered = true;
                        self.set_up();
                    }
                    _ => {}
                }
            }
            Event::NeedsPlayer if self.player == Setup::Starting => {
                self.notice("The player is still starting");
            }
            Event::NeedsPlayer => self.set_up(),
        }
    }

    fn pictured(&mut self, key: Key, pixels: Option<crate::images::Pixels>) {
        self.pictures.pending.remove(&key);
        if self.window.is_none() {
            return;
        }
        match pixels {
            Some(p) => self
                .pictures
                .insert(key.clone(), Image::from_rgba8_premultiplied(p)),
            None => {
                self.pictures.missing.insert(key.clone());
            }
        }
        if key.url == self.now.track.image {
            self.show_playback();
        }
        if self
            .page
            .as_ref()
            .and_then(|p| p.content.hero.as_ref())
            .is_some_and(|h| h.image == key.url)
        {
            self.show_hero();
        }
        self.fill_page(true);
        self.fill_library(true);
        self.fill_queue(true);
        if self.panel == "friends" {
            self.show_people();
        }
    }

    fn playback(&mut self, now: Playback) {
        let other = now.track.uri != self.now.track.uri;
        let moved = now.context != self.now.context;
        let volume = now.volume;
        self.now = now;
        if self.now.remote.is_none() {
            self.settings.volume = volume;
        }
        if let Some(media) = &mut self.media {
            media.show(&self.now);
        }
        self.show_playback();
        if moved {
            self.show_hero();
        }
        if other || moved {
            self.refresh_rows();
        }
        if other && self.panel == "lyrics" {
            self.show_lyrics();
        }
    }
}

/// One song or episode, and nothing after it.
fn alone(uri: &str) -> Cmd {
    Cmd::Play {
        context: uri.into(),
        track: None,
        shuffle: Some(false),
    }
}

/// Starts a song where the music then goes on: the list it was picked from, or else, as the player
/// knows no lists but Spotify's own, its album or podcast.
fn play_from(from: Option<Box<str>>, track: &Track) -> Cmd {
    let single = |uri: &str| {
        uri.is_empty() || uri.starts_with("spotify:track:") || uri.starts_with("spotify:episode:")
    };
    let context = from
        .filter(|uri| !single(uri))
        .unwrap_or_else(|| track.album_uri.clone());
    if single(&context) {
        return alone(&track.uri);
    }
    Cmd::Play {
        context,
        track: Some(track.uri.clone()),
        shuffle: None,
    }
}

fn clipboard() -> String {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get_text())
        .unwrap_or_default()
}

/// One long word of letters and digits, as keys are: not an address, a sentence or a password
/// of ordinary length.
fn looks_like_key(text: &str) -> bool {
    let text = text.trim();
    (24..=4096).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
        && text.bytes().any(|b| b.is_ascii_digit())
        && text.bytes().any(|b| b.is_ascii_alphabetic())
        && !text.starts_with("www.")
}

fn person(uri: &str) -> bool {
    uri.starts_with("spotify:artist:") || uri.starts_with("spotify:user:")
}

/// Whether the user's own order of playlists includes it.
fn arranged(c: &Card) -> bool {
    c.uri.starts_with("spotify:playlist:") || &*c.uri == LIKED
}

fn glyph(c: &Card) -> i32 {
    match &*c.uri {
        LIKED => 1,
        u if person(u) => 2,
        u if u.starts_with("spotify:page:") || u.starts_with("spotify:genre:") => 3,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_start_from_something_that_goes_on() {
        let track = Track {
            uri: "spotify:track:t".into(),
            album_uri: "spotify:album:a".into(),
            ..Default::default()
        };
        let context =
            |from: Option<&str>, track: &Track| match play_from(from.map(Into::into), track) {
                Cmd::Play { context, track, .. } => (context.to_string(), track.is_some()),
                other => panic!("{other:?}"),
            };
        let playlist = "spotify:playlist:p";
        assert_eq!(context(Some(playlist), &track), (playlist.into(), true));
        for from in [None, Some(""), Some("spotify:track:x")] {
            assert_eq!(context(from, &track), ("spotify:album:a".into(), true));
        }
        let lone = Track {
            uri: "spotify:track:t".into(),
            ..Default::default()
        };
        assert_eq!(context(None, &lone), ("spotify:track:t".into(), false));
    }

    #[test]
    fn keys_are_told_from_other_things_copied() {
        assert!(looks_like_key(" 3f2a9c0d1e4b5a69788796a5b4c3d2e1\n"));
        assert!(looks_like_key("sk_AbCdEfGhIjKlMnOpQrStUvWx-0123"));
        for other in [
            "",
            "short1",
            "https://developer.spotify.com/dashboard/soloist1",
            "a sentence with 1 number and many words",
            "someone.with.a.long.name1@example.com",
            "onlylettersonlylettersonlyletters",
        ] {
            assert!(!looks_like_key(other), "{other}");
        }
    }

    #[test]
    fn links_are_recognised() {
        let id = "4uLU6hMCjMI75M1A2tKUQC";
        let uri = Some(format!("spotify:track:{id}"));
        assert_eq!(
            link(&format!("https://open.spotify.com/track/{id}?si=abc")),
            uri
        );
        assert_eq!(
            link(&format!(" https://open.spotify.com/intl-de/track/{id}")),
            uri
        );
        assert_eq!(link(&format!("spotify:track:{id}")), uri);
        assert_eq!(link("open.spotify.com/track/short"), None);
        assert_eq!(link("https://example.com/"), None);
        assert_eq!(link("daft punk"), None);
        assert_eq!(
            web_address("spotify:album:x"),
            "https://open.spotify.com/album/x"
        );
    }
}
