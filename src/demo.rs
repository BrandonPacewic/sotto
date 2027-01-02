//! Stands in for the engine with made-up music, for pictures of Sotto and work on its looks
//! without an account: `SOTTO_DATA=$(mktemp -d) cargo run --features demo`. `assets/render.sh`
//! makes the one in the README.

use std::{
    thread::JoinHandle,
    time::{Duration, Instant},
};

use tokio::sync::mpsc;

use crate::{
    engine::{Cmd, Content, Dirs, Emit, Event, LIKED, Place, Playback},
    images::{self, Key, Pixels},
    model::{self, Card, Friend, Hero, Lyrics, Shelf, Track, TrackPage},
    settings::Settings,
    soloist::Setup,
};

const LISTS: [(&str, &str); 11] = [
    ("Night Drive", "Playlist · you"),
    ("Slow Sunday", "Playlist · you"),
    ("Paper Lanterns", "Album · Ivory Coastline"),
    ("Mara Quill", "Artist"),
    ("Kitchen Dancing", "Playlist · you"),
    ("Small Hours", "Album · Velvet Arcade"),
    ("Field Notes", "Podcast · Orla Finch"),
    ("Deep Focus, No Words", "Playlist · you"),
    ("Tide Tables", "Album · Harbour Lights Club"),
    ("Rain on Tin", "Playlist · you"),
    ("The Long Way Home", "Playlist · you"),
];

const SONGS: [(&str, &str, &str, u32); 10] = [
    ("Amber Signals", "Velvet Arcade", "Small Hours", 221),
    ("Glass Motorway", "Ivory Coastline", "Paper Lanterns", 254),
    ("Half Past Nowhere", "Mara Quill", "Cartography", 198),
    ("Streetlight Choir", "Velvet Arcade", "Small Hours", 236),
    ("Low Tide", "Harbour Lights Club", "Tide Tables", 271),
    ("Satellites for Two", "Juno Vale", "Satellites for Two", 207),
    (
        "Windows Down",
        "The Borrowed Coats",
        "Second Hand Summer",
        189,
    ),
    ("Northbound", "Ivory Coastline", "Paper Lanterns", 312),
    ("Radio Silence", "Mara Quill", "Cartography", 243),
    ("Last Exit Before Morning", "Juno Vale", "Night Atlas", 285),
];

const WORDS: [&str; 12] = [
    "Amber signals, empty road",
    "Every mile a little slower",
    "You were humming something low",
    "I was watching you get closer",
    "And the city let us go",
    "Keep the engine running",
    "Keep the window down",
    "We were only passing",
    "Through a sleeping town",
    "Nobody was counting",
    "All the lights we crossed",
    "Amber into morning",
];

pub fn spawn(
    _: Dirs,
    settings: Settings,
    emit: Emit,
) -> (mpsc::UnboundedSender<Cmd>, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let thread = std::thread::spawn(move || {
        let mut now = Playback {
            track: song(0),
            context: uri(0).into(),
            playing: true,
            volume: settings.volume,
            position_ms: 83_000,
            at: Some(Instant::now()),
            ..Default::default()
        };
        let mut queue_only = false;
        emit(Event::SignedIn);
        emit(Event::Player(Setup::Ready));
        emit(Event::Library(library()));
        emit(Event::Playback(Box::new(now.clone())));
        emit(Event::Queue((1..SONGS.len()).map(song).collect()));
        if let Some(file) = std::env::var_os("SOTTO_SHOT") {
            let _ =
                slint::invoke_from_event_loop(move || crate::app::with(|a| a.pose(file.into())));
        }
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                Cmd::Quit => return,
                Cmd::Open(place) => {
                    let content = Box::new(open(&place));
                    emit(Event::Opened(place, Ok(content)));
                }
                Cmd::Image(key) => {
                    let pixels = cover(&key);
                    emit(Event::Image(key, Some(pixels)));
                }
                Cmd::Lyrics(uri) => {
                    let line = |(i, w): (usize, &&str)| (i as u32 * 6_000 + 52_000, (*w).into());
                    let lyrics = Lyrics {
                        lines: WORDS.iter().enumerate().map(line).collect(),
                        synced: true,
                        provider: "".into(),
                    };
                    emit(Event::Lyrics(uri, Some(lyrics)));
                }
                Cmd::Friends => emit(Event::Friends(Ok(friends()))),
                Cmd::StartJam | Cmd::JoinJam { .. } | Cmd::QueueOnly(_) => {
                    if let Cmd::QueueOnly(on) = cmd {
                        queue_only = on;
                    }
                    let hosting = !matches!(cmd, Cmd::JoinJam { .. });
                    emit(Event::Jam(model::jam(&jam(hosting, queue_only))));
                }
                Cmd::LeaveJam => emit(Event::Jam(None)),
                Cmd::Invite => emit(Event::Invitation("https://spotify.link/demo".into())),
                Cmd::Order(_) => emit(Event::Library(library())),
                Cmd::Me => emit(Event::Changed("open:spotify:user:demo".into())),
                Cmd::Toggle => {
                    now.position_ms = now.position();
                    now.at = Some(Instant::now());
                    now.playing = !now.playing;
                    emit(Event::Playback(Box::new(now.clone())));
                }
                _ => {}
            }
        }
    });
    (tx, thread)
}

