<p align="center">
  <img src="chocola_icon.png" width="120" alt="Chocola" />
</p>

<h1 align="center">Chocola</h1>

<p align="center">
  A VRChat companion app for Windows. Runs on the desktop and in the SteamVR dashboard.
  <br /><br />
  <a href="https://github.com/aafidev/chocola-osc/releases/latest"><img src="https://img.shields.io/github/v/release/aafidev/chocola-osc?label=release&color=8b5e3c" alt="Latest release" /></a>
  <img src="https://img.shields.io/badge/platform-Windows-555" alt="Windows" />
  <img src="https://img.shields.io/badge/made%20with-Rust-555" alt="Rust" />
</p>

---

Chocola puts the usual VRChat side tools in one place: music in the chatbox, Discord status, audio-reactive avatar shaders, a friends list and playspace height.

## What it does

- **Now playing.** Reads Spotify, or whatever Windows says is playing (YouTube in a browser, SoundCloud, foobar, etc.). Shows the song in your chatbox and on a SteamVR overlay, and you can play, pause, skip and seek from either.
- **Discord status.** While you're in VRChat it shows the world, its thumbnail, instance type and player count, with a button that opens the world page. When you're not in VRChat it shows the song you're listening to instead.
- **Shader Audio.** Listens to one app (or an audio device you pick) and sends loudness plus four frequency bands to your avatar over OSC. Audio-reactive shaders react to your music even in worlds without AudioLink.
- **Friends.** A friends page in the style of VRCX: who's online and where, an activity feed, friend requests, user search and profiles.
- **Playspace height.** Moves you up or down in SteamVR from the desktop or the dashboard. Every change is measured from your original height, so it doesn't creep over time.
- **Smaller things.** Weather in the chatbox, an audio downloader (YouTube, SoundCloud, Bandcamp — anything yt-dlp supports) that can announce its progress in your chatbox, and fonts that cover Japanese, Chinese, Korean, Thai and emoji in names and statuses.

## Install

**MSI.** Grab the `.msi` from the [latest release](https://github.com/aafidev/chocola-osc/releases/latest) and run it.

**winget** (from a clone of this repo, or after downloading the `winget/` folder):

```powershell
# one-time, as admin — unlocks install-from-folder on this PC
winget settings --enable LocalManifestFiles

# then:
.\winget\install.ps1
# or:
winget install --manifest .\winget\Aayuri.Chocola\0.4.9
```

`winget search chocola` only finds it in Microsoft's public catalog after the [submission PR](https://github.com/microsoft/winget-pkgs/pull/498294) is merged. Until then, install from the `winget/` folder as above. After installing, turn on OSC in VRChat (Action Menu > Options > OSC > Enabled).

The installer is signed with my own certificate, not a paid one, so SmartScreen will probably say "Unknown publisher". Click *More info* and then *Run anyway*.

Some features need extra setup:

| Feature | Needs |
|---|---|
| SteamVR overlay, playspace height | SteamVR |
| Spotify | Your own Spotify developer app (see below) |
| Weather | A free [OpenWeatherMap](https://openweathermap.org/api) key |
| Audio downloads | [yt-dlp](https://github.com/yt-dlp/yt-dlp) and ffmpeg on your PATH |

## Setup

### Spotify

1. Create an app in the [Spotify developer dashboard](https://developer.spotify.com/dashboard).
2. Add `http://127.0.0.1:8000/callback` as a redirect URI.
3. In Chocola, go to the Music page, paste the client ID and secret under *Spotify app keys* and sign in. Your browser opens, you approve it, and Chocola picks up the login on its own.

### Shader Audio on your avatar

Chocola sends these float parameters (0 to 1):

| Parameter | |
|---|---|
| `ChocolaAmp` | overall loudness |
| `Bass`, `LowMid`, `HighMid`, `Treble` | frequency bands |

Add them to your avatar and use them to drive your shader's material properties. If your shader reads AudioLink's `_AudioTexture`, the Unity scripts in [`unity/`](unity) build one from these bands so you don't have to edit the shader.

If you use my Perplexity shader you don't have to set any of that up by hand. On the Shader Audio page, pick your avatar project once and press *Install in Unity*: Chocola downloads the newest shader package from [github.com/aafidev/PerplexityShader](https://github.com/aafidev/PerplexityShader), checks that it's properly signed (it refuses unsigned packages), and hands it to Unity so the import window opens. Unity doesn't even need to be running; Chocola starts it for you.

### Weather

Paste your OpenWeatherMap key in Settings > Weather API. Your rough location is looked up from your IP once per session.

## Privacy

API keys and logins are encrypted with Windows DPAPI and stored in `%APPDATA%\Chocola\secrets.dpapi`, which only your Windows account can decrypt. There's no telemetry. The only services Chocola talks to are VRChat, Spotify, Discord (through its local pipe), OpenWeatherMap and an IP location lookup.

## Building

You need [Rust](https://rustup.rs) with the MSVC toolchain.

```sh
git clone https://github.com/aafidev/chocola-osc.git
cd chocola-osc
cargo run --release
```

To build the installer you also need [cargo-wix](https://github.com/volks73/cargo-wix) and WiX Toolset v3:

```sh
./build-installer.sh --self-signed
```

If you're going to commit, enable the pre-commit hook. It stops you from committing key files or tokens by accident:

```sh
git config core.hooksPath .githooks
```

---

<sub>Chocola isn't affiliated with VRChat, Spotify or Discord.</sub>
