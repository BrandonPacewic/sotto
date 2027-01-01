# Sotto

A small native Spotify client for macOS and Windows, written in Rust. It is made to use as little
memory and idle CPU as it can, and plays through [Soloist](https://developer.spotify.com/documentation/soloist),
Spotify's own player without an interface.

Sotto is not made or endorsed by Spotify. It needs Spotify Premium.

## What it does

- Home, browse, what's new, search, library, liked songs, playlists, albums, artists, podcasts
- Playback with seek, shuffle, repeat, queue, volume, media keys and the system's "now playing"
- Spotify's DJ, with the button that changes the music
- Lyrics in time with the song, friend activity, song and artist radio
- Making, filling and deleting playlists; saving songs, albums, artists and shows
- Spotify Connect: move playback to another device, and control what plays there
- Keeps playing with its window closed, and then uses less still

Not there: voice and text requests to the DJ, downloads for offline use, video, Jam, and
rearranging playlists or folders.

## Installing

- **Windows:** run `SottoSetup.exe`. It asks nothing, needs no administrator, and opens Sotto.
- **macOS:** open `Sotto.dmg` and drag Sotto to Applications.

Neither is signed with a paid certificate yet, so the first start brings a warning. On Windows
choose *More info*, then *Run anyway*. On macOS open *System Settings > Privacy & Security* and
choose *Open Anyway*.

## Setting it up

Once for each computer, in about two minutes:

1. **Sign in.** Sotto opens Spotify's page in the browser; approve it there. Sotto then downloads
   Soloist from Spotify by itself, and only runs it if Spotify signed it.
2. **Copy your key.** *Get my key* opens Spotify's page for it. Create one and copy it: Sotto
   takes it from the clipboard. It looks there only while this step is open. Every user needs a
   key of their own, from an account with Premium, and only Soloist keeps it.
3. **Pick Sotto in Spotify.** Play a song in the Spotify app, on this computer or a phone on the
   same network, and pick Sotto from its list of devices. After this that app is not needed.

Spotify has every Soloist build expire after 90 days. Sotto then downloads the next one.

## Building

Rust comes with the version in `rust-toolchain.toml`.

    packaging/macos/bundle.sh      # dist/Sotto.app
    packaging/macos/dmg.sh         # dist/Sotto.dmg
    packaging/windows/build.sh     # dist/SottoSetup.exe, from macOS

The Mac app is signed for the computer it was built on. To hand it to others, sign it with a
Developer ID and have Apple notarize it. Soloist itself must not be passed on.

Soloist runs on Apple Silicon with macOS 13 or later, and on 64-bit Intel and AMD Windows.

## How it is made

| | |
|---|---|
| `src/engine.rs` | Talks to Spotify on a thread of its own: commands in, events out |
| `src/soloist.rs` | Installs, starts, stops and talks to the player |
| `src/api.rs` | Requests to Spotify's services |
| `src/model.rs` | Turns the answers into what Sotto shows |
| `src/app.rs` | Everything the user sees and does, on the main thread |
| `src/list.rs` | Lists of any length on a fixed set of rows |
| `src/images.rs` | Covers, decoded at exactly the size they are shown |
| `ui/` | The interface, in Slint |

Where the savings come from:

- No web view and no GPU context. The interface is drawn on the CPU, and only where it changed.
- Nothing runs on a timer unless a song plays in a window that can be seen; then once a second.
- Closing the window frees the interface. Only the player and a connection stay.
- Lists keep as many rows as fit on screen, and covers only for those.

Spotify has no public interface for most of this. Sotto uses the one of Spotify's own apps, by way
of [librespot](https://github.com/librespot-org/librespot). It may change without notice, and
Spotify's terms may not allow it.

`vendor/` has two libraries with small changes, marked "Sotto patch":

- `softbuffer`: on macOS, two surfaces that are swapped instead of a new image for every frame
- `i-slint-backend-winit`: takes the row length of those surfaces

## Where things are kept

| | macOS | Windows |
|---|---|---|
| Sign-in, settings, player | `~/Library/Application Support/sotto` | `%LOCALAPPDATA%\Sotto` |
| Covers and songs | `~/Library/Caches/sotto` | `%LOCALAPPDATA%\Sotto\cache` |

The sign-in is a file only your user can read. Signing out removes it, and the player's.

## Thanks

Interface made with [Slint](https://slint.dev). Icons from Google's Material Icons (Apache 2.0).
Session handling from librespot (MIT).
