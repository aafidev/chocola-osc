<p align="center">
  <img src="chocola_icon.png" width="120" alt="Chocola" />
</p>

<h1 align="center">Chocola</h1>

<p align="center">
  A VRChat companion for Windows — desktop and SteamVR dashboard.
  <br /><br />
  <a href="https://github.com/aafidev/chocola-osc/releases/latest"><img src="https://img.shields.io/github/v/release/aafidev/chocola-osc?label=download&color=8b5e3c" alt="Latest release" /></a>
  <img src="https://img.shields.io/badge/platform-Windows-555" alt="Windows" />
  <img src="https://img.shields.io/badge/made%20with-Rust-555" alt="Rust" />
</p>

---

Music in the chatbox, Discord status, audio-reactive shaders, friends, and playspace height — one small native app.

## What it does

- **Now playing.** Spotify when you're signed in, otherwise whatever Windows is playing (YouTube, SoundCloud, foobar…). Cover art, play / pause / skip / seek. Shows in the VRChat chatbox and on a SteamVR overlay.
- **Discord status.** In VRChat: world, thumbnail, instance type, player count, *View world* button. Outside VRChat: the track you're listening to, with a progress bar.
- **Shader Audio.** Captures one app or a device and sends loudness + four bands to your avatar over OSC, so reactive shaders work even without world AudioLink.
- **Friends.** VRCX-style hub: presence, activity feed, requests, search, profiles.
- **Playspace height.** Raise or lower yourself in SteamVR from the desktop or the dashboard. Offsets are always from your original origin, so they don't drift.
- **Extras.** Weather in the chatbox. Audio downloads (YouTube, SoundCloud, Bandcamp — anything yt-dlp supports), with optional chatbox progress. Fonts cover Japanese, Chinese, Korean, Thai, and emoji.

## Install

1. Download **`Chocola-x.y.z-x86_64.msi`** from [Releases](https://github.com/aafidev/chocola-osc/releases/latest).
2. Run it. It upgrades an older install in place; settings stay in `%APPDATA%\Chocola`.
3. In VRChat: **Action Menu → Options → OSC → Enabled**.

The installer is signed with a personal certificate, so SmartScreen may say *Unknown publisher*. **More info → Run anyway** is normal for this build.

| Feature | Needs |
|---|---|
| SteamVR overlay, playspace | SteamVR running |
| Spotify control | Your own Spotify app (below) |
| Weather | Free [OpenWeatherMap](https://openweathermap.org/api) key |
| Audio downloads | [yt-dlp](https://github.com/yt-dlp/yt-dlp) and ffmpeg on `PATH` |

## Setup

### Spotify

1. Create an app in the [Spotify developer dashboard](https://developer.spotify.com/dashboard).
2. Add redirect URI `http://127.0.0.1:8000/callback`.
3. On Chocola's **Music** page, paste Client ID and Secret under *Spotify app keys*, then sign in. The browser opens; Chocola catches the login on its own.

### Shader Audio

Chocola sends these avatar floats (0–1):

| Parameter | |
|---|---|
| `ChocolaAmp` | overall loudness |
| `Bass`, `LowMid`, `HighMid`, `Treble` | frequency bands |

Wire them to your shader's materials, or use the scripts in [`unity/`](unity) if the shader reads AudioLink's `_AudioTexture`.

**Perplexity:** on the Shader Audio page, pick your avatar project and press *Install in Unity*. Chocola downloads the signed package from [aafidev/PerplexityShader](https://github.com/aafidev/PerplexityShader), verifies it, and opens Unity's import window (starting Unity if needed).

### Weather

Settings → Weather API — paste your OpenWeatherMap key. Location is looked up from your IP once per session (HTTPS).

## Privacy

Keys and logins are encrypted with Windows DPAPI (`%APPDATA%\Chocola\secrets.dpapi`), tied to your Windows account. No telemetry. Chocola only talks to VRChat, Spotify, Discord (local pipe), OpenWeatherMap, and an IP location lookup.

## Building

[Rust](https://rustup.rs) stable, MSVC toolchain, Windows:

```sh
git clone https://github.com/aafidev/chocola-osc.git
cd chocola-osc
cargo run --release
```

Installer (needs [cargo-wix](https://github.com/volks73/cargo-wix) and WiX v3):

```sh
./build-installer.sh --self-signed
```

Optional pre-commit hook (blocks secret files / token-shaped lines):

```sh
git config core.hooksPath .githooks
```

---

<sub>Not affiliated with VRChat, Spotify, or Discord.</sub>
