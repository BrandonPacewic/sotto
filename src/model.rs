//! What the app shows, as read from Spotify's answers.

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub uri: Box<str>,
    /// Identifies one occurrence in a playlist, for removing or moving it.
    pub uid: Box<str>,
    pub name: Box<str>,
    /// Artists, or the show of an episode.
    pub by: Box<str>,
    pub artist_uri: Box<str>,
    pub album: Box<str>,
    pub album_uri: Box<str>,
    pub image: Box<str>,
    /// Release date and description of an episode; play count of an artist's top track.
    pub note: Box<str>,
    pub ms: u32,
    /// How far an episode was played.
    pub played_ms: u32,
    pub explicit: bool,
    pub playable: bool,
    pub saved: bool,
}

impl Track {
    pub fn is_episode(&self) -> bool {
        self.uri.starts_with("spotify:episode:")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub uri: Box<str>,
    pub title: Box<str>,
    pub sub: Box<str>,
    pub image: Box<str>,
    /// Background of a category without a cover, 0 for none.
    pub color: u32,
    pub pinned: bool,
    pub editable: bool,
    /// What the user wrote about a playlist of their own.
    pub about: Box<str>,
}

impl Card {
    pub fn round(&self) -> bool {
        self.uri.starts_with("spotify:artist:") || self.uri.starts_with("spotify:user:")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub title: Box<str>,
    /// Where "Show all" leads; empty for nowhere.
    pub uri: Box<str>,
    pub cards: Vec<Card>,
}

/// The head of an album, playlist, artist or show page.
#[derive(Clone, Debug, Default)]
pub struct Hero {
    pub uri: Box<str>,
    pub kind: Box<str>,
    pub title: Box<str>,
    pub sub: Box<str>,
    pub about: Box<str>,
    pub image: Box<str>,
    pub color: u32,
    pub saved: bool,
    pub owned: bool,
    pub editable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TrackPage {
    pub offset: usize,
    pub total: usize,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lyrics {
    /// Start in milliseconds and words of each line.
    pub lines: Vec<(u32, Box<str>)>,
    pub synced: bool,
    pub provider: Box<str>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Friend {
    pub uri: Box<str>,
    pub name: Box<str>,
    pub track: Box<str>,
    pub track_uri: Box<str>,
    pub image: Box<str>,
    pub at_ms: u64,
}

/// Listening together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Jam {
    pub id: Box<str>,
    /// Lets others in.
    pub token: Box<str>,
    /// The user started it.
    pub hosting: bool,
    pub people: Vec<Member>,
    /// Guests may only add songs, not change what plays.
    pub queue_only: bool,
    /// Commands go to the Jam, which passes them on to all players.
    pub relayed: bool,
    /// The user hears it here, and not from the host's speaker.
    pub listening: bool,
    at: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub id: Box<str>,
    pub uri: Box<str>,
    pub name: Box<str>,
    pub image: Box<str>,
    pub host: bool,
    pub me: bool,
}

impl Jam {
    /// News may come out of order.
    pub fn older_than(&self, other: &Self) -> bool {
        self.id == other.id && self.at < other.at
    }

    pub fn title(&self) -> String {
        match self.people.iter().find(|p| p.host) {
            _ if self.hosting => "Your Jam".into(),
            Some(host) => format!("{}’s Jam", host.name),
            None => "Jam".into(),
        }
    }
}

fn number(v: &Value) -> u64 {
    v.as_u64()
        .or(v.as_str().and_then(|n| n.parse().ok()))
        .unwrap_or(0)
}

/// `None` for a Jam that is over, or was never started.
pub fn jam(v: &Value) -> Option<Jam> {
    let id = v["session_id"].as_str().filter(|id| !id.is_empty())?;
    if v["active"] == false {
        return None;
    }
    let owner = &v["session_owner_id"];
    let hosting = v["is_session_owner"] == true;
    let mut people: Vec<Member> = v["session_members"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| Member {
            id: s(&m["id"]),
            uri: match m["username"].as_str() {
                Some(name) if !name.is_empty() => format!("spotify:user:{name}").into(),
                _ => "".into(),
            },
            name: match m["display_name"].as_str() {
                Some(name) if !name.is_empty() => name.into(),
                _ => "Guest".into(),
            },
            image: s(&m["image_url"]),
            host: m["id"] == *owner,
            me: m["is_current_user"] == true,
        })
        .collect();
    people.sort_by_key(|p| !p.host);
    let mine = v["session_members"]
        .as_array()
        .and_then(|all| all.iter().find(|m| m["is_current_user"] == true));
    Some(Jam {
        id: id.into(),
        token: s(&v["join_session_token"]),
        hosting,
        people,
        queue_only: v["queue_only_mode"] == true,
        relayed: v["redirect_commands"].as_bool().unwrap_or(!hosting),
        listening: hosting || mine.is_none_or(|m| m["is_listening"] != false),
        at: number(&v["timestamp"]),
    })
}

/// The token in a link to a Jam, of any of the forms it has.
pub fn jam_token(text: &str) -> Option<&str> {
    ["socialsession/", "socialsession:", "open.spotify.com/jam/"]
        .iter()
        .find_map(|before| {
            let (_, rest) = text.split_once(before)?;
            let len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric())
                .count();
            (len >= 16).then(|| &rest[..len])
        })
}

/// Short links to Jams, and to other things in Spotify.
pub fn short_link(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text.strip_prefix("https://").unwrap_or(text);
    let id = rest.strip_prefix("spotify.link/")?;
    let id = id.split(['?', '#', '/']).next()?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| format!("https://spotify.link/{id}"))
}

/// A person's page, from their profile and who they follow and are followed by.
pub fn profile(v: &Value, following: &Value, followers: &Value) -> Option<(Hero, Vec<Shelf>)> {
    let uri = v["uri"].as_str()?;
    let count = |v: &Value| thousands(v.as_u64().unwrap_or(0));
    let hero = Hero {
        uri: uri.into(),
        kind: "Profile".into(),
        title: s(&v["name"]),
        sub: format!(
            "{} followers  ·  {} following",
            count(&v["followers_count"]),
            count(&v["following_count"])
        )
        .into(),
        image: s(&v["image_url"]),
        color: v["color"].as_u64().unwrap_or(0) as u32 & 0xff_ffff,
        saved: v["is_following"] == true,
        owned: v["is_current_user"] == true,
        ..Default::default()
    };
    let shelf = |title: &str, all: &Value, sub: &dyn Fn(&Value) -> Box<str>| Shelf {
        title: title.into(),
        uri: "".into(),
        cards: all
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| Card {
                uri: s(&p["uri"]),
                title: s(&p["name"]),
                sub: sub(p),
                image: web_image(&p["image_url"]),
                ..Default::default()
            })
            .filter(|c| !c.uri.is_empty() && !c.title.is_empty())
            .collect(),
    };
    let person = |p: &Value| -> Box<str> {
        if p["uri"]
            .as_str()
            .is_some_and(|u| u.starts_with("spotify:artist:"))
        {
            "Artist".into()
        } else {
            "Profile".into()
        }
    };
    let mut shelves = vec![
        shelf(
            "Recently played artists",
            &v["recently_played_artists"],
            &|_| "Artist".into(),
        ),
        shelf("Public playlists", &v["public_playlists"], &|p| {
            s(&p["owner_name"])
        }),
        shelf("Following", &following["profiles"], &person),
        shelf("Followers", &followers["profiles"], &person),
    ];
    shelves.retain(|s| !s.cards.is_empty());
    Some((hero, shelves))
}

/// Pictures go by addresses, or by Spotify's names for them.
fn web_image(v: &Value) -> Box<str> {
    let url = v.as_str().unwrap_or_default();
    if let Some(id) = url.strip_prefix("spotify:image:") {
        format!("https://i.scdn.co/image/{id}").into()
    } else if let Some(ids) = url.strip_prefix("spotify:mosaic:") {
        format!("https://mosaic.scdn.co/300/{}", ids.replace(':', "")).into()
    } else {
        url.into()
    }
}

fn s(v: &Value) -> Box<str> {
    v.as_str().unwrap_or_default().into()
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v["items"].as_array().into_iter().flatten()
}

/// The smallest picture at least `want` wide, else the largest.
pub fn picture(sources: &Value, want: u64) -> Box<str> {
    let width = |s: &Value| s["width"].as_u64().or(s["maxWidth"].as_u64()).unwrap_or(0);
    let all = || sources.as_array().into_iter().flatten();
    all()
        .filter(|s| width(s) >= want)
        .min_by_key(|s| width(s))
        .or_else(|| all().max_by_key(|s| width(s)))
        .map(|p| s(&p["url"]))
        .unwrap_or_default()
}

fn color(v: &Value) -> u32 {
    v["extractedColors"]["colorDark"]["hex"]
        .as_str()
        .or(v["hex"].as_str())
        .and_then(|h| u32::from_str_radix(h.trim_start_matches('#'), 16).ok())
        .unwrap_or(0)
}

fn names(artists: &Value) -> String {
    let all: Vec<&str> = items(artists)
        .filter_map(|a| a["profile"]["name"].as_str())
        .collect();
    all.join(", ")
}

/// Text without its markup: descriptions contain links and entities.
pub fn plain(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    for (from, to) in [
        ("&#x27;", "'"),
        ("&#39;", "'"),
        ("&quot;", "\""),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&#x2F;", "/"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ] {
        if out.contains('&') {
            out = out.replace(from, to);
        }
    }
    out
}

pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `2026-12-20T…` as `Dec 20, 2026`.
pub fn day(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = iso.get(..10).unwrap_or_default().split('-');
    let (year, month, day) = (parts.next(), parts.next(), parts.next());
    match (
        year,
        month
            .and_then(|m| m.parse::<usize>().ok())
            .and_then(|m| MONTHS.get(m.wrapping_sub(1))),
        day.and_then(|d| d.parse::<u32>().ok()),
    ) {
        (Some(y), Some(m), Some(d)) => format!("{m} {d}, {y}"),
        _ => String::new(),
    }
}

/// A track or episode, from its `data`. `None` for what Spotify no longer has.
pub fn track(v: &Value) -> Option<Track> {
    let uri = v["uri"].as_str()?;
    let episode = v["__typename"] == "Episode";
    if v["name"].as_str().is_none_or(str::is_empty) {
        return None;
    }
    let ms = v["duration"]["totalMilliseconds"]
        .as_u64()
        .or(v["trackDuration"]["totalMilliseconds"].as_u64())
        .unwrap_or(0) as u32;
    let mut t = Track {
        uri: uri.into(),
        name: s(&v["name"]),
        ms,
        explicit: v["contentRating"]["label"] == "EXPLICIT",
        playable: v["playability"]["playable"].as_bool().unwrap_or(true),
        saved: v["saved"].as_bool().unwrap_or(false),
        ..Default::default()
    };
    if episode {
        let show = &v["podcastV2"]["data"];
        t.by = s(&show["name"]);
        t.album = t.by.clone();
        t.album_uri = s(&show["uri"]);
        t.image = picture(&v["coverArt"]["sources"], 200);
        let about: String = plain(v["description"].as_str().unwrap_or_default())
            .chars()
            .take(240)
            .map(|c| if c == '\n' { ' ' } else { c })
            .collect();
        let date = day(v["releaseDate"]["isoString"].as_str().unwrap_or_default());
        t.note = if date.is_empty() {
            about
        } else {
            format!("{date}  ·  {about}")
        }
        .into();
        t.played_ms = match v["playedState"]["state"].as_str() {
            Some("COMPLETED") => ms,
            _ => v["playedState"]["playPositionMilliseconds"]
                .as_u64()
                .unwrap_or(0) as u32,
        };
    } else {
        t.by = names(&v["artists"]).into();
        t.artist_uri = s(&v["artists"]["items"][0]["uri"]);
        t.album = s(&v["albumOfTrack"]["name"]);
        t.album_uri = s(&v["albumOfTrack"]["uri"]);
        t.image = picture(&v["albumOfTrack"]["coverArt"]["sources"], 200);
        if let Some(n) = v["playcount"].as_str().and_then(|p| p.parse::<u64>().ok()) {
            t.note = thousands(n).into();
        }
    }
    Some(t)
}

/// Anything with a page of its own, from its `data` or a wrapper around it.
pub fn card(v: &Value) -> Option<Card> {
    let v = if v["data"].is_object() { &v["data"] } else { v };
    let mut c = Card {
        uri: s(&v["uri"]),
        title: s(&v["name"]),
        ..Default::default()
    };
    match v["__typename"].as_str() {
        Some("Playlist") => {
            c.image = picture(&v["images"]["items"][0]["sources"], 200);
            c.color = color(&v["images"]["items"][0]);
            let about = plain(v["description"].as_str().unwrap_or_default());
            c.editable = v["currentUserCapabilities"]["canEditItems"] == true;
            if c.editable {
                c.about = about.as_str().into();
            }
            c.sub = if about.is_empty() {
                s(&v["ownerV2"]["data"]["name"])
            } else {
                about.into()
            };
        }
        Some("PseudoPlaylist") => {
            c.sub = match v["count"].as_u64() {
                Some(n) => format!("{} songs", thousands(n)).into(),
                None => "Playlist".into(),
            };
        }
        Some("Artist") => {
            c.title = s(&v["profile"]["name"]);
            c.image = picture(&v["visuals"]["avatarImage"]["sources"], 200);
            c.sub = "Artist".into();
        }
        Some("Podcast" | "Audiobook") => {
            c.image = picture(&v["coverArt"]["sources"], 200);
            c.sub = s(&v["publisher"]["name"]);
        }
        Some("Episode") => {
            let t = track(v)?;
            c.image = t.image;
            c.sub = t.by;
        }
        Some("User") => {
            c.title = s(&v["displayName"]);
            if c.title.is_empty() {
                c.title = s(&v["name"]);
            }
            c.image = picture(&v["avatar"]["sources"], 200);
            c.sub = "Profile".into();
        }
        Some("Folder") => c.sub = "Folder".into(),
        Some("NotFound" | "GenericError" | "RestrictedContent") => return None,
        // Albums, also as artist and album pages list them without a type
        _ => {
            c.image = picture(&v["coverArt"]["sources"], 200);
            let year = v["date"]["year"]
                .as_u64()
                .map(|y| y.to_string())
                .or(v["date"]["isoString"]
                    .as_str()
                    .and_then(|d| d.get(..4))
                    .map(str::to_string));
            let kind = match v["type"].as_str() {
                Some("SINGLE") => "Single",
                Some("EP") => "EP",
                Some("COMPILATION") => "Compilation",
                _ => "Album",
            };
            let by = names(&v["artists"]);
            c.sub = match (by.is_empty(), year) {
                (false, _) => by,
                (true, Some(y)) => format!("{y}  ·  {kind}"),
                (true, None) => kind.into(),
            }
            .into();
        }
    }
    (!c.uri.is_empty() && !c.title.is_empty()).then_some(c)
}

fn cards<'a>(all: impl Iterator<Item = &'a Value>) -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    for c in all.filter_map(card) {
        if !out.iter().any(|o| o.uri == c.uri) {
            out.push(c);
        }
    }
    out
}

