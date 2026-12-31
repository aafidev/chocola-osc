//! What Chocola shows on your Discord profile.
//!
//! Discord shows one activity per app, so the two things you might be doing
//! are combined:
//! - **In VRChat**: "Playing", the world name and its thumbnail, the instance
//!   type and player count, and a "View world" button. If music is playing,
//!   its cover is the small badge (hover shows the song).
//! - **Not in VRChat, music playing**: "Listening", song, artist, album cover
//!   and a progress bar.
//! - Neither: nothing is shown.
//!
//! Invite-only instances show as "In a private world" with no name, picture
//! or button, unless you turn on `show_private` in Settings.

use serde_json::{json, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    pub id: String,
    pub name: String,
    /// Public thumbnail URL ("" if unknown).
    pub image: String,
    /// "Public", "Friends+", "Group"…
    pub instance_type: String,
    pub group: Option<String>,
    /// (players, capacity)
    pub users: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Music {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Public cover URL (Spotify, or looked up for YouTube/SoundCloud/…).
    pub art_url: Option<String>,
    /// ("YouTube", url): adds a "Listen on YouTube" button.
    pub link: Option<(String, String)>,
    pub playing: bool,
    pub position_s: f64,
    pub duration_s: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Presence {
    /// In the VRChat client (not just on the website).
    pub in_game: bool,
    /// The current world, if in one.
    pub world: Option<World>,
    /// Unix seconds when you entered the world.
    pub since: Option<u64>,
    pub music: Option<Music>,
    /// Also show the world when in an invite-only instance.
    pub show_private: bool,
}

const SHOW_PRIVATE_FILE: &str = "discord_private_worlds.txt";

/// Saved "show worlds in invite-only instances" setting (off by default).
pub fn load_show_private() -> bool {
    std::fs::read_to_string(crate::secrets::app_dir().join(SHOW_PRIVATE_FILE)).map_or(false, |s| s.trim() == "1")
}

pub fn save_show_private(on: bool) {
    let dir = crate::secrets::app_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(SHOW_PRIVATE_FILE), if on { "1" } else { "0" });
}

/// Instances where the location is not shared on Discord.
pub fn is_private(instance_type: &str) -> bool {
    matches!(instance_type, "Invite" | "Invite+")
}

impl Presence {
    /// Equal when the shown activity is the same apart from playback position,
    /// so a ticking song doesn't count as a change.
    pub fn same_shape(&self, other: &Presence) -> bool {
        let strip = |p: &Presence| {
            let mut p = p.clone();
            if let Some(m) = p.music.as_mut() {
                m.position_s = 0.0;
            }
            p
        };
        strip(self) == strip(other)
    }

    /// The SET_ACTIVITY payload; `None` clears your presence.
    pub fn activity(&self, now: u64) -> Option<Value> {
        let music = self.music.as_ref().filter(|m| m.playing && !m.title.is_empty());
        if self.in_game {
            Some(self.vrchat_activity(music))
        } else {
            music.map(|m| listening(m, now))
        }
    }

    fn vrchat_activity(&self, music: Option<&Music>) -> Value {
        let shown = self
            .world
            .as_ref()
            .filter(|w| (self.show_private || !is_private(&w.instance_type)) && !w.name.is_empty());
        let details = match (&self.world, shown) {
            (_, Some(w)) => w.name.clone(),
            (Some(_), None) => "In a private world".to_string(),
            (None, None) => "Loading…".to_string(),
        };
        let state = match shown {
            Some(w) => {
                let kind = if w.instance_type.is_empty() { "Public" } else { &w.instance_type };
                match &w.group {
                    Some(g) if !g.is_empty() => format!("{kind} · {g}"),
                    _ => format!("{kind} instance"),
                }
            }
            None => "VRChat".to_string(),
        };
        let mut a = json!({
            "type": 0,
            "details": field(&details),
            "state": field(&state),
        });
        if let Some(t) = self.since {
            a["timestamps"] = json!({ "start": t });
        }

        let mut assets = serde_json::Map::new();
        match shown.filter(|w| w.image.starts_with("https://")) {
            Some(w) => {
                assets.insert("large_image".into(), json!(w.image));
                assets.insert("large_text".into(), json!(field(&w.name)));
            }
            None => {
                assets.insert("large_image".into(), json!("app_logo"));
                assets.insert("large_text".into(), json!("Chocola"));
            }
        }
        if let Some(m) = music {
            assets.insert("small_image".into(), json!(m.art_url.clone().unwrap_or_else(|| "app_logo".into())));
            assets.insert("small_text".into(), json!(field(&format!("♪ {} — {}", m.title, m.artist))));
        }
        a["assets"] = Value::Object(assets);

        if let Some(w) = shown {
            if let Some((n, cap)) = w.users.filter(|(n, cap)| *n > 0 && *cap > 0) {
                // Party id only groups people in the same world on Discord;
                // it never carries the instance id.
                a["party"] = json!({ "id": field(&w.id), "size": [n, cap.max(n)] });
            }
            if w.id.starts_with("wrld_") {
                a["buttons"] = json!([{ "label": "View world", "url": format!("https://vrchat.com/home/world/{}", w.id) }]);
                if let Some(b) = music.and_then(listen_button) {
                    a["buttons"].as_array_mut().unwrap().push(b);
                }
            }
        }
        a
    }
}

/// "Listen on YouTube" (Discord allows two buttons, labels ≤ 32 chars).
fn listen_button(m: &Music) -> Option<Value> {
    let (service, url) = m.link.as_ref().filter(|(_, u)| u.starts_with("https://") && u.len() <= 512)?;
    Some(json!({ "label": format!("Listen on {service}").chars().take(32).collect::<String>(), "url": url }))
}

fn listening(m: &Music, now: u64) -> Value {
    let mut a = json!({
        "type": 2,
        "details": field(&m.title),
        "state": field(&if m.artist.is_empty() { "Unknown artist".to_string() } else { format!("by {}", m.artist) }),
        "assets": {
            "large_image": m.art_url.clone().unwrap_or_else(|| "app_logo".into()),
            "large_text": field(if m.album.is_empty() { &m.title } else { &m.album }),
        },
    });
    if let Some(b) = listen_button(m) {
        a["buttons"] = json!([b]);
    }
    if m.duration_s > 0.0 {
        let start = now.saturating_sub(m.position_s.max(0.0) as u64);
        a["timestamps"] = json!({ "start": start, "end": start + m.duration_s as u64 });
    }
    a
}

/// Discord rejects text fields over 128 chars or under 2. World and group
/// names are written by other people, so every field is made one clean line.
fn field(s: &str) -> String {
    let s = &crate::chatbox::clean_line(s);
    let mut out: String = s.chars().take(128).collect();
    if out.chars().count() > 127 && s.chars().count() > 128 {
        out = out.chars().take(127).collect::<String>() + "…";
    }
    while out.chars().count() < 2 {
        out.push(' ');
    }
    out
}

/// Asset values that aren't URLs are keys in the Discord app; if the app
/// doesn't have them Discord rejects the whole activity. Drop them for a retry.
pub fn without_asset_keys(mut a: Value) -> Value {
    if let Some(assets) = a.get_mut("assets").and_then(|v| v.as_object_mut()) {
        for k in ["large_image", "small_image"] {
            if assets.get(k).and_then(|v| v.as_str()).map_or(false, |v| !v.starts_with("http")) {
                assets.remove(k);
                assets.remove(&k.replace("image", "text"));
            }
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(kind: &str) -> World {
        World {
            id: "wrld_abc".into(),
            name: "The Black Cat".into(),
            image: "https://api.vrchat.cloud/api/1/image/file_x/1/256".into(),
            instance_type: kind.into(),
            group: None,
            users: Some((12, 32)),
        }
    }

    fn song(playing: bool) -> Music {
        Music {
            title: "must be nice".into(),
            artist: "osquinn".into(),
            album: "single".into(),
            art_url: Some("https://i.scdn.co/image/x".into()),
            link: None,
            playing,
            position_s: 30.0,
            duration_s: 134.0,
        }
    }

    #[test]
    fn in_world_shows_world_and_music_badge() {
        let p = Presence { in_game: true, world: Some(world("Friends+")), since: Some(100), music: Some(song(true)), ..Default::default() };
        let a = p.activity(1000).unwrap();
        assert_eq!(a["details"], "The Black Cat");
        assert_eq!(a["state"], "Friends+ instance");
        assert_eq!(a["assets"]["large_image"], "https://api.vrchat.cloud/api/1/image/file_x/1/256");
        assert_eq!(a["assets"]["small_image"], "https://i.scdn.co/image/x");
        assert_eq!(a["party"]["size"], json!([12, 32]));
        assert_eq!(a["buttons"][0]["url"], "https://vrchat.com/home/world/wrld_abc");
        assert!(a.get("secrets").is_none(), "Discord rejects buttons together with secrets");
    }

    #[test]
    fn private_instances_reveal_nothing_unless_allowed() {
        let mut p = Presence { in_game: true, world: Some(world("Invite")), ..Default::default() };
        let a = p.activity(0).unwrap();
        let text = a.to_string();
        assert_eq!(a["details"], "In a private world");
        assert!(!text.contains("Black Cat") && !text.contains("wrld_abc") && !text.contains("file_x"), "{text}");
        p.show_private = true;
        assert_eq!(p.activity(0).unwrap()["details"], "The Black Cat");
    }

    #[test]
    fn listening_when_not_in_game() {
        let p = Presence { in_game: false, music: Some(song(true)), ..Default::default() };
        let a = p.activity(1000).unwrap();
        assert_eq!(a["type"], 2);
        assert_eq!(a["timestamps"]["start"], 970);
        assert_eq!(a["timestamps"]["end"], 1104);
        assert!(Presence { music: Some(song(false)), ..Default::default() }.activity(0).is_none());
        assert!(Presence::default().activity(0).is_none());
    }

    #[test]
    fn fields_fit_discord_limits() {
        assert_eq!(field("x").chars().count(), 2);
        assert_eq!(field("World\nhttp://evil.example\0"), "World http://evil.example");
        assert_eq!(field(&"é".repeat(300)).chars().count(), 128);
        let stripped = without_asset_keys(json!({ "assets": { "large_image": "app_logo", "large_text": "C", "small_image": "https://x" } }));
        assert_eq!(stripped["assets"], json!({ "small_image": "https://x" }));
    }

    #[test]
    fn position_alone_is_not_a_change() {
        let a = Presence { music: Some(song(true)), ..Default::default() };
        let mut b = a.clone();
        b.music.as_mut().unwrap().position_s = 99.0;
        assert!(a.same_shape(&b));
        b.music.as_mut().unwrap().playing = false;
        assert!(!a.same_shape(&b));
    }

    #[test]
    fn youtube_songs_get_their_cover_and_a_listen_button() {
        let mut m = song(true);
        m.art_url = Some("https://i.ytimg.com/vi/abc/hqdefault.jpg".into());
        m.link = Some(("YouTube".into(), "https://www.youtube.com/watch?v=abc".into()));
        let a = Presence { music: Some(m.clone()), ..Default::default() }.activity(0).unwrap();
        assert_eq!(a["assets"]["large_image"], "https://i.ytimg.com/vi/abc/hqdefault.jpg");
        assert_eq!(a["buttons"][0]["label"], "Listen on YouTube");
        let a = Presence { in_game: true, world: Some(world("Public")), music: Some(m), ..Default::default() }.activity(0).unwrap();
        assert_eq!(a["buttons"].as_array().unwrap().len(), 2);
        assert_eq!(a["assets"]["small_image"], "https://i.ytimg.com/vi/abc/hqdefault.jpg");
    }
}
