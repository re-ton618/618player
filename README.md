<p align="center">
  <img src="icon.png" width="112" height="112" alt="618player" />
</p>

<h1 align="center">618player</h1>

<p align="center">
  <strong>The infinitely dense with features, yet paradoxically lightweight music player.</strong><br />
  <a href="https://the618.app/618player">the618.app/618player</a>
</p>

<p align="center">
  <a href="https://github.com/re-ton618/618player/releases/latest"><img src="https://img.shields.io/github/v/release/re-ton618/618player?include_prereleases&style=flat-square&logo=github&logoColor=white&label=Release&labelColor=17191c&color=d3eb6f" alt="Release" /></a>
  <img src="https://img.shields.io/badge/Windows-10%2B-0078d4?style=flat-square&logo=windows&logoColor=white&labelColor=17191c" alt="Windows 10+" />
  <img src="https://img.shields.io/badge/Linux-x86_64-fcc624?style=flat-square&logo=linux&logoColor=black&labelColor=17191c" alt="Linux x86_64" />
  <img src="https://img.shields.io/badge/Android-8.0%2B-3ddc84?style=flat-square&logo=android&logoColor=white&labelColor=17191c" alt="Android 8.0+" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0-d3eb6f?style=flat-square&labelColor=17191c" alt="License: GPL-3.0" /></a>
  <img src="https://img.shields.io/github/downloads/re-ton618/618player/total?style=flat-square&logo=github&logoColor=white&label=Downloads&labelColor=17191c&color=d3eb6f" alt="Downloads" />
  <img src="https://img.shields.io/badge/NSH-0.11.0-6366f1?style=flat-square&labelColor=17191c" alt="Native Shell 0.11.0" />
  <a href="https://ko-fi.com/theton618"><img src="https://img.shields.io/badge/Ko--fi-Support%20me-ff5e5b?style=flat-square&logo=kofi&logoColor=white&labelColor=17191c" alt="Ko-fi: support me" /></a>
</p>

<p align="center">
  <img src="assets/screenshots/main.png" width="900" alt="618player's main window: the Topo visualizer beside the library, with the waveform player bar below" />
</p>

---

## Platforms

