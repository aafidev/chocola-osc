<div align="center">

<img src="chocola_icon.png" width="140" alt="Chocola" />

# Chocola

**Your VRChat companion — on the desktop and inside SteamVR.**

Now playing, Discord presence, audio-reactive avatars, friends and more, in one small native app.

[![Download](https://img.shields.io/github/v/release/aafidev/chocola-osc?label=download&style=for-the-badge&color=c8a2c8)](https://github.com/aafidev/chocola-osc/releases/latest)
&nbsp;
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows&logoColor=white)
&nbsp;
![Rust](https://img.shields.io/badge/Rust-egui-B7410E?style=for-the-badge&logo=rust&logoColor=white)
&nbsp;
![VRChat](https://img.shields.io/badge/VRChat-OSC-1B1B1B?style=for-the-badge)

</div>

---

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 🎵 Now playing, everywhere
Follows **Spotify** or anything Windows is playing — YouTube, SoundCloud, foobar and more — with cover art and play / pause / skip / seek. Shows the song in your **VRChat chatbox** and on a **SteamVR overlay**.

</td>
<td width="50%" valign="top">

### 💬 Discord Rich Presence
In VRChat: the **world**, its thumbnail, instance type, player count and a *View world* button.
Not in VRChat: what you're **listening to**, with a progress bar.

</td>
</tr>
<tr>
<td valign="top">

### 🌈 Shader Audio
Captures one app or a chosen device and streams **loudness + 4 frequency bands** to your avatar over OSC, so audio-reactive shaders dance to *your* music — no world AudioLink needed.

</td>
<td valign="top">

### 👥 VRChat social hub
A VRCX-style friends page: your presence, a live activity feed, friend requests, people search and profiles.

</td>
</tr>
<tr>
<td valign="top">

### 🧍 Playspace mover
Raise or lower yourself in SteamVR (like OVR Advanced Settings), from the desktop or the SteamVR dashboard. Always applied from your original origin, so it never drifts.

</td>
<td valign="top">

### 🧰 Extras
Weather in the chatbox, a YouTube audio downloader, and full CJK / Thai / emoji font support for names and statuses.

</td>
</tr>
</table>

---

## 📦 Install

1. Download **`Chocola-x.y.z-x86_64.msi`** from the [latest release](https://github.com/aafidev/chocola-osc/releases/latest).
2. Run it. Chocola appears in the Start menu.
3. In VRChat, enable OSC: **Action Menu → Options → OSC → Enabled**.

> [!NOTE]
> The installer is signed with a personal certificate, so Windows SmartScreen may say *"Unknown publisher"*. Click **More info → Run anyway**.

**Optional**

| For | You need |
|---|---|
| SteamVR overlay & playspace mover | SteamVR running |
| Spotify control | Your own Spotify app (see below) |
| Weather | A free [OpenWeatherMap](https://openweathermap.org/api) API key |
| YouTube downloads | [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) and `ffmpeg` on your `PATH` |

---

## ⚙️ Setup

<details>
<summary><b>Spotify</b></summary>

1. Create an app at the [Spotify Developer Dashboard](https://developer.spotify.com/dashboard).
2. Add the redirect URI **`http://127.0.0.1:8000/callback`**.
3. Open Chocola's **Music** page, paste the **Client ID** and **Client Secret** under *Spotify app keys*, and sign in. Your browser opens, and Chocola picks up the login automatically.

</details>

<details>
<summary><b>Shader Audio on your avatar</b></summary>

Chocola sends these avatar parameters (floats, 0–1):

| Parameter | Meaning |
|---|---|
| `ChocolaAmp` | Overall loudness |
| `Bass` · `LowMid` · `HighMid` · `Treble` | Frequency bands |

Add them to your avatar's parameters and drive your shader's material properties from them. The [`unity/`](unity) folder has a one-click setup (`ChocolaAudioSetup.cs`). It builds an `_AudioTexture` from these bands for AudioLink-style shaders, without modifying the shader.

</details>

<details>
<summary><b>Weather</b></summary>

Paste your OpenWeatherMap key into **Settings → Weather API**. Your approximate location comes from your IP address (via HTTPS, once per session).

</details>

---

## 🔒 Privacy & security

- **Keys and logins are encrypted** with Windows DPAPI and tied to your Windows account (`%APPDATA%\Chocola\secrets.dpapi`). Nothing is ever saved as plain text.
- **Everything runs locally.** Chocola talks only to VRChat, Spotify, Discord (local pipe), OpenWeatherMap and an IP-location service, and has no telemetry.
- The Spotify login checks OAuth `state`, so a stray web page can't sign you into someone else's account.

---

## 🛠️ Build from source

Requires [Rust](https://rustup.rs) (stable, MSVC) on Windows.

```sh
git clone https://github.com/aafidev/chocola-osc.git
cd chocola-osc
cargo run --release
```

<details>
<summary>Building the installer</summary>

Needs [cargo-wix](https://github.com/volks73/cargo-wix) and the WiX Toolset v3.

```sh
./build-installer.sh --self-signed   # local test build (trusted on your PC only)
```

</details>

<details>
<summary>Contributing</summary>

Turn on the bundled pre-commit hook. It blocks commits that contain secret files or tokens:

```sh
git config core.hooksPath .githooks
```

</details>

---

<div align="center">
<sub>Made with 🍫 by <a href="https://github.com/aafidev">aafidev</a> · Not affiliated with VRChat Inc., Spotify or Discord.</sub>
</div>
