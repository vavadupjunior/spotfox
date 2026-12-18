<p align="center">
  <img src="ui/icons/app.svg" width="96" alt="Spotfox logo">
</p>

<h1 align="center">Spotfox</h1>

<p align="center">
  <strong>Your Spotify library, in a light and lovely desktop app.</strong><br>
  <sub>Native · Fast · Ad-free · Themeable &mdash; built with Rust and Slint</sub>
</p>

<p align="center">
  <img alt="Platforms: Windows, macOS, Linux" src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-0078D6?style=for-the-badge">
  <img alt="Rust 2024" src="https://img.shields.io/badge/Rust-2024-DEA584?style=for-the-badge&logo=rust&logoColor=white">
  <img alt="License: GPL-3.0-only" src="https://img.shields.io/badge/license-GPL--3.0--only-3DA639?style=for-the-badge">
</p>

<p align="center">
  <a href="#-install"><b>Install</b></a> &middot;
  <a href="#-features">Features</a> &middot;
  <a href="#-settings-at-a-glance">Settings</a> &middot;
  <a href="#-shortcuts-and-gestures">Shortcuts</a> &middot;
  <a href="#-faq">FAQ</a>
</p>

---

**Spotfox** is an unofficial desktop player for Spotify. It focuses on the things you do every day &mdash; browsing your library, playing music, reading lyrics &mdash; and does them in a calm, polished window that uses a fraction of the resources of the official app.