| Platform | Minimum | Install |
| --- | --- | --- |
| Windows | 10 1809+, x86_64 | Installer `.exe` or portable `.zip` from [Releases](https://github.com/re-ton618/618player/releases/latest) |
| Linux | x86_64, GTK 4.14+ | One-line script, `.deb`, `.rpm`, or AUR — see [Install](#install) |
| Android | 8.0+, 64-bit, but [not 10](#android-80-64-bit) | `.apk` |
| macOS | Source only | `cargo run` — no release yet |

## Why 618player

- **It is small -** Uses Rust on [Native Shell](https://nsh.dev) (NSH), and the downloads of 0.2.0 are 28 MB for the Windows installer,
  20 MB for the Linux archive and 20 MB for Android.
- **It is local -** You choose the folders, and the library follows what
  changes in them as it happens. No accounts and no streaming.
  What it uses the internet for is [listed below](#what-goes-online).
- **It is customizable -** You get to decide how the main window looks and feels. 4x4 setup? 2x2 with different ratios? Just 1 big window?
  Every view is a tab that goes in any pane: Albums, Artists, Genres, Folders, Queue, Stats and more.
- **It is purpose made -** Features are added based on what I personally needed when using a music app. So if it exists, it's probably because it bothered me that it didn't at some point in time. 

## How it compares

The gaps stay in the table. Rows where 618player brings its own take come first, and the gaps are at the bottom.

| | 618player | foobar2000 2.26 | MusicBee 3.7 | Kopuz 1.4.0 |
| --- | --- | --- | --- | --- |
| Platforms | Windows, Linux, Android (macOS from source, no release) | Windows, macOS, Android, iOS | Windows | Windows, macOS, Linux, Android |
| Source | Open (GPL-3.0) | Closed, free | Closed, free | Open (EUPL-1.2) |
| Listen Together | Rooms by link or code: guests ask for songs, react and vote to skip. Trusted friends join unasked | Not listed | Not listed | Jam rooms, through a Kopuzer server you run |
| When a room's host leaves | The host can make a guest the host. If the host is lost, the guests are asked in turn. A room of two then closes | Not listed | Not listed | Not listed |
| Sync between your devices | Songs, playlists, favourites, ratings and play history, both ways, on your own network (a phone needs Android 11 to receive songs) | Copies songs one way, with an add-on | Songs, playlists and podcasts to phones and players; play counts and ratings with its Wi-Fi app | Favourites, play counts and settings through an account, no audio files |
| Equalizer | 5–31 bands, parametric, AutoEq import | 18-band graphic, DSP chain | 10/15-band, DSP plug-ins | 10-band |
| Tiling layout | Resize, split, place any view, by mouse or keyboard | Any number of panes, in its layout editor | Panels can be moved | Not listed |
| Visualizer | 9 GPU styles | Spectrum, oscilloscope | Add-ons | Not listed |
| Themes | 95 built-in, or matched to the album art | Layout editing, dark mode | Skins | 24 built-in, custom, from a cover |
| Mixes | Made each day from your library | Not listed | Auto DJ, playlist mixers | From an album, artist or the queue |
| Smart playlists | Yes | Yes (autoplaylists) | Yes (auto-playlists) | Named on its site, no details |
| Favourites and star ratings | Yes | Ratings with an add-on | Yes | Favourites; stars on servers that have them |
| Tag editing | Yes, with undo (computers only) | Yes | Yes | Yes |
| Tags looked up online | MusicBrainz (computers only) | MusicBrainz, with an add-on | Yes | Not listed |
| Duplicates | Finds and removes them (computers only) | Removes them from a playlist | Yes | Not listed |
| Lyrics | Synced (`.lrc`, tags, LRCLIB if you turn it on) | Add-on | Synced | Synced, word by word |
| Search by lyrics | Lyric Finder: type a few words, press a song, and it plays from just before that line | Not listed | With a custom search | Not listed |
| Listening stats | Recap, CSV export | Play counts, with an add-on | Play counts | Week, month, year |
| Library follows folder changes | Yes (live) | Yes | Yes | On rescan |
| ReplayGain | Track or album, scans songs without it | Yes | Yes | Yes |
| Crossfade | Yes, but not within an album or in a room | Add-on | Yes | Yes (desktop) |
| Gapless playback | Yes | Yes | Yes | Yes |
| Sleep timer | Yes | Add-on | Yes (auto-shutdown) | Yes |
| M3U import / export | Yes | Yes | Yes | Yes |
| System media controls | Windows, Linux, Android | Yes | Yes | Yes |
| Mini player | Yes, with your library as a list (computers only) | Add-on | Yes | Yes |
| Discord status | Yes (computers only) | Add-on | Add-on | Yes |
| Output device | Yes (computers only), but **no** exclusive mode | Yes, WASAPI exclusive | Yes, WASAPI and ASIO | Yes, exclusive ALSA on Linux |
| CUE sheets | **No** | Yes | Yes | Not listed |
| Scrobbling | **No** | Add-on | Last.fm | ListenBrainz, Libre.fm, Last.fm with a plug-in |
| Streaming, servers, radio | **No** | Internet radio, local network | Radio, podcasts, SoundCloud | Jellyfin, Subsonic, Nextcloud, SMB, YouTube Music, Apple Music, Spotify, SoundCloud, radio |
| CD ripping, converting | **No** | Yes | Yes | CD ripping |

Checked on 25 December 2026, and the rows "Search by lyrics" and "Mini player"
on 26 December. "Not listed" means it was not found in the places
below, not that it cannot be done. "Add-on" is a separate download.
Something wrong or out of date? [Open an issue](https://github.com/re-ton618/618player/issues).

- **foobar2000:** its [site](https://www.foobar2000.org/), [change log](https://www.foobar2000.org/changelog), [components](https://www.foobar2000.org/components) (sync: [Onewaysync](https://www.foobar2000.org/components/view/foo_ows)), [autoplaylists](https://wiki.hydrogenaudio.org/index.php?title=Foobar2000:Autoplaylist), [foo_timesleep](https://github.com/yuki-kanemaru/foo_timesleep) and [Foobar Miniplayer](https://github.com/th3-z/fb2k-miniplayer)
- **MusicBee:** its [site](https://getmusicbee.com/) and [wiki](https://musicbee.fandom.com/) (sync: [Devices](https://musicbee.fandom.com/wiki/Devices), search by lyrics: [Searching](https://musicbee.fandom.com/wiki/Searching) and [Lyrics](https://musicbee.fandom.com/wiki/Lyrics), [Mini Player](https://musicbee.fandom.com/wiki/Mini_Player))
- **Kopuz:** its [features](https://kopuz.moe/features), [releases](https://github.com/Kopuz-org/kopuz/releases) and the [source of 1.4.0](https://github.com/Kopuz-org/kopuz/tree/v1.4.0)

## What goes online

There is no account and no server of ours. The app connects for these:

| | |
| --- | --- |
| Updates | It asks GitHub for a newer version |
| Listen Together | While you are in a room, its players connect to each other. Where they cannot do so directly, it goes through a relay of [n0](https://n0.computer). The host's app sends the songs. Everyone in the room can learn the others' network addresses, the host's next songs and what each guest may queue, so that the room can go on without its host |
| Trusted friends | Only once you have some: the app looks whether one of them has a room open. They can tell when your app is open and learn your network address. n0 can tell which addresses belong together |
| Lyrics | Off until you turn it on in Settings > Library. Then the title, artist, album and length of a song without lyrics go to [LRCLIB](https://lrclib.net) when it plays. While the Lyric Finder tab is open, also behind another tab, those of every song without lyrics in your library go there, one song after another |
| Sync | Nothing goes online. Two devices you paired with a six-digit code talk to each other on your own network, through no server. Your play history goes only between those two, in a sync you start |
| MusicBrainz | Only when you look a song or album up: its title, artist, album, MusicBrainz ids and number of tracks go to [MusicBrainz](https://musicbrainz.org). The cover comes from the [Cover Art Archive](https://coverartarchive.org) |
| Discord status | On computers, while Discord runs, unless you turn it off in Settings > Status: Discord gets what plays, and its cover is looked up on iTunes unless you choose the app icon instead |
| VRChat status | Off until you turn it on in Settings > Status. What plays goes to the VRChat on your computer, or on the device whose address you give, and VRChat shows it to the people around you. Only with "Hide in club worlds" on, a public list of worlds is fetched from [GitHub](https://github.com/cyberkitsune/chatbox-club-blacklist). Only with "Avatar controls" on, the app announces itself on your own network, which is how VRChat finds it |
| Mornye | Only once paired: your searches go to Deezer's catalog, and what you pick goes to your Mornye |

## Mornye

[Mornye](https://mornye.com) is a separate, open-source app by other people. In
its own words, it "matches a song from a link or a name across music catalogs,
then fills in cover art, synced lyrics, ISRC and the rest of the tags."

If you run it on a computer of yours, 618player on a computer can pair with it
over your network, ask it to fetch songs and show how far it is. Which sources
it uses is set in Mornye. Pairing takes Mornye 5.6.0 or newer: open
**Mornye on your phone** there, and type its address and code in
Settings > Library.

## VRChat

618player on a computer can show what plays in VRChat's chatbox, over your
head. Turn on OSC in VRChat (Action Menu > Options > OSC > Enabled), then
"Show what plays" in Settings > Status > VRChat. There you also choose what it
says and in what order, and how it looks. While it is off, nothing of it runs.

- **Avatar controls** play, pause, skip, shuffle, repeat, seek and change the
  volume from your avatar's menu. They use the same avatar parameters as
  VRCOSC's media module (`VRCOSC/Media/...`), so the
  [prefabs](https://vrcosc.com/docs/downloads#prefabs) made for it work here.
- **On a Quest** or another device: type its address on your network under
  "Address".
- If VRCOSC runs too, turn its media module off, or both write to the chatbox.

This is a port of the media module of
[VRCOSC](https://github.com/VolcanicArts/VRCOSC) by VolcanicArts, which is
GPL-3.0 as this app is.

## Keyboard

The panes are worked as a tiling window manager works windows. The keys
come in three presets, Omarchy, i3 and Vim, held with **Ctrl+Shift** (or
**Alt**, the default on Windows), so they stay clear of your window
manager's own. Settings > Keybinds switches the preset and the modifier,
and changes any single key. These are the Omarchy ones:

| Keys | |
| --- | --- |
| Ctrl+Shift+arrows | Focus the pane on that side |
| Ctrl+Shift+Enter, Alt+Shift+Enter | Split right, split down, and pick the view that goes there |
| Alt+Shift+arrows | Swap the pane with the one on that side |
| Ctrl+Alt+Shift+arrows | Move the tab to the pane on that side, or into a new one at the edge |
| Ctrl+Shift+= and −, Alt+Shift+= and − | Wider and narrower, taller and shorter, by 5% |
| Ctrl+Shift+R | A third, a half, two thirds of the width |
| Ctrl+Shift+B, J, F | All panes equal, turn the split, fill the workspace |
| Ctrl+Shift+T, Ctrl+Shift+W | Open a view, close the tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next and previous tab |
| Space, Ctrl+← and →, Shift+← and → | Play or pause, previous and next, back and forward 5 seconds |
| Ctrl+A, Escape | Select every song of a list, let go of them. Ctrl and Shift with a click select some |
| Ctrl+↑ and ↓, Ctrl+S, Ctrl+R, Ctrl+F | Volume, shuffle, repeat, search (Enter goes back to the pane) |
| Ctrl+L | Show in Library: the song that plays, in the list in front or in the Library |
| Ctrl+M | Open the mini player, and go back to the full window |

## Mini player

On computers, a small window can take the place of the full one: what plays,
its controls, and your library as a list. **Ctrl+M**, the File menu or
`>mini player` opens it, and closing it closes the app. Settings > Mini player
has its text size, and the columns of its list in the order you want them.

On Windows it stays on top unless you turn that off. Linux gives apps no way to
ask for it, so on Hyprland and other tiling window managers a window rule is
how it floats and stays on top. The window's title is always `618 Player Mini`.
For Hyprland, in its Lua config:

```lua
hl.window_rule({ name = "618-player-mini", match = { title = "^618 Player Mini$" }, float = true, pin = true })
```

`pin` keeps it in sight on every workspace. It opens in the size it had last,
in the middle of the screen. To have it open somewhere else, here at the bottom
right, add this before the closing brace:

```lua
, move = "monitor_w-window_w-20 monitor_h-window_h-80"
```

Leave some room above or below it, as here: without its list the window is low,
and it grows both ways while it asks you something. Set no `size`: larger text
and more columns make the window wider by themselves, and a rule's size gets in
the way.

## Search

Words find songs by any tag or the path, with or without accents. Filters
narrow it down, and are offered as you type:

```text
artist:bjork year:1990-1999 genre:"post rock" rating:>=4 fav -live
```

- `artist`, `albumartist`, `album`, `title`, `genre` and `format` ask for text, or for all of it with `=`: `genre:=rock`.
- `year`, `rating`, `plays` and `length` take `5`, `>5`, `<=5` or `5-10`: `length:>5:00`.
- `played` and `changed` (the file) take `7d`, `>1y`, `today` or a date: `played:2024-05`. `played:never` finds what was never played.
- `fav` finds favourites, and a minus leaves out what follows it.

**+** in the Playlists tab makes a smart playlist: one that fills itself by
such rules, in an order and up to a length you choose. Any search can be
kept as one, there or with `>save search`. Sorted at random, it is in a new
order each day.

A `>` runs commands instead: `>stats`, `>theme nord`, or anything the keys do.

Lyrics are searched in a tab of their own, **Lyric Finder** in the + menu. Type
a few words that follow each other, press a song, and it plays from 5 seconds
before that line, or from its start if its lyrics have no times.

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
goes through ALSA, which PipeWire and PulseAudio both serve; a device you
choose in Settings > Playback is played on through either of them directly
(on PipeWire, with `pipewire-pulse`).

### Android (8.0+, 64-bit)

Open the **`.apk`** on your phone and allow it to install. The app updates
itself from inside the app.

- **Android 10** does not let the app read the music on the phone, so the
  library stays empty there. Older and newer versions do.
- **To receive songs in Sync**, a phone needs Android 11 or newer. Android 8
  and 9 can only send.
- **Only on computers:** editing tags, MusicBrainz, Duplicates, deleting files,
  Mornye, the Discord and VRChat status, the mini player and choosing the
  output device.

### macOS

The source builds against NSH's macOS backend with `cargo run`. There is no
release for macOS yet, and it has no system media controls.

## Join links

A room in Listen Together has a link that opens 618player on a friend's
device. This section is for developers of bots, embeds and other apps that
pass such links on.

```text
player618://join/1?room=618room1-<128 hex digits>&host=Alex
```

| Part | |
| --- | --- |
| `player618://join/` | A link to a room |
| `1` | The version of the format |
| `room` | The room's join code, the same one that can be pasted into the app |
| `host` | What the host calls itself, at most 40 characters. Left out when it has no name |

- **A link is private.** It contains the room's invite: whoever has the link
  can ask to be let in. Show it only where its sender did, and do not log it,
  index it or send it to a link preview service.
- **`host` is a claim, not a fact.** Anyone can write any name into a link.
- A link only opens the app. It never joins a room by itself. It stops
  working when the room closes or gets another host, who has a new link.
- Pass a link on as it is. If you write one, percent-encode the name as
  UTF-8 (`Ada%20Lovelace`; `+` is read as a space too). `room` and `host`
  can come in either order.
- The app refuses a link with any other part, a part given twice, a name that
  is too long, or more than 1024 bytes in all. Do not add tracking parameters.
- The format of version 1 will not change. Anything new gets a new version
  number, and an app that does not know that version says so instead of
  guessing. Check the version before you read the rest.

Discord makes the link clickable only between angle brackets:
`<player618://join/1?room=…>`. Many other chat apps link no scheme of an
app at all, so put the join code next to the link: it can always be pasted
into Listen Together, also where the app could not register the scheme.

The app registers `player618://` for your user when it runs (on Android, when
it is installed). With several copies on one computer, Windows opens links
with the one started last.

## Development

You need **Rust 1.97+** and the **`nsh`** command, version 0.11.0
([nsh.dev](https://nsh.dev)). On Linux you also need GTK 4 and ALSA.

```sh
cargo run      # the desktop build
nsh run        # the same app on NSH's development host, with hot reload
cargo test     # the library, the audio engine and the UI, headless
```

## Contributing

Bug reports and pull requests are welcome on [GitHub Issues](https://github.com/re-ton618/618player/issues). If the app misbehaves, Settings > Debug collects debug information you can copy into a bug report. For code, the Development section above builds the app and runs the tests headless.

## Community

- [the618.app/618player](https://the618.app/618player) — the app's home page
- [Releases](https://github.com/re-ton618/618player/releases) — installers and changelogs
- [Native Shell](https://nsh.dev) — the framework 618player is built on

## License

[GPL-3.0](LICENSE).
