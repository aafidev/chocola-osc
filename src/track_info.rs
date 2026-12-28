//! Looks up the song a Windows media session is playing (YouTube, SoundCloud,
//! or any music app) to get what the session often doesn't give: the real
//! length, a public cover URL (for Discord), and a link to the song.
//!
//! Browsers frequently report no timeline, or keep the previous video's
//! length after the video changes, so the length from here wins for them.
//! Lookups run on a background thread and are cached per song; callers poll
//! `get` every frame and get `None` until a result is in.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub duration_s: f64,
    /// Public https cover (Discord can show it).
    pub art_url: Option<String>,
    /// Where the song lives, for a "Listen on …" button.
    pub page_url: Option<String>,
    /// "YouTube", "SoundCloud", "Deezer", "Apple Music".
    pub service: &'static str,
}

enum Slot {
    Pending,
    Done(Option<Found>),
}

struct Cache {
    map: HashMap<String, Slot>,
    order: VecDeque<String>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
static SC_CLIENT_ID: Mutex<Option<String>> = Mutex::new(None);
const CACHE_MAX: usize = 300;

/// What's known about this song. Starts a lookup the first time it's asked
/// for; returns `None` until (and unless) one is found.
pub fn get(app: &str, title: &str, artist: &str, hint_s: f64) -> Option<Found> {
    if title.trim().is_empty() {
        return None;
    }
    let key = format!("{}\u{1}{}\u{1}{}", app.to_lowercase(), title, artist);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(|| Cache { map: HashMap::new(), order: VecDeque::new() });
    match cache.map.get(&key) {
        Some(Slot::Done(f)) => return f.clone(),
        Some(Slot::Pending) => return None,
        None => {}
    }
    cache.map.insert(key.clone(), Slot::Pending);
    cache.order.push_back(key.clone());
    while cache.order.len() > CACHE_MAX {
        if let Some(old) = cache.order.pop_front() {
            cache.map.remove(&old);
        }
    }
    drop(guard);

    let (app, title, artist) = (app.to_string(), title.to_string(), artist.to_string());
    std::thread::Builder::new()
        .name("chocola-track-info".into())
        .spawn(move || {
            let found = lookup(&app, &title, &artist, hint_s);
            if let Some(f) = &found {
                eprintln!("[track-info] {title} — {artist}: {} {:.0}s", f.service, f.duration_s);
            }
            let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = guard.as_mut() {
                c.map.insert(key, Slot::Done(found));
            }
        })
        .ok();
    None
}

pub fn is_browser(app: &str) -> bool {
    matches!(app, "Firefox" | "Chrome" | "Edge" | "Opera" | "Brave") || app.to_lowercase().contains("browser")
}

/// One client for all lookups: each blocking client owns a runtime thread
/// and its own connection pool, so building one per song wasted both.
fn client() -> reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(8))
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36")
                .build()
                .unwrap_or_default()
        })
        .clone()
}

fn lookup(app: &str, title: &str, artist: &str, hint_s: f64) -> Option<Found> {
    let c = client();
    let mut candidates: Vec<(Cand, Found)> = Vec::new();
    if is_browser(app) || app.contains("YouTube") {
        candidates.extend(youtube(&c, title, artist).unwrap_or_default());
        candidates.extend(soundcloud(&c, title, artist).unwrap_or_default());
    }
    if let Some(best) = best(title, artist, hint_s, &candidates) {
        return Some(best);
    }
    // Plain music apps (and browser songs not found above): catalogues.
    let mut more = deezer(&c, title, artist).unwrap_or_default();
    more.extend(itunes(&c, title, artist).unwrap_or_default());
    more.extend(bandcamp(&c, title, artist).unwrap_or_default());
    if let Some(best) = best(title, artist, hint_s, &more) {
        return Some(best);
    }
    // Last resort, hit only when every catalogue above missed: MusicBrainz's
    // open community database, which covers underground/niche artists
    // (hyperpop, doujin, netlabel…) that commercial catalogues don't list.
    // Kept out of the main chain because it needs its own strict 1 req/s
    // client identified by a real contact UA, not the browser spoof above.
    musicbrainz(title, artist, hint_s)
}

