<div align="center">

# sotto

<img src="assets/sotto.png" alt="Sotto playing a playlist, with the library on the left and lyrics in time with the song on the right">

</div>

## About

`sotto` is a native Spotify client for macOS, Windows and Linux, written in Rust and highly optimized for
performance. It does most of what Spotify's own app does in a fraction of the memory, and uses next to
no CPU when idle. Music plays through [Soloist](https://developer.spotify.com/documentation/soloist),
Spotify's own player without an interface.

- Home, search, library, playlists, albums, artists and podcasts
- Queue, radio, synced lyrics and media keys
- Jams, people's profiles and friend activity
- Spotify's DJ
- Creating, editing and reordering playlists
- Playing on, and controlling, your other devices

It needs Spotify Premium, and is not made or endorsed by Spotify.

## Install

Download the latest version from [Releases](https://github.com/BrandonPacewic/sotto/releases/latest).

- **macOS:** open `Sotto.dmg` and drag Sotto to Applications. Needs Apple Silicon and macOS 13.
- **Windows:** run `SottoSetup.exe`. It asks nothing and needs no administrator.
- **Linux:** make `Sotto.AppImage` executable and open it; it adds itself to your apps. Needs a 64-bit
  Intel or AMD processor, PipeWire or PulseAudio, and Ubuntu 24.04, Debian 13, Fedora 40 or newer.

The first two are not signed with a paid certificate, so their first start brings a warning. On macOS
open *System Settings > Privacy & Security* and choose *Open Anyway*. On Windows choose *More info*,
then *Run anyway*.

Sotto keeps itself up to date from there. It looks once a day at most, and only when you open it.

## Setup

Once for each computer, in about two minutes:

1. **Sign in.** Sotto opens Spotify's page in the browser; approve it there. Sotto then downloads
   Soloist from Spotify by itself, and only runs it if Spotify signed it. On Linux, Spotify signs no
   builds.
2. **Copy your key.** *Get my key* opens Spotify's page for it. Create one and copy it: Sotto takes
   it from the clipboard. It looks there only while this step is open. Every user needs a key of
   their own, from an account with Premium, and only Soloist keeps it.
3. **Pick Sotto in Spotify.** Play a song in the Spotify app, on this computer or a phone on the same
   network, and pick Sotto from its list of devices. After this that app is not needed.

Every Soloist build expires after 90 days. Sotto then downloads the next one.

## Performance

- **No browser inside.** The interface is native code, not a web page.
- **No GPU context.** It is drawn on the CPU, and only where something changed.
- **No polling.** Sotto sleeps until something happens.
- **No frame copies.** On macOS, frames are drawn straight into buffers shared with the screen.
- **Only what is visible.** Lists keep a screenful of rows, and covers the size they are shown at.
- **Closing the window frees it.** Music plays on with just the player and a connection.

## Build

```bash
git clone --recurse-submodules https://github.com/BrandonPacewic/sotto.git
```

On macOS, `packaging/macos/dmg.sh` makes `dist/Sotto.dmg`. On Windows, `packaging/windows/build.sh`
makes `dist/SottoSetup.exe`; it runs in Git Bash and needs [NSIS](https://nsis.sourceforge.io). It also
runs on macOS, with `makensis`, `zig` and `cargo-zigbuild`. On Linux, `packaging/linux/build.sh` makes
`dist/Sotto.AppImage`; it needs `mksquashfs` and the headers of fontconfig.

To work on the looks without an account, `cargo run --features demo` starts Sotto with made-up music.
`assets/render.sh` makes the picture above from it.

Sotto reads Spotify's catalog the way Spotify's own apps do, by way of
[librespot](https://github.com/librespot-org/librespot). This is not a public interface: it may change
without notice, and Spotify's terms may not allow it.

## License

Copyright (c) Brandon Pacewic

SPDX-License-Identifier: MIT