pub fn library(data: &Value) -> Vec<Card> {
    items(&data["me"]["libraryV3"])
        .filter_map(|i| {
            let mut c = card(&i["item"])?;
            let kind = i["item"]["data"]["__typename"].as_str().unwrap_or_default();
            if kind == "Playlist" {
                c.sub = s(&i["item"]["data"]["ownerV2"]["data"]["name"]);
            }
            let label = match kind {
                "Playlist" => "Playlist",
                "Album" => "Album",
                "Podcast" => "Podcast",
                _ => "",
            };
            if !label.is_empty() {
                c.sub = if c.sub.is_empty() {
                    label.into()
                } else {
                    format!("{label}  ·  {}", c.sub).into()
                };
            }
            c.pinned = i["pinned"] == true;
            Some(c)
        })
        .collect()
}

pub fn home(data: &Value) -> (String, Vec<Shelf>) {
    let home = &data["home"];
    let greeting = home["greeting"]["transformedLabel"]
        .as_str()
        .unwrap_or("Home")
        .to_string();
    let mut shelves: Vec<Shelf> = Vec::new();
    let mut picks: Vec<Card> = Vec::new();
    for section in items(&home["sectionContainer"]["sections"]) {
        let kind = section["data"]["__typename"].as_str().unwrap_or_default();
        let found = cards(items(&section["sectionItems"]).map(|i| &i["content"]));
        match kind {
            // One recommendation each, with a reason for a title: they make one shelf
            "HomeFeedBaselineSectionData" => picks.extend(found),
            _ if found.is_empty() => {}
            _ => {
                let title = s(&section["data"]["title"]["transformedLabel"]);
                shelves.push(Shelf {
                    uri: if title.is_empty() {
                        "".into()
                    } else {
                        s(&section["uri"])
                    },
                    title,
                    cards: found,
                });
            }
        }
    }
    if !picks.is_empty() {
        picks.dedup_by(|a, b| a.uri == b.uri);
        shelves.push(Shelf {
            title: "Picked for you".into(),
            uri: "".into(),
            cards: picks,
        });
    }
    (greeting, shelves)
}

