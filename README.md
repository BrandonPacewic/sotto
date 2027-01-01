<div align="center">

# sotto

<img src="assets/sotto.png" alt="Sotto playing a playlist, with the library on the left and lyrics in time with the song on the right">

</div>

## About

`sotto` is a small native Spotify client for macOS and Windows, written in Rust. It does most of what
Spotify's own app does in a fraction of the memory, and next to nothing while it idles. Music plays
through [Soloist](https://developer.spotify.com/documentation/soloist), Spotify's own player without an
interface. It needs Spotify Premium, and is not made or endorsed by Spotify.

- Home, search, browse, library, playlists, albums, artists and podcasts
- Queue, radio, lyrics in time with the song, media keys and friend activity
- Spotify's DJ, with the button that changes the music
- Making, filling and deleting playlists, and saving songs, albums, artists and shows
- Moving playback to your other devices, and controlling what plays there
- Playing on with its window closed

## Install

Download the latest version from [Releases](https://github.com/BrandonPacewic/sotto/releases/latest).

- **macOS:** open `Sotto.dmg` and drag Sotto to Applications. Needs Apple Silicon and macOS 13.
- **Windows:** run `SottoSetup.exe`. It asks nothing and needs no administrator.

Neither is signed with a paid certificate, so the first start brings a warning. On macOS open *System
Settings > Privacy & Security* and choose *Open Anyway*. On Windows choose *More info*, then *Run
anyway*.

## Setup

Once for each computer, in about two minutes:

1. **Sign in.** Sotto opens Spotify's page in the browser; approve it there. Sotto then downloads
   Soloist from Spotify by itself, and only runs it if Spotify signed it.
2. **Copy your key.** *Get my key* opens Spotify's page for it. Create one and copy it: Sotto takes
   it from the clipboard. It looks there only while this step is open. Every user needs a key of
   their own, from an account with Premium, and only Soloist keeps it.
3. **Pick Sotto in Spotify.** Play a song in the Spotify app, on this computer or a phone on the same
   network, and pick Sotto from its list of devices. After this that app is not needed.

Every Soloist build expires after 90 days. Sotto then downloads the next one.

## Performance

Memory on an M2 Pro with a Retina screen, where Spotify's app used about 1,100 MB at the same time:

| | Sotto | Soloist | Together |
|---|---|---|---|
| Window open | 45 MB | 36 MB | 81 MB |
| Window closed, still playing | 33 MB | 36 MB | 69 MB |

On a Windows PC with a 1440p screen, the two together took 62 MB with the window open and 56 MB with
it closed. Sotto itself uses well under 1% of one core while a song plays and none while it idles;
Soloist uses 1 to 3%.

What makes the difference:

- **No browser inside.** Spotify's app is a web page with a browser of its own around it. Sotto's
  interface is compiled to native code with [Slint](https://slint.dev).
- **No graphics context.** The interface is drawn on the CPU, and only where something changed. A
  playing song repaints a few rows of pixels once a second, and a GPU driver never loads.
- **Nothing runs on a timer.** The one exception is the seek bar, and only while a song plays in a
  window that can be seen. Everything else waits for the user, or for Spotify to send something.
- **Frames go to the screen without a copy.** On macOS two buffers are shared with the window server
  and swapped. The one off screen is given back to the system until it is needed.
- **Lists are as long as the screen.** A playlist of thousands of songs has as many rows as fit in the
  window, which are filled anew as it scrolls. Songs load in pages when they come into view.
- **Covers are kept at the size they are shown.** They are decoded once to exactly those pixels, and
  only a few megabytes of them stay around.
- **Closing the window frees it.** The interface, its covers and its buffers all go. Only the
  connection and the player stay, and the window is built anew when it is opened again.

## Build

```bash
git clone --recurse-submodules https://github.com/BrandonPacewic/sotto.git
```

On macOS, `packaging/macos/dmg.sh` makes `dist/Sotto.dmg`. On Windows, `packaging/windows/build.sh`
makes `dist/SottoSetup.exe`; it runs in Git Bash and needs [NSIS](https://nsis.sourceforge.io). It also
runs on macOS, with `makensis`, `zig` and `cargo-zigbuild`.

To work on the looks without an account, `cargo run --features demo` starts Sotto with made-up music.
`assets/render.sh` makes the picture above from it.

Sotto reads Spotify's catalog the way Spotify's own apps do, by way of
[librespot](https://github.com/librespot-org/librespot). This is not a public interface: it may change
without notice, and Spotify's terms may not allow it.

## License

Copyright (c) Brandon Pacewic

SPDX-License-Identifier: MIT
