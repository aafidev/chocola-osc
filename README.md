<div align="center">

<img src="chocola_icon.png" width="128" alt="Chocola icon" />

# Chocola

**A VRChat companion for Windows, on your desktop and in the SteamVR dashboard.**

[![Latest release](https://img.shields.io/github/v/release/aafidev/chocola-osc?label=release&color=8b5e3c&style=flat-square)](https://github.com/aafidev/chocola-osc/releases/latest) [![Chocolatey](https://img.shields.io/badge/choco%20install-chocola-5c3d2e?style=flat-square)](https://community.chocolatey.org/packages/chocola) ![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-6b6b6b?style=flat-square) ![Made with Rust](https://img.shields.io/badge/made%20with-Rust-6b6b6b?style=flat-square)

[Install](#install) · [Setup](#setup) · [Privacy](#privacy) · [Building](#building)

</div>

<br />

Chocola puts your music in the chatbox, your world in your Discord status and your desktop audio into your avatar's shaders, plus a handful of smaller things I wanted while playing. It's one small native app, written in Rust.

## What it does

The part I use most is **now playing**. Chocola follows Spotify when you're signed in, and otherwise whatever Windows is playing (YouTube in a browser, SoundCloud, foobar, anything that shows up in the Windows media controls). You get the cover, play/pause/skip/seek, and the track in your VRChat chatbox and on a SteamVR overlay. The Music page moves with the song too: the background picks up colours from the cover and pulses on the bass.

**Discord status** shows your world, its thumbnail, the instance type and player count, plus a *View world* button. Outside VRChat it shows the track you're listening to.

**Shader Audio** captures one app or one audio device and sends loudness and four frequency bands to your avatar over OSC. Audio-reactive shaders then work in worlds without AudioLink.

**Friends** is a VRCX-style page with presence, an activity feed, friend requests, search and profiles.

**Playspace height** raises or lowers you in SteamVR from the desktop or the dashboard. Offsets are always measured from your original origin, so they don't drift.

Smaller things:

- Weather in the chatbox.
- An audio downloader for anything yt-dlp supports, with optional progress in the chatbox.
- A VRChat video cache: flip one switch on the Downloader page. Videos you've watched before then load straight from your PC instead of streaming, and new ones save to `Videos\VRChat Video Cache` the first time they play. It works like [VRCVideoCacher](https://github.com/EllyVR/VRCVideoCacher): Chocola stands in for VRChat's `yt-dlp.exe` and keeps the real one next to it. Videos still play normally when Chocola is closed, and turning the switch off puts VRChat's file back. The cache tab shows who queued each video and in which world (when the world's player logs it, as ProTV and USharpVideo do), and deletes videos nobody has played for a week, 30 days, 3 months or a year — your pick.
- VR battery levels sent to Home Assistant, with two blueprints (stop charging when full, charge after a session). Settings → Home Assistant.
- Nine themes. Switching between them fades instead of snapping.
- Fonts that cover Japanese, Chinese, Korean, Thai and emoji.

## Install

With [Chocolatey](https://community.chocolatey.org/packages/chocola):

```powershell
choco install chocola
```

Or grab `Chocola-x.y.z-x86_64.msi` from [Releases](https://github.com/aafidev/chocola-osc/releases/latest) and run it.

Either way, then turn on OSC in VRChat: **Action Menu → Options → OSC → Enabled**.

Chocola checks GitHub for new versions and downloads them in the background. When one is ready, a *Restart and update* button shows up and you don't need to come back here. `choco upgrade chocola` works too. Your settings live in `%APPDATA%\Chocola` and survive upgrades and reinstalls.

The installer is signed with my personal certificate, not a commercial one, so SmartScreen will probably say *Unknown publisher*. Click **More info → Run anyway**.

Some features need something extra:

| Feature | Needs |
|---|---|
| SteamVR overlay, playspace | SteamVR running |
| Spotify control | Your own Spotify app (see below) |
| Weather | A free [OpenWeatherMap](https://openweathermap.org/api) key |
| Audio downloads | [yt-dlp](https://github.com/yt-dlp/yt-dlp) and ffmpeg on `PATH` |
| Video cache | Saved videos play with nothing extra. Saving new ones needs yt-dlp on `PATH` (`winget install yt-dlp`); VRChat's copy is a cut-down build that can't download. ffmpeg on `PATH` gets you full-quality YouTube |
| VR batteries in Home Assistant | A Home Assistant URL and long-lived access token |

## Setup

### Spotify

1. Create an app in the [Spotify developer dashboard](https://developer.spotify.com/dashboard).
2. Add the redirect URI `http://127.0.0.1:8000/callback`.
3. On Chocola's Music page, paste the Client ID and Secret under *Spotify app keys*, then sign in. Your browser opens and Chocola picks up the login by itself.

### Shader Audio

Chocola sends these avatar floats, each 0 to 1:

| Parameter | |
|---|---|
| `ChocolaAmp` | overall loudness |
| `Bass`, `LowMid`, `HighMid`, `Treble` | frequency bands |

They're network-synced, so other players see your shaders react too. That costs 40 of your avatar's 256 synced bits.

Wire them to your shader's materials. If your shader reads AudioLink's `_AudioTexture`, the scripts in [`unity/`](unity) do that wiring for you.

If you use my Perplexity shader, go to the Shader Audio page, pick your avatar project and press *Install in Unity*. Chocola downloads the signed package from [aafidev/PerplexityShader](https://github.com/aafidev/PerplexityShader), checks the signature, and opens Unity's import window (starting Unity if it isn't open).

### Weather

Paste your OpenWeatherMap key on the Settings page under Weather. Chocola looks up your rough location from your IP once per session, over HTTPS.

## Privacy

Keys and logins are encrypted with Windows DPAPI in `%APPDATA%\Chocola\secrets.dpapi`, so only your Windows account can read them. There's no telemetry. Chocola talks to VRChat, Spotify, Discord (over a local pipe), OpenWeatherMap, an IP location lookup, and GitHub to check for updates and download shader packages. The video cache serves files to VRChat from `localhost` only. It only contacts Home Assistant if you set that up. Updates and shader packages are signature-checked before anything is installed, and an unsigned release is never installed.

## Building

You need Windows and [Rust](https://rustup.rs) stable with the MSVC toolchain.

```sh
git clone https://github.com/aafidev/chocola-osc.git
cd chocola-osc
cargo run --release
```

To build the installer you also need [cargo-wix](https://github.com/volks73/cargo-wix) and WiX v3:

```sh
./build-installer.sh --self-signed
```

The Chocolatey package is in [`chocolatey/`](chocolatey). `chocolatey/pack.ps1 <version>` builds it from a published GitHub release.

There's an optional pre-commit hook that blocks secret files and token-looking lines:

```sh
git config core.hooksPath .githooks
```

## License

Chocola is open source under the [MIT License](LICENSE). Forks are welcome; keep the copyright notice so the original gets credited. Bundled fonts and libraries keep their own licenses.

---

<div align="center"><sub>Made by Aayuri. Not affiliated with VRChat, Spotify or Discord.</sub></div>