/// A search result's own title and uploader, for matching.
#[derive(Clone, Debug)]
struct Cand {
    title: String,
    artist: String,
}

fn best(title: &str, artist: &str, hint_s: f64, list: &[(Cand, Found)]) -> Option<Found> {
    // Highest score; on ties the earlier result (search rank, YouTube first).
    let mut top: Option<(f64, &Found)> = None;
    for (c, f) in list {
        let s = score(title, artist, c, f, hint_s);
        if s >= 1.0 && top.map_or(true, |(b, _)| s > b + 1e-9) {
            top = Some((s, f));
        }
    }
    top.map(|(_, f)| f.clone())
}

/// ≥ 1.0 means "this is the song". Title similarity dominates; the uploader
/// matching the session's artist, or the length matching the session's own
/// (when it has one), confirms it.
fn score(title: &str, artist: &str, c: &Cand, f: &Found, hint_s: f64) -> f64 {
    let ts = title_sim(title, &c.title);
    let art = artist_match(artist, &c.artist) || artist_match(artist, &c.title);
    let len = hint_s > 0.0 && (hint_s - f.duration_s).abs() <= 3.0;
    let mut s = ts;
    if art {
        s += 0.5;
    }
    if len {
        s += 0.4;
    }
    // Same title but nothing else agrees: likely a cover/reupload.
    if !art && !len {
        s -= 0.3;
    }
    s
}

pub(crate) fn norm(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    let mut t = out.trim().to_string();
    for junk in [
        "official music video",
        "official video",
        "official audio",
        "official mv",
        "music video",
        "lyric video",
        "lyrics",
        "visualizer",
        " mv",
        " hd",
        " 4k",
    ] {
        if let Some(i) = t.find(junk) {
            if t.len() - i == junk.len() {
                t.truncate(i);
                t = t.trim().to_string();
            }
        }
    }
    t
}