fn friends() -> Vec<Friend> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    [("Ines", 3, 0), ("Tobias Lund", 5, 24), ("Kemi A.", 8, 190)]
        .map(|(name, i, minutes)| Friend {
            uri: format!("spotify:user:{}", name.len()).into(),
            name: name.into(),
            track: format!("{}  ·  {}", SONGS[i].0, SONGS[i].1).into(),
            track_uri: song(i).uri,
            image: format!("demo:{}", i + 40).into(),
            at_ms: now - minutes * 60_000,
        })
        .into()
}

fn jam(hosting: bool, queue_only: bool) -> serde_json::Value {
    let member = |id: u32, name: &str| {
        serde_json::json!({
            "id": id.to_string(), "username": format!("demo{id}"), "display_name": name,
            "image_url": format!("demo:{}", id + 50),
            "is_current_user": (id == 0) == hosting && id < 2,
        })
    };
    serde_json::json!({
        "session_id": "demo", "session_owner_id": "0", "is_session_owner": hosting,
        "queue_only_mode": queue_only,
        "session_members": [member(0, "Ines"), member(1, "Tobias Lund"), member(2, "Kemi A.")],
    })
}

fn uri(i: usize) -> String {
    let kind = LISTS[i].1.split(' ').next().unwrap_or_default();
    let kind = match kind {
        "Album" => "album",
        "Artist" => "artist",
        "Podcast" => "show",
        _ => "playlist",
    };
    format!("spotify:{kind}:demo{i}")
}

fn card(i: usize) -> Card {
    Card {
        uri: uri(i).into(),
        title: LISTS[i].0.into(),
        sub: LISTS[i].1.into(),
        image: format!("demo:{i}").into(),
        editable: uri(i).contains(":playlist:"),
        ..Default::default()
    }
}

fn library() -> Vec<Card> {
    let liked = Card {
        uri: LIKED.into(),
        title: "Liked Songs".into(),
        sub: "312 songs".into(),
        ..Default::default()
    };
    let mut all: Vec<Card> = (0..LISTS.len()).map(card).collect();
    all.insert(2, liked);
    all
}

fn song(i: usize) -> Track {
    let (name, by, album, seconds) = SONGS[i % SONGS.len()];
    let cover = SONGS.iter().position(|s| s.2 == album).unwrap_or(0) + 20;
    Track {
        uri: format!("spotify:track:demo{i}").into(),
        uid: i.to_string().into(),
        name: name.into(),
        by: by.into(),
        album: album.into(),
        image: format!("demo:{cover}").into(),
        ms: seconds * 1000,
        playable: true,
        saved: i % 3 != 1,
        ..Default::default()
    }
}