pub fn section(data: &Value) -> Shelf {
    let section = &data["homeSections"]["sections"][0];
    Shelf {
        title: s(&section["data"]["title"]["transformedLabel"]),
        uri: "".into(),
        cards: cards(items(&section["sectionItems"]).map(|i| &i["content"])),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    pub tracks: Vec<Track>,
    pub shelves: Vec<Shelf>,
}

pub fn search(data: &Value) -> Found {
    let r = &data["searchV2"];
    let shelf = |title: &str, v: &Value| Shelf {
        title: title.into(),
        uri: "".into(),
        cards: cards(items(v)),
    };
    let mut shelves = vec![
        shelf("Artists", &r["artists"]),
        shelf("Albums", &r["albumsV2"]),
        shelf("Playlists", &r["playlists"]),
        shelf("People", &r["users"]),
        shelf("Podcasts", &r["podcasts"]),
        shelf("Episodes", &r["episodes"]),
    ];
    shelves.retain(|s| !s.cards.is_empty());
    Found {
        tracks: items(&r["tracksV2"])
            .filter_map(|i| track(&i["item"]["data"]))
            .collect(),
        shelves,
    }
}

pub fn playlist(data: &Value, me: &str) -> Option<(Hero, TrackPage)> {
    let p = &data["playlistV2"];
    if p["__typename"] != "Playlist" {
        return None;
    }
    let total = p["content"]["totalCount"].as_u64().unwrap_or(0) as usize;
    let followers = match &p["followers"] {
        Value::Number(n) => n.as_u64().unwrap_or(0),
        other => other["totalCount"].as_u64().unwrap_or(0),
    };
    let owner = &p["ownerV2"]["data"];
    let mut sub = format!(
        "{}  ·  {} {}",
        owner["name"].as_str().unwrap_or("Spotify"),
        thousands(total as u64),
        if total == 1 { "song" } else { "songs" }
    );
    if followers > 0 {
        sub += &format!("  ·  {} saves", thousands(followers));
    }
    let hero = Hero {
        uri: s(&p["uri"]),
        kind: "Playlist".into(),
        title: s(&p["name"]),
        sub: sub.into(),
        about: plain(p["description"].as_str().unwrap_or_default()).into(),
        image: picture(&p["images"]["items"][0]["sources"], 300),
        color: color(&p["images"]["items"][0]),
        saved: p["following"] == true,
        owned: owner["username"] == me,
        editable: p["currentUserCapabilities"]["canEditItems"] == true,
    };
    Some((hero, playlist_tracks(data)))
}

pub fn playlist_tracks(data: &Value) -> TrackPage {
    let content = &data["playlistV2"]["content"];
    TrackPage {
        offset: content["pagingInfo"]["offset"].as_u64().unwrap_or(0) as usize,
        total: content["totalCount"].as_u64().unwrap_or(0) as usize,
        // A place is kept for what cannot be shown: positions must stay right
        tracks: items(content)
            .map(|i| {
                let mut t = track(&i["itemV2"]["data"]).unwrap_or_else(gone);
                t.uid = s(&i["uid"]);
                t.note = "".into();
                t
            })
            .collect(),
    }
}

fn gone() -> Track {
    Track {
        name: "Unavailable".into(),
        ..Default::default()
    }
}

pub fn liked(data: &Value) -> TrackPage {
    let page = &data["me"]["library"]["tracks"];
    TrackPage {
        offset: page["pagingInfo"]["offset"].as_u64().unwrap_or(0) as usize,
        total: page["totalCount"].as_u64().unwrap_or(0) as usize,
        tracks: items(page)
            .map(|i| {
                let mut data = i["track"]["data"].clone();
                data["uri"] = i["track"]["_uri"].clone();
                let mut t = track(&data).unwrap_or_else(gone);
                t.saved = true;
                t
            })
            .collect(),
    }
}

pub fn album(data: &Value) -> Option<(Hero, TrackPage, Vec<Shelf>)> {
    let a = &data["albumUnion"];
    if a["__typename"] != "Album" {
        return None;
    }
    let (name, uri) = (s(&a["name"]), s(&a["uri"]));
    let image = picture(&a["coverArt"]["sources"], 200);
    let artist_uri = s(&a["artists"]["items"][0]["uri"]);
    let mut length = 0u64;
    let tracks: Vec<Track> = items(&a["tracksV2"])
        .filter_map(|i| {
            let mut t = track(&i["track"])?;
            t.album = name.clone();
            t.album_uri = uri.clone();
            t.image = image.clone();
            t.uid = s(&i["uid"]);
            length += t.ms as u64;
            Some(t)
        })
        .collect();
    let total = a["tracksV2"]["totalCount"].as_u64().unwrap_or(0) as usize;
    let by = names(&a["artists"]);
    let mut sub = format!(
        "{by}  ·  {}  ·  {total} {}",
        a["date"]["isoString"]
            .as_str()
            .and_then(|d| d.get(..4))
            .unwrap_or_default(),
        if total == 1 { "song" } else { "songs" },
    );
    if tracks.len() == total {
        sub += &format!(", {}", long_time(length));
    }
    let more = &a["moreAlbumsByArtist"]["items"][0]["discography"]["popularReleasesAlbums"];
    let mut others = cards(items(more));
    others.retain(|c| c.uri != uri);
    let shelves = if others.is_empty() {
        vec![]
    } else {
        vec![Shelf {
            title: format!(
                "More by {}",
                a["artists"]["items"][0]["profile"]["name"]
                    .as_str()
                    .unwrap_or(&by)
            )
            .into(),
            uri: artist_uri.clone(),
            cards: others,
        }]
    };
    let hero = Hero {
        kind: match a["type"].as_str() {
            Some("SINGLE") => "Single",
            Some("EP") => "EP",
            Some("COMPILATION") => "Compilation",
            _ => "Album",
        }
        .into(),
        title: name,
        sub: sub.into(),
        about: a["label"].as_str().unwrap_or_default().into(),
        image: picture(&a["coverArt"]["sources"], 300),
        color: color(&a["coverArt"]),
        saved: a["saved"] == true,
        uri,
        ..Default::default()
    };
    Some((
        hero,
        TrackPage {
            offset: 0,
            total,
            tracks,
        },
        shelves,
    ))
}

/// More of an album's tracks, for the ones longer than a page.
pub fn album_tracks(data: &Value, offset: usize) -> TrackPage {
    let page = &data["albumUnion"]["tracksV2"];
    TrackPage {
        offset,
        total: page["totalCount"].as_u64().unwrap_or(0) as usize,
        tracks: items(page)
            .map(|i| track(&i["track"]).unwrap_or_else(gone))
            .collect(),
    }
}

pub fn artist(data: &Value) -> Option<(Hero, Vec<Track>, Vec<Shelf>)> {
    let a = &data["artistUnion"];
    if a["__typename"] != "Artist" {
        return None;
    }
    let uri = s(&a["uri"]);
    let listeners = a["stats"]["monthlyListeners"].as_u64().unwrap_or(0);
    let hero = Hero {
        kind: "Artist".into(),
        title: s(&a["profile"]["name"]),
        sub: format!("{} monthly listeners", thousands(listeners)).into(),
        about: plain(
            a["profile"]["biography"]["text"]
                .as_str()
                .unwrap_or_default(),
        )
        .lines()
        .next()
        .unwrap_or_default()
        .into(),
        image: picture(&a["visuals"]["avatarImage"]["sources"], 300),
        color: color(&a["visuals"]["avatarImage"]),
        saved: a["saved"] == true,
        uri: uri.clone(),
        ..Default::default()
    };
    let d = &a["discography"];
    let top = items(&d["topTracks"])
        .filter_map(|i| track(&i["track"]))
        .collect();
    let releases = |v: &Value| cards(items(v).filter_map(|i| i["releases"]["items"].get(0)));
    let all: Box<str> = format!("{uri}:discography").into();
    let mut shelves = vec![
        Shelf {
            title: "Popular releases".into(),
            uri: all.clone(),
            cards: cards(items(&d["popularReleasesAlbums"])),
        },
        Shelf {
            title: "Albums".into(),
            uri: all.clone(),
            cards: releases(&d["albums"]),
        },
        Shelf {
            title: "Singles and EPs".into(),
            uri: all,
            cards: releases(&d["singles"]),
        },
        Shelf {
            title: "Playlists".into(),
            uri: "".into(),
            cards: cards(items(&a["profile"]["playlistsV2"])),
        },
        Shelf {
            title: "Fans also like".into(),
            uri: "".into(),
            cards: items(&a["relatedContent"]["relatedArtists"])
                .filter_map(|v| {
                    let mut v = v.clone();
                    v["__typename"] = "Artist".into();
                    card(&v)
                })
                .collect(),
        },
        Shelf {
            title: "Appears on".into(),
            uri: "".into(),
            cards: releases(&a["relatedContent"]["appearsOn"]),
        },
    ];
    shelves.retain(|s| !s.cards.is_empty());
    Some((hero, top, shelves))
}

pub fn discography(data: &Value) -> Vec<Card> {
    cards(
        items(&data["artistUnion"]["discography"]["all"])
            .filter_map(|i| i["releases"]["items"].get(0)),
    )
}

pub fn show(data: &Value) -> Option<Hero> {
    let p = &data["podcastUnionV2"];
    if p["__typename"] != "Podcast" {
        return None;
    }
    Some(Hero {
        uri: s(&p["uri"]),
        kind: "Podcast".into(),
        title: s(&p["name"]),
        sub: s(&p["publisher"]["name"]),
        about: plain(p["description"].as_str().unwrap_or_default()).into(),
        image: picture(&p["coverArt"]["sources"], 300),
        color: color(&p["coverArt"]),
        saved: p["saved"] == true,
        ..Default::default()
    })
}

pub fn episodes(data: &Value, offset: usize) -> TrackPage {
    let page = &data["podcastUnionV2"]["episodesV2"];
    TrackPage {
        offset,
        total: page["totalCount"].as_u64().unwrap_or(0) as usize,
        tracks: items(page)
            .map(|i| track(&i["entity"]["data"]).unwrap_or_else(gone))
            .collect(),
    }
}

/// What followed artists and shows released: albums, then episodes.
pub fn whats_new(data: &Value) -> (Vec<Card>, Vec<Track>) {
    let all = || items(&data["whatsNewFeedItems"]).map(|i| &i["content"]["data"]);
    (
        cards(all().filter(|d| d["__typename"] == "Album")),
        all()
            .filter(|d| d["__typename"] == "Episode")
            .filter_map(track)
            .collect(),
    )
}

pub fn categories(data: &Value) -> Vec<Card> {
    items(&data["browseStart"]["sections"])
        .flat_map(|s| items(&s["sectionItems"]))
        .filter_map(|i| {
            let c = &i["content"]["data"]["data"]["cardRepresentation"];
            Some(Card {
                uri: i["uri"].as_str()?.into(),
                title: c["title"]["transformedLabel"].as_str()?.into(),
                image: picture(&c["artwork"]["sources"], 200),
                color: color(&c["backgroundColor"]),
                ..Default::default()
            })
        })
        .collect()
}

pub fn category(data: &Value) -> (String, Vec<Shelf>) {
    let page = &data["browse"];
    let title = page["header"]["title"]["transformedLabel"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let shelves = items(&page["sections"])
        .map(|section| Shelf {
            title: s(&section["data"]["title"]["transformedLabel"]),
            uri: "".into(),
            cards: cards(items(&section["sectionItems"]).map(|i| &i["content"])),
        })
        .filter(|s| !s.cards.is_empty())
        .collect();
    (title, shelves)
}

pub fn lyrics(v: &Value) -> Option<Lyrics> {
    let l = &v["lyrics"];
    let lines: Vec<(u32, Box<str>)> = l["lines"]
        .as_array()?
        .iter()
        .map(|line| {
            let at = line["startTimeMs"].as_str().and_then(|t| t.parse().ok());
            (at.unwrap_or(0), s(&line["words"]))
        })
        .collect();
    (!lines.is_empty()).then(|| Lyrics {
        lines,
        synced: l["syncType"] == "LINE_SYNCED",
        provider: s(&l["providerDisplayName"]),
    })
}

pub fn friends(v: &Value) -> Vec<Friend> {
    let mut all: Vec<Friend> = v["friends"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| Friend {
            uri: s(&f["user"]["uri"]),
            name: s(&f["user"]["name"]),
            track: format!(
                "{}  ·  {}",
                f["track"]["name"].as_str().unwrap_or_default(),
                f["track"]["artist"]["name"].as_str().unwrap_or_default()
            )
            .into(),
            track_uri: s(&f["track"]["uri"]),
            image: s(&f["user"]["imageUrl"]),
            at_ms: f["timestamp"].as_u64().unwrap_or(0),
        })
        .collect();
    all.sort_by_key(|f| std::cmp::Reverse(f.at_ms));
    all
}

pub fn clock(ms: u32) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn long_time(ms: u64) -> String {
    let m = ms / 60_000;
    match (m / 60, m % 60) {
        (0, 0) => format!("{} sec", ms / 1000),
        (0, m) => format!("{m} min {} sec", ms / 1000 % 60),
        (h, m) => format!("{h} hr {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_loses_its_markup() {
        assert_eq!(
            plain("<a href=\"spotify:artist:x\">Tom &amp; Jerry</a> it&#x27;s 5 &lt; 6"),
            "Tom & Jerry it's 5 < 6"
        );
        // an escaped entity is unescaped once
        assert_eq!(plain("&amp;lt;"), "&lt;");
    }

    #[test]
    fn a_jam_lists_its_host_first() {
        let guest = json!({
            "session_id": "one", "join_session_token": "token", "session_owner_id": "b",
            "is_session_owner": false, "queue_only_mode": true, "timestamp": "20",
            "session_members": [
                {"id": "a", "username": "me", "display_name": "", "is_current_user": true,
                 "is_listening": false},
                {"id": "b", "username": "ines", "display_name": "Ines"},
            ],
        });
        let jam = jam(&guest).unwrap();
        assert_eq!(jam.title(), "Ines’s Jam");
        assert!(jam.people[0].host && !jam.people[0].me);
        assert_eq!(&*jam.people[0].uri, "spotify:user:ines");
        assert_eq!(&*jam.people[1].name, "Guest");
        assert!(jam.people[1].me);
        assert!(jam.queue_only && jam.relayed && !jam.listening && !jam.hosting);
        let mut later = guest.clone();
        later["timestamp"] = json!(21);
        assert!(jam.older_than(&super::jam(&later).unwrap()));
    }

    #[test]
    fn a_jam_that_is_over_is_none() {
        assert_eq!(jam(&json!({})), None);
        assert_eq!(jam(&json!({"session_id": ""})), None);
        assert_eq!(jam(&json!({"session_id": "one", "active": false})), None);
    }

    #[test]
    fn links_to_jams_are_recognized() {
        let token = "6aUOeCRYpNipAG6Lf3wNiF";
        for link in [
            format!("https://open.spotify.com/socialsession/{token}?si=x"),
            format!("https://open.spotify.com/jam/{token}"),
            format!("spotify:socialsession:{token}"),
        ] {
            assert_eq!(jam_token(&link), Some(token));
        }
        assert_eq!(jam_token("https://open.spotify.com/track/x"), None);
        assert_eq!(jam_token("socialsession/short"), None);
        assert_eq!(
            short_link(" spotify.link/abC1?x=y ").as_deref(),
            Some("https://spotify.link/abC1")
        );
        assert_eq!(short_link("https://example.com/spotify.link/abC1"), None);
        assert_eq!(short_link("https://spotify.link/"), None);
    }

    #[test]
    fn a_profile_shows_who_it_is_and_if_followed() {
        let person = json!({
            "uri": "spotify:user:ines", "name": "Ines", "followers_count": 1200,
            "following_count": 3, "is_following": true,
        });
        let (hero, _) = profile(&person, &json!([]), &json!([])).unwrap();
        assert_eq!(&*hero.title, "Ines");
        assert_eq!(&*hero.sub, "1,200 followers  ·  3 following");
        assert!(hero.saved && !hero.owned);
        assert!(profile(&json!({}), &json!([]), &json!([])).is_none());
    }

    #[test]
    fn numbers_times_and_dates_read_well() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(clock(61_000), "1:01");
        assert_eq!(clock(3_661_000), "1:01:01");
        assert_eq!(long_time(3_720_000), "1 hr 2 min");
        assert_eq!(day("2026-12-20T22:53:00Z"), "Dec 20, 2026");
        assert_eq!(day("nonsense"), "");
        assert_eq!(day("2026-13-01"), "");
    }

    #[test]
    fn the_picture_is_just_large_enough() {
        let sources = json!([{"url": "l", "width": 640}, {"url": "m", "width": 300}, {"url": "s", "width": 64}]);
        assert_eq!(&*picture(&sources, 200), "m");
        assert_eq!(&*picture(&sources, 1000), "l");
        assert_eq!(&*picture(&json!([{"url": "x", "width": null}]), 200), "x");
        assert_eq!(&*picture(&Value::Null, 200), "");
    }

    #[test]
    fn missing_playlist_entries_keep_their_place() {
        let page = playlist_tracks(&json!({"playlistV2": {"content": {
        "totalCount": 3, "pagingInfo": {"offset": 1},
        "items": [
            {"uid": "a", "itemV2": {"data": {"__typename": "NotFound"}}},
            {"uid": "b", "itemV2": {"data": {"__typename": "Track", "uri": "spotify:track:1", "name": "One",
                "trackDuration": {"totalMilliseconds": 5}, "playability": {"playable": true}}}},
        ]}}}));
        assert_eq!((page.offset, page.total, page.tracks.len()), (1, 3, 2));
        assert!(!page.tracks[0].playable);
        assert_eq!((&*page.tracks[1].uid, page.tracks[1].ms), ("b", 5));
    }

    #[test]
    fn unusable_cards_are_left_out() {
        assert!(card(&json!({"data": {"__typename": "NotFound"}})).is_none());
        assert!(
            card(&json!({"__typename": "Playlist", "uri": "spotify:playlist:x", "name": ""}))
                .is_none()
        );
        let a = card(
            &json!({"uri": "spotify:album:x", "name": "X", "type": "EP", "date": {"year": 2020}}),
        )
        .unwrap();
        assert_eq!(&*a.sub, "2020  ·  EP");
    }
}