- **Ad-free.** No audio ads, no banners, no upsell pop-ups &mdash; just your music.
- **Light.** One process, about 130&ndash;190 MB of RAM, a 35 MB executable. [See the numbers.](#-resource-usage)
- **Lovely.** 15 themes, including *living* themes with gently animated scenes.
- **Complete.** Playlists, albums, artists, search, queue, synced lyrics, equalizer, Spotify Connect and media keys.
- **Standalone.** You don't need the Spotify desktop app installed.

> **Disclaimer:** Spotfox is an independent project. It is not affiliated with, endorsed by, or sponsored by Spotify AB.

<p align="center">
  <img src="assets/screenshots/theme-dark.jpg" width="100%" alt="Spotfox Home"><br>
  <sub>Home &mdash; greeting, shortcuts, mixes and recently played</sub>
</p>

---

## 📦 Install

### Download

Get the file for your system from the [**Releases**](https://github.com/vavadupjunior/spotfox/releases/latest) page:

| System | File | Then |
|---|---|---|
| **Windows** 10 / 11 (x64) | `Spotfox-win64.zip` | Extract it anywhere and run `Spotfox.exe`. |
| **macOS** 11 or later (Apple Silicon and Intel) | `Spotfox-macOS.dmg` | Open it and drag Spotfox into Applications. |
| **Linux** (x86_64) | `Spotfox-x86_64.AppImage` | Make it executable (`chmod +x Spotfox-x86_64.AppImage`) and run it. |

Then **sign in** with your Spotify account (Free or Premium) &mdash; sign-in opens in your browser. That's it: your playlists appear in the sidebar and your Home page fills in.

<details>
<summary><strong>macOS says Spotfox "can't be opened"</strong></summary>

Spotfox isn't notarized by Apple yet, so macOS asks before the first launch. Open **System Settings &rarr; Privacy &amp; Security**, scroll down and click **Open Anyway** next to Spotfox. You only need to do this once.
</details>

### Build from source

**You'll need** [Rust](https://rustup.rs/) (stable, with Rust 2024 support), plus:

| System | Also install |
|---|---|
| Windows | Visual Studio Build Tools with the **Desktop development with C++** workload, and [LLVM](https://github.com/llvm/llvm-project/releases) (`winget install LLVM.LLVM`) |
| macOS | The Xcode command line tools: `xcode-select --install` |
| Linux (Debian / Ubuntu) | `sudo apt install build-essential pkg-config libssl-dev libasound2-dev libfontconfig1-dev libxkbcommon-dev libclang-dev` |

**Build**

```sh
# Optimized build, as published in Releases
cargo build --release
./target/release/spotfox        # Windows: .\target\release\spotfox.exe
```

**While developing**, use the `fast` profile: it's just as optimized at runtime, but skips link-time optimization and recompiles only what changed, so rebuilds take seconds to a minute instead of several minutes.

```sh
cargo build --profile fast
./target/fast/spotfox
```

Run the tests with `cargo test --profile fast --lib`. The packages in Releases are made by [`packaging/`](packaging) and the [Build workflow](.github/workflows/release.yml).

---
## ✨ Features

### 🎧 Listening

| Feature | Details |
|---|---|
| **No ads** | Nothing interrupts your music: no audio ads, banners or pop-ups. |
| **Player** | Play/pause, previous/next, seek, volume, shuffle and repeat (off / all / one). |
| **Gapless playback** | Albums and DJ mixes flow from one track to the next without a silent gap. |
| **Instant skipping** | The next track is prepared in the background, so **Next** responds right away. |
| **Audio quality** | Automatic, or choose Normal (96 kbps), High (160 kbps), Very High (320 kbps, Premium) or Lossless (FLAC up to 24-bit / 44.1 kHz, Premium). |
| **Equalizer** | 6 bands, a preamp and 20 presets (Bass booster, Rock, Spoken word and more), applied live. |
| **Volume normalization** | Every song plays at a similar loudness. |
| **Playback speed** | Something the official app doesn't have: play songs *sped up* or *slowed*, from 0.5× to 1.5×, with presets (Slowed, Sped Up, Nightcore). Tempo and pitch change together, like the edits on TikTok or SoundCloud, or turn on **Keep original pitch** to change the tempo alone. |
| **Queue** | A **Now Playing / Next Up** page; add any track with **Add to Queue**. |
| **Picks up where you left off** | Close Spotfox mid-song: next time, the same song waits paused at the same moment, with your queue, shuffle and repeat. Press **Play** and it carries on. |
| **Spotify Connect** | Spotfox shows up as a device, with its track, state and volume. |

<p align="center">
  <img src="assets/screenshots/lyrics.jpg" width="100%" alt="Lyrics view"><br>
  <sub>Lyrics &mdash; synced, centered, click a line to jump to it</sub>
</p>

### 📚 Your library

| Feature | Details |
|---|---|
| **Home** | A personal greeting, playlist shortcuts, recently played, your mixes, top tracks and artists. |
| **Liked Songs** | Like/unlike, sort by date added, title, artist, album or duration. |
| **Search in a list** | Find a song in Liked Songs, a playlist or an album by title, artist or album, as you type (accents optional). |
| **Playlists** | Play, shuffle, sort, create, rename, delete, add and remove tracks, follow and unfollow. |
| **Albums & artists** | Full album pages; artist pages with popular tracks, discography, *Fans Also Like* and biography. |
| **Search** | Songs, artists, albums and playlists, with a top result, filters and recent searches. |
| **Lyrics** | Time-synced lyrics that follow the song; click any line to jump there. |

<p align="center">
  <img src="assets/screenshots/compact.jpg" width="100%" alt="Liked Songs"><br>
  <sub>Liked Songs &mdash; sorting, compact view and the playback speed (1.25&times;)</sub>
</p>

### 🎨 Look and feel

| Feature | Details |
|---|---|
| **15 themes** | Light and dark classics, plus six *living* themes: Evergreen valley, Frost snow, Aurora, Sakura petals, Rainfall and Bubblegum hearts. |
| **List or compact view** | Show songs with their covers, or in tight compact rows that fit more on screen. |
| **Smooth everywhere** | Pages you've visited come back instantly, scrolled where you left them. |
| **Clear messages** | When you're offline or a page can't load, Spotfox says so and offers **Try Again**. Empty lists tell you what to do next. |
| **At home on your system** | Media keys and the system's player controls work out of the box: the Windows media overlay, Now Playing on macOS, the media controls of GNOME, KDE and other Linux desktops. |

<p align="center">
  <img src="assets/screenshots/theme-aurora.jpg" width="100%" alt="Aurora living theme"><br>
  <sub>Aurora, one of the six living themes &mdash; northern lights drift behind the window</sub>
</p>

---

## ⚙️ Settings at a glance

Open **Settings** from the sliders button at the bottom of the sidebar.

| Setting | What it does |
|---|---|
| **Appearance** | Pick a theme. Themes marked ✦ are *living* themes with an animated scene. |
| **Audio quality** | **Automatic** uses the best Ogg quality your account allows (up to 320 kbps). Very High and **Lossless** (FLAC up to 24-bit / 44.1 kHz) need Premium; Free accounts go up to High (160 kbps). Applies to upcoming tracks. |
| **Normalize volume** | Levels loudness between songs. Applies from the next track. |
| **Equalizer** | Turn it on, pick a preset or drag the points of the curve. Use **Preamp** to lower the overall level if boosted bands distort. |
| **Device name** | How this computer appears in Spotify Connect. |
| **Account** | Your profile and plan. **Edit Profile** changes your Spotify display name and profile picture; **Log Out** signs you out. |

<p align="center">
  <img src="assets/screenshots/equalizer.jpg" width="100%" alt="Equalizer and audio quality"><br>
  <sub>Sound &mdash; audio quality, normalization and the 6-band equalizer</sub>
</p>

<details>
<summary><strong>Audio quality options</strong></summary>

| Option | Bitrate | Data use |
|---|---:|---:|
| Automatic | best allowed | &mdash; |
| Normal | 96 kbps | ~0.04 GB/hour |
| High | 160 kbps | ~0.07 GB/hour |
| Very High *(Premium)* | 320 kbps | ~0.14 GB/hour |
| Lossless *(Premium)* | FLAC 24/16-bit &middot; 44.1 kHz | up to ~1 GB/hour |

Lossless is opt-in: **Automatic** stays on Ogg Vorbis (up to 320 kbps). If a track or account has no FLAC stream, Lossless falls back to the best Ogg quality available. Lossless tracks are much larger, so the default 512 MB audio cache holds fewer of them.

</details>

---

## ⌨️ Shortcuts and gestures

| Shortcut | Action |
|---|---|
| `Space` | Play / pause |
| `Ctrl` + `←` / `→` | Previous / next track |
| `←` / `→` | Back / forward 5 seconds |
| `Ctrl` + `↑` / `↓` | Volume up / down |
| `Ctrl` + `L` | Like / unlike the current track |
| `/` | Search |
| `Ctrl` + `F` | Search inside the playlist, album or Liked Songs you're on (elsewhere: Search) |
| `Esc` | Close the current panel or go back |
| `Ctrl` + `/` | Show all keyboard shortcuts |

**With the mouse**

- **Right-click a track** &rarr; add to a playlist or the queue, copy its link, go to the artist or album.
- **Right-click a playlist** in the sidebar &rarr; play it, copy its link, edit its details, delete it, or remove it from your library.
- **Double-click a track** to play it.
- **Magnifier** next to the sort button on a playlist, album or Liked Songs &rarr; search inside it. The same menu switches between **List** and **Compact** view.
- **1× pill** in the player bar &rarr; playback speed. It turns accent-colored while a speed other than 1× is on.
- **Equalizer curve:** drag a point to change a band, scroll over it for fine steps, double-click to reset it to 0 dB.
- **Lyrics:** click a line to jump to that moment.

---

## ❓ FAQ

<details>
<summary><strong>Do I need Spotify Premium?</strong></summary>

No. Free and Premium accounts both work. Premium unlocks Very High (320 kbps) and Lossless (FLAC); Free accounts play at up to 160 kbps.
</details>

<details>
<summary><strong>Are there ads?</strong></summary>

No. Spotfox never plays audio ads and shows no banners or upgrade pop-ups.
</details>

<details>
<summary><strong>Do I need the Spotify desktop app?</strong></summary>

No. Spotfox plays music on its own. A large Spotify update can occasionally require a Spotfox update.
</details>

<details>
<summary><strong>Do I need a Spotify developer account or a Client ID?</strong></summary>

No. Sign in with your usual Spotify account and that's it: there is no developer app to create and nothing to configure. Spotfox talks to Spotify the way the official desktop app does.
</details>

<details>
<summary><strong>Does Spotfox support lossless audio?</strong></summary>

Yes, on Premium accounts. Pick **Lossless** under **Settings → Audio quality**; Spotfox plays FLAC streams up to 24-bit / 44.1 kHz when available and falls back to Ogg Vorbis (up to 320 kbps) otherwise.
</details>

<details>
<summary><strong>Can I speed songs up or slow them down?</strong></summary>

Yes. Click the **1×** pill in the player bar and pick a preset (Slowed 0.8×, Sped Up 1.25×, Nightcore 1.35×) or drag the slider between 0.5× and 1.5×. As in sped-up and slowed edits, the pitch follows the speed; turn on **Keep original pitch** in the same panel to change only the tempo. Your choice is kept until you change it, and applies to every song, gapless transitions included.
</details>

<details>
<summary><strong>Can I see what I'm playing on Discord?</strong></summary>

Yes. Spotfox reports playback through Spotify Connect, so Discord's own Spotify connection can show it.
</details>

<details>
<summary><strong>How do I reset everything?</strong></summary>

Close Spotfox, then delete its settings folder (settings and sign-in) and, if you like, its cache folder (cache and logs); see [Files and configuration](#-files-and-configuration) for where they are on your system. You'll be asked to sign in again on the next launch.
</details>

---

## 📊 Resource usage

Compared with Spotify desktop on the same track, Spotfox uses **1 process instead of 7**, about **5&times; less RAM** and about **3&times; less disk space**.

| | Spotify desktop `1.3.13.2972` | Spotfox `0.1.0` |
|---|---:|---:|
| Running processes | 7 | **1** |
| Memory, idle (working set, avg) | 1,000 MB | **129 MB** |
| Memory, playing (working set, avg) | 953 MB | **187 MB** |
| Private memory, idle (avg) | 778 MB | **165 MB** |
| Private memory, playing (avg) | 734 MB | **211 MB** |
| CPU, idle (% total / % of one core) | 0.05% / 0.7% | 0.03% / 0.4% |
| CPU, playing (% total / % of one core) | 0.04% / 0.6% | 0.09% / 1.5% |
| Application size | 447 MB | **35 MB** |
| Local data / cache on test PC | 1.31 GB | **563 MB** |
| Total disk footprint | ~1.76 GB | **~0.60 GB** |

<details>
<summary><strong>How this was measured</strong></summary>

Measured on an AMD Ryzen 7 9800X3D, with both apps open and playing the same song. Results will vary from one computer to another.

</details>

---

## 📁 Files and configuration

Everything important is in **Settings**. For the curious, here's where Spotfox keeps its files:

| | Windows | macOS | Linux |
|---|---|---|---|
| **Settings folder** | `%APPDATA%\Spotfox\config\` | `~/Library/Application Support/Spotfox/` | `~/.config/spotfox/` |
| **Cache folder** (audio cache, logs) | `%LOCALAPPDATA%\Spotfox\cache\` | `~/Library/Caches/Spotfox/` | `~/.cache/spotfox/` |

In the settings folder: `config.toml` (your settings), the sign-in tokens, and `playback.json` (where you left off: queue, song and position).

<details>
<summary><strong>Handy <code>config.toml</code> keys</strong></summary>

| Key | Meaning |
|---|---|
| `theme` | Name of the active theme |
| `audio_quality` | `0` = Automatic, `96`, `160`, `320` (kbps) or `1000` = Lossless (FLAC) |
| `volume` | Volume slider position, `0` to `1` (the sound level follows a perceptual curve, so quiet settings are easy to reach) |
| `normalization` | `true` / `false` |
| `audio_cache_mb` | Audio cache size in MB (default `512`, `0` to disable) |
| `device_name` | Spotify Connect device name |
| `eq_enabled`, `eq_preamp`, `eq_bands`, `eq_preset` | Equalizer state |
| `playback_speed` | Playback speed, `0.5` to `2.0` (`1.0` = normal) |
| `compact_rows` | `true` for the compact song list |

Close Spotfox before editing the file by hand.
</details>

---

## 🚧 Known limitations

- Linux builds are for x86_64 only (no ARM yet). The macOS app isn't notarized by Apple yet.
- Music only: no podcasts, audiobooks or local files.
- No crossfade or dedicated offline mode (recently played tracks are cached, though).
- Lyrics highlight line by line, not word by word.
- Spotfox can't remote-control other Spotify Connect devices.

---

## 📜 License

[GPL-3.0-only](https://www.gnu.org/licenses/gpl-3.0.html).

Spotfox is an independent, unofficial project and is not affiliated with Spotify AB. Use it only with your own account and in a way permitted by the applicable terms and laws.

<p align="center">
  <br>
  <sub>Made with care for people who love their music library. 🎶</sub>
</p>