fn open(place: &Place) -> Content {
    match place {
        Place::Uri(uri) if uri.starts_with("spotify:user:") => Content {
            hero: Some(Hero {
                uri: uri.clone(),
                kind: "Profile".into(),
                title: "Ines".into(),
                sub: "27 followers  ·  8 following".into(),
                image: "demo:43".into(),
                color: 0x50_9bf5,
                ..Default::default()
            }),
            shelves: vec![Shelf {
                title: "Public playlists".into(),
                cards: [0, 1, 4, 7].map(card).into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        Place::Uri(uri) => {
            let i = (0..LISTS.len())
                .find(|i| *self::uri(*i) == **uri)
                .unwrap_or(0);
            let tracks: Vec<Track> = (0..SONGS.len() * 4).map(song).collect();
            Content {
                hero: Some(Hero {
                    uri: uri.clone(),
                    kind: "Playlist".into(),
                    title: LISTS[i].0.into(),
                    sub: "you · 40 songs, 2 hr 41 min".into(),
                    image: format!("demo:{i}").into(),
                    color: 0x3b2a58,
                    owned: true,
                    editable: true,
                    ..Default::default()
                }),
                tracks: Some(TrackPage {
                    offset: 0,
                    total: tracks.len(),
                    tracks,
                }),
                ..Default::default()
            }
        }
        _ => {
            let shelf = |title: &str, cards: &[usize]| Shelf {
                title: title.into(),
                cards: cards.iter().map(|i| card(*i)).collect(),
                ..Default::default()
            };
            Content {
                title: "Good evening".into(),
                shelves: vec![
                    shelf("", &[0, 2, 4, 5, 8]),
                    shelf("Made for the evening", &[9, 7, 10, 1, 3]),
                    shelf("Jump back in", &[6, 5, 2, 0, 9]),
                ],
                ..Default::default()
            }
        }
    }
}

/// A picture for each number: two colours and a shape.
fn cover(key: &Key) -> Pixels {
    const N: usize = 320;
    const PALETTES: [[u32; 3]; 10] = [
        [0x2b1055, 0xd53369, 0xffc371],
        [0x0f2027, 0x2c7873, 0xf6e7cb],
        [0xe96443, 0x904e95, 0xffe3b3],
        [0x141e30, 0x3a6073, 0xff9a62],
        [0xf7b733, 0xfc4a1a, 0x3b1c32],
        [0x1a2a6c, 0xb21f1f, 0xfdbb2d],
        [0x134e5e, 0x71b280, 0xf4f1de],
        [0x232526, 0x5b6467, 0xe0b04b],
        [0x003973, 0x6fb1c7, 0xfff3d6],
        [0x42275a, 0x734b6d, 0x9ad1d4],
    ];
    let n: usize = key.url.trim_start_matches("demo:").parse().unwrap_or(0);
    let [from, to, ink] = PALETTES[(n * 7 + n / 10) % PALETTES.len()]
        .map(|c| [16, 8, 0].map(|shift| ((c >> shift) & 0xff) as f32));
    let mut rgb = vec![0u8; N * N * 3];
    for (i, pixel) in rgb.chunks_exact_mut(3).enumerate() {
        let (x, y) = ((i % N) as f32 / N as f32, (i / N) as f32 / N as f32);
        let (dx, dy) = (x - 0.5, y - 0.55);
        let far = (dx * dx + dy * dy).sqrt();
        let inked = match n % 6 {
            // A sun on the horizon, cut by lines
            0 => far < 0.27 && (y < 0.55 || (y * 26.0).fract() > 0.35),
            // Hills
            1 => y > 0.62 + 0.09 * (x * 9.0).sin() && y < 0.80 + 0.05 * (x * 7.0 + 2.0).sin(),
            // Rings
            2 => far < 0.36 && (far * 15.0).fract() > 0.55,
            // A stair of bars
            3 => {
                (0.18..0.78).contains(&x)
                    && (x * 9.0).fract() > 0.35
                    && y > 0.95 - x * 0.8
                    && y < 0.84
            }
            // A moon
            4 => far < 0.28 && ((dx - 0.11).powi(2) + (dy + 0.07).powi(2)).sqrt() > 0.25,
            // Crossing waves
            _ => {
                ((y - 0.5 - 0.16 * (x * 8.0).sin()).abs() < 0.018)
                    || ((y - 0.5 - 0.16 * (x * 8.0 + 1.6).sin()).abs() < 0.018)
                    || ((y - 0.5 - 0.16 * (x * 8.0 + 3.2).sin()).abs() < 0.018)
            }
        };
        let blend = (x * 0.35 + y * 0.65).clamp(0.0, 1.0);
        for c in 0..3 {
            let under = from[c] + (to[c] - from[c]) * blend;
            pixel[c] = if inked { ink[c] } else { under } as u8;
        }
    }
    // As if it came from the network
    std::thread::sleep(Duration::from_millis(2));
    images::square(&rgb, N, N, key.size, key.radius)
}