fn title_sim(a: &str, b: &str) -> f64 {
    let (a, b) = (norm(a), norm(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    if long.contains(short.as_str()) {
        // "Song" vs "Artist - Song (Official Video)".
        return 0.6 + 0.4 * (short.len() as f64 / long.len() as f64);
    }
    let ta: std::collections::HashSet<&str> = a.split(' ').collect();
    let tb: std::collections::HashSet<&str> = b.split(' ').collect();
    let inter = ta.intersection(&tb).count() as f64;
    inter / ta.union(&tb).count().max(1) as f64
}

fn artist_match(artist: &str, other: &str) -> bool {
    let strip = |s: &str| {
        let n = norm(s);
        n.trim_end_matches(" topic").trim_end_matches("vevo").trim_end_matches(" official").trim().replace(' ', "")
    };
    let (a, o) = (strip(artist), strip(other));
    a.len() >= 2 && !o.is_empty() && (o.contains(&a) || a.contains(&o) && o.len() >= 3)
}

fn parse_clock(s: &str) -> Option<f64> {
    let mut total = 0.0;
    for part in s.trim().split(':') {
        total = total * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    Some(total)
}

fn query(title: &str, artist: &str) -> String {
    if artist.is_empty() || norm(title).contains(&norm(artist)) {
        title.to_string()
    } else {
        format!("{title} {artist}")
    }
}

fn youtube(c: &reqwest::blocking::Client, title: &str, artist: &str) -> Option<Vec<(Cand, Found)>> {
    let body = json!({
        "context": { "client": { "clientName": "WEB", "clientVersion": "2.20241201.00.00", "hl": "en", "gl": "US" } },
        "query": query(title, artist),
    });
    let v: Value = c
        .post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
        .json(&body)
        .send()
        .ok()?
        .json()
        .ok()?;
    let mut out = Vec::new();
    collect_videos(&v, &mut out);
    Some(out.into_iter().take(8).collect())
}

fn collect_videos(v: &Value, out: &mut Vec<(Cand, Found)>) {
    match v {
        Value::Object(o) => {
            if let Some(r) = o.get("videoRenderer") {
                let id = r["videoId"].as_str().unwrap_or_default();
                let title = r["title"]["runs"][0]["text"].as_str().unwrap_or_default();
                let owner = r["ownerText"]["runs"][0]["text"].as_str().unwrap_or_default();
                if let Some(len) = r["lengthText"]["simpleText"].as_str().and_then(parse_clock) {
                    if !id.is_empty() {
                        out.push((
                            Cand { title: title.into(), artist: owner.into() },
                            Found {
                                duration_s: len,
                                art_url: Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
                                page_url: Some(format!("https://www.youtube.com/watch?v={id}")),
                                service: "YouTube",
                            },
                        ));
                    }
                }
            }
            for x in o.values() {
                collect_videos(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_videos(x, out)),
        _ => {}
    }
}

/// SoundCloud's web client id, scraped from its JS bundle (as yt-dlp does).
fn sc_client_id(c: &reqwest::blocking::Client, refresh: bool) -> Option<String> {
    let mut guard = SC_CLIENT_ID.lock().unwrap_or_else(|e| e.into_inner());
    if !refresh {
        if let Some(id) = guard.as_ref() {
            return Some(id.clone());
        }
    }
    let html = c.get("https://soundcloud.com/").send().ok()?.text().ok()?;
    let scripts: Vec<&str> = html
        .match_indices("https://a-v2.sndcdn.com/assets/")
        .filter_map(|(i, _)| html[i..].split('"').next())
        .filter(|u| u.ends_with(".js"))
        .collect();
    for url in scripts.iter().rev() {
        let Ok(js) = c.get(*url).send().and_then(|r| r.text()) else { continue };
        if let Some(i) = js.find("client_id:\"") {
            let id: String = js[i + 11..].chars().take_while(|ch| ch.is_ascii_alphanumeric()).collect();
            if id.len() >= 20 {
                *guard = Some(id.clone());
                return Some(id);
            }
        }
    }
    None
}

fn soundcloud(c: &reqwest::blocking::Client, title: &str, artist: &str) -> Option<Vec<(Cand, Found)>> {
    let q = query(title, artist);
    let mut refresh = false;
    for _ in 0..2 {
        let id = sc_client_id(c, refresh)?;
        let resp = c
            .get("https://api-v2.soundcloud.com/search/tracks")
            .query(&[("q", q.as_str()), ("client_id", id.as_str()), ("limit", "8")])
            .send()
            .ok()?;
        if matches!(resp.status().as_u16(), 401 | 403) {
            refresh = true;
            continue;
        }
        let v: Value = resp.json().ok()?;
        let list = v["collection"].as_array()?;
        return Some(
            list.iter()
                .filter_map(|t| {
                    let ms = t["full_duration"].as_f64().or(t["duration"].as_f64())?;
                    let art = t["artwork_url"]
                        .as_str()
                        .or(t["user"]["avatar_url"].as_str())
                        .map(|u| u.replace("-large.", "-t500x500."));
                    Some((
                        Cand {
                            title: t["title"].as_str().unwrap_or_default().into(),
                            artist: t["user"]["username"].as_str().unwrap_or_default().into(),
                        },
                        Found {
                            duration_s: ms / 1000.0,
                            art_url: art.filter(|u| u.starts_with("https://")),
                            page_url: t["permalink_url"].as_str().map(String::from),
                            service: "SoundCloud",
                        },
                    ))
                })
                .collect(),
        );
    }
    None
}

fn deezer(c: &reqwest::blocking::Client, title: &str, artist: &str) -> Option<Vec<(Cand, Found)>> {
    let v: Value = c
        .get("https://api.deezer.com/search")
        .query(&[("q", query(title, artist).as_str()), ("limit", "8")])
        .send()
        .ok()?
        .json()
        .ok()?;
    Some(
        v["data"]
            .as_array()?
            .iter()
            .filter_map(|t| {
                Some((
                    Cand { title: t["title"].as_str()?.into(), artist: t["artist"]["name"].as_str().unwrap_or_default().into() },
                    Found {
                        duration_s: t["duration"].as_f64()?,
                        art_url: t["album"]["cover_xl"].as_str().map(String::from),
                        page_url: t["link"].as_str().map(String::from),
                        service: "Deezer",
                    },
                ))
            })
            .collect(),
    )
}

fn itunes(c: &reqwest::blocking::Client, title: &str, artist: &str) -> Option<Vec<(Cand, Found)>> {
    let v: Value = c
        .get("https://itunes.apple.com/search")
        .query(&[("term", query(title, artist).as_str()), ("entity", "song"), ("limit", "8")])
        .send()
        .ok()?
        .json()
        .ok()?;
    Some(
        v["results"]
            .as_array()?
            .iter()
            .filter_map(|t| {
                Some((
                    Cand { title: t["trackName"].as_str()?.into(), artist: t["artistName"].as_str().unwrap_or_default().into() },
                    Found {
                        duration_s: t["trackTimeMillis"].as_f64()? / 1000.0,
                        art_url: t["artworkUrl100"].as_str().map(|u| u.replace("100x100", "600x600")),
                        page_url: t["trackViewUrl"].as_str().map(String::from),
                        service: "Apple Music",
                    },
                ))
            })
            .collect(),
    )
}

/// Bandcamp's undocumented-but-stable autocomplete endpoint (what the
/// official apps use; no key, no HTML scraping). Covers independent/netlabel
/// artists that never reach Deezer or Apple Music. No duration is returned,
/// so matches here lean on title + uploader agreement instead of length.
fn bandcamp(c: &reqwest::blocking::Client, title: &str, artist: &str) -> Option<Vec<(Cand, Found)>> {
    let v: Value = c
        .get("https://bandcamp.com/api/fuzzysearch/2/app_autocomplete")
        .query(&[("q", query(title, artist).as_str()), ("param_with_locations", "true")])
        .send()
        .ok()?
        .json()
        .ok()?;
    let results = v["results"].as_array()?;
    Some(
        results
            .iter()
            .filter(|r| r["type"].as_str() == Some("t")) // tracks only
            .filter_map(|r| {
                let name = r["name"].as_str()?.to_string();
                let band = r["band_name"].as_str().unwrap_or_default().to_string();
                let page_url = bandcamp_item_url(r["url"].as_str()?)?;
                Some((
                    Cand { title: name, artist: band },
                    Found { duration_s: 0.0, art_url: None, page_url: Some(page_url), service: "Bandcamp" },
                ))
            })
            .take(8)
            .collect(),
    )
}

/// Bandcamp's `url` field is the artist page and the item page concatenated
/// with no separator (both start with `https://`); split at the second one.
fn bandcamp_item_url(concat: &str) -> Option<String> {
    let tail = concat.get(8..)?; // skip the first "https://"
    let pos = tail.find("https://")?;
    Some(tail[pos..].to_string())
}

/// MusicBrainz: an open, community-maintained catalogue. The last resort —
/// it's the one place small/underground/hyperpop releases that never got a
/// commercial distribution deal reliably show up, but it needs its own
/// honestly-identified client and a strict 1 request/second budget, so it's
/// only queried once every catalogue above has already missed.
fn musicbrainz(title: &str, artist: &str, hint_s: f64) -> Option<Found> {
    let c = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("Chocola/1.0 ( https://github.com/aayuri/SabiOSC )")
        .build()
        .ok()?;
    let esc = |s: &str| s.replace('"', "'");
    let q = if artist.trim().is_empty() {
        format!("recording:\"{}\"", esc(title))
    } else {
        format!("recording:\"{}\" AND artist:\"{}\"", esc(title), esc(artist))
    };
    let v: Value = c
        .get("https://musicbrainz.org/ws/2/recording")
        .query(&[("query", q.as_str()), ("fmt", "json"), ("limit", "8")])
        .send()
        .ok()?
        .json()
        .ok()?;
    let recs = v["recordings"].as_array()?;
    let list: Vec<(Cand, Found)> = recs
        .iter()
        .filter_map(|r| {
            let rtitle = r["title"].as_str()?.to_string();
            let rartist = r["artist-credit"][0]["name"].as_str().unwrap_or_default().to_string();
            let id = r["id"].as_str()?;
            let dur = r["length"].as_f64().unwrap_or(0.0) / 1000.0;
            Some((
                Cand { title: rtitle, artist: rartist },
                Found {
                    duration_s: dur,
                    art_url: None,
                    page_url: Some(format!("https://musicbrainz.org/recording/{id}")),
                    service: "MusicBrainz",
                },
            ))
        })
        .collect();
    best(title, artist, hint_s, &list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(d: f64) -> Found {
        Found { duration_s: d, art_url: None, page_url: None, service: "YouTube" }
    }

    #[test]
    fn clocks_parse() {
        assert_eq!(parse_clock("2:04"), Some(124.0));
        assert_eq!(parse_clock("1:02:03"), Some(3723.0));
        assert_eq!(parse_clock("LIVE"), None);
    }

    #[test]
    fn bandcamp_url_splits_at_the_second_https() {
        let concat = "https://artist.bandcamp.comhttps://artist.bandcamp.com/track/song";
        assert_eq!(bandcamp_item_url(concat), Some("https://artist.bandcamp.com/track/song".to_string()));
        assert_eq!(bandcamp_item_url("https://only-one.example"), None);
    }

    #[test]
    fn matching_prefers_the_real_upload() {
        let title = "Erehamonika remixed by kors k - Der Wald (kors k Remix)";
        let artist = "Nogames_Nolife";
        let list = vec![
            (Cand { title: "Map Showcase | Erehamonika remixed by kors k - Der Wald (Kors K Remix) [Ghostly]".into(), artist: "R eg".into() }, f(262.0)),
            (Cand { title: title.into(), artist: "Nogames_Nolife".into() }, f(124.8)),
        ];
        assert_eq!(best(title, artist, 0.0, &list).unwrap().duration_s, 124.8);
        // A reupload with the same title but another uploader and length is rejected.
        let only_reupload = vec![(Cand { title: title.into(), artist: "someone else".into() }, f(300.0))];
        assert!(best(title, artist, 0.0, &only_reupload).is_none());
    }

    #[test]
    fn video_titles_match_songs() {
        assert!(title_sim("Camellia - GHOST (Official Video)", "Camellia - Ghost") >= 0.99);
        assert!(artist_match("Camellia", "Camellia Official"));
        assert!(artist_match("Camellia", "CamelliaVEVO"));
        assert!(!artist_match("a", "Camellia"));
    }

    /// Live check against the real services: `cargo test live_lookup -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_lookup() {
        for (app, title, artist) in [
            ("Firefox", "Erehamonika remixed by kors k - Der Wald (kors k Remix)", "Nogames_Nolife"),
            ("Firefox", "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)", "Rick Astley"),
            ("Chrome", "GHOST", "Camellia"),
            ("MusicBee", "Bad Apple!!", "Alstroemeria Records"),
        ] {
            let f = lookup(app, title, artist, 0.0);
            println!("{title} | {artist} -> {f:?}");
            assert!(f.is_some(), "{title}");
        }
    }
}
