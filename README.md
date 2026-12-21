<p align="center">
  <img src="icon.png" width="112" height="112" alt="618 Player" />
</p>

<h1 align="center">618 Player</h1>

<p align="center">
  <strong>A lightweight music player that I think looks pretty cool.</strong><br />
</p>

---

## Why 618 Player

- **It is small -** Uses Rust on [Native Shell](https://nsh.dev) (NSH), and the downloads are 20 MB for the Windows installer,
  16 MB for the Linux archive.
- **It is local -** You choose the folders, and the library follows what
  changes in them as it happens. No accounts and no streaming.
- **It is customizable -** You get to decide how the main window looks and feels. 4x4 setup? 2x2 with different ratios? Just 1 big window?
- **It is purpose made -** Features are added based on what I personally needed when using a music app. So if it exists, its probably because it bothered me that it didn't at some point in time. 

## How it compares

Accuracy matters more than looking good, so the gaps stay in the table.

| | 618 Player 0.1.11 | foobar2000 2.x | MusicBee 3.x | Kopuz 1.2.1 |
| --- | --- | --- | --- | --- |
| Platforms | Windows, Linux, Android | Windows, macOS, Android, iOS | Windows | Windows, macOS, Linux, Android |
| Source | Open (GPL-3.0) | Closed, free | Closed, free | Open (EUPL-1.2) |
| Gapless playback | Yes | Yes | Yes | Not listed |
| ReplayGain applied | **No** (read and shown only) | Yes, with scanner | Yes, with analyzer | Not listed |
| Crossfade | **No** | Plug-in | Yes | Yes (desktop) |
| Equalizer | Graphic 5–31 bands, parametric, AutoEq import | 18-band graphic, DSP chain | 10/15-band, DSP plug-ins | 10-band |
| Output device choice / exclusive mode | **No** (system default) | Yes / WASAPI | Yes / WASAPI, ASIO | Not listed |
| Tag editing | Yes on Windows and Linux (one track, or an album's or a playlist's shared tags); **No** on Android | Yes | Yes | Not listed |
| CUE sheets | **No** | Yes | Yes | Not listed |
| M3U import / export | **No** | Yes | Yes | Not listed |
| Smart playlists | **No** (Recently Added and Most Played views only) | Autoplaylists | Auto playlists | Not listed |
| Lyrics | Synced (`.lrc`, tags) | Plug-in | Yes | Synced |
| Library follows folder changes | Yes (live) | Yes | Yes | On rescan |
| Listening stats | Yes, with recap and CSV export | Play counts | Play counts | Play counts |
| Scrobbling | **No** | Plug-in | Last.fm | ListenBrainz |
| Discord status | Yes | Plug-in | Plug-in | Yes |
| System media controls | Windows, Linux, Android (not macOS) | Yes | Yes | Yes |
| Visualizer | 8 GPU styles | Spectrum, oscilloscope | Plug-ins | Not listed |
| Streaming, servers, radio | **No** | Internet radio | Radio, podcasts | Jellyfin, Subsonic, YouTube Music, SoundCloud, Spotify, SMB |
| CD ripping, converting | **No** | Yes | Yes | CD ripping |
| Themes | 95 built-in | Layout editing, dark mode | Skins | Custom themes |


## Install

Every release has its builds on
[its page](https://github.com/re-ton618/618player/releases/latest).

### Windows (10 1809+, 64-bit)

- **`618player-setup.exe`** installs for your user, with no admin needed.
- **`618player-<version>-windows-x86_64.zip`** is portable: unzip it and
  run `618player.exe`.

The app is not code-signed yet. If SmartScreen blocks it, choose **More
info**, then **Run anyway**.

### Linux (x86_64, GTK 4.14+)

```sh
curl -fsSL https://raw.githubusercontent.com/re-ton618/618player/main/scripts/install-linux.sh | sh
```

That command installs the app for your user in `~/.local/opt/618player` and
adds a launcher entry. Run it with `--uninstall` to remove the app. Your
library and settings in `~/.config/618player` and `~/.local/share/618player`
are kept.

There are also a **`.deb`** for Debian and Ubuntu 24.04+, an **`.rpm`** for
Fedora and openSUSE, and `packaging/aur/PKGBUILD` for `makepkg -si`. Sound
goes through ALSA, which PipeWire and PulseAudio both serve.

### Android (8.0+, 64-bit)

Open the **`.apk`** on your phone and allow it to install. The app updates
itself from inside the app.

### macOS

The source builds against NSH's macOS backend with `cargo run`. There is no
release for macOS yet, and it has no system media controls.

## Development

You need **Rust 1.97+** and the **`nsh`** command, version 0.10.1
([nsh.dev](https://nsh.dev)). On Linux you also need GTK 4 and ALSA.

```sh
cargo run      # the desktop build
nsh run        # the same app on NSH's development host, with hot reload
cargo test     # the library, the audio engine and the UI, headless
```

## License

[GPL-3.0](LICENSE).
