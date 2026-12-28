//! Encrypted-at-rest secrets for end-user API keys.
//!
//! Stored under `%APPDATA%\Chocola\secrets.dpapi`, protected with Windows DPAPI
//! so only this Windows user on this machine can decrypt them. The installer
//! never ships keys; the user pastes them in the UI and they persist.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::core::w;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

pub const WEATHER_API_KEY: &str = "weather_api_key";
pub const DISCORD_APP_ID: &str = "discord_app_id";
pub const SPOTIFY_CLIENT_ID: &str = "spotify_client_id";
pub const SPOTIFY_CLIENT_SECRET: &str = "spotify_client_secret";
pub const SPOTIFY_REDIRECT_URI: &str = "spotify_redirect_uri";
pub const VRCHAT_AUTH: &str = "vrchat_auth";
/// Serialized rspotify `Token` (access + refresh token).
pub const SPOTIFY_TOKEN: &str = "spotify_token";

const DEFAULT_SPOTIFY_REDIRECT: &str = "http://127.0.0.1:8000/callback";

/// Plaintext key files written by older versions (relative to the working
/// directory). Imported once, then deleted.
const LEGACY_KEY_FILES: [(&str, &str); 3] = [
    (WEATHER_API_KEY, ".weather_api_key"),
    (DISCORD_APP_ID, ".discord_app_id"),
    (VRCHAT_AUTH, ".vrchat_auth"),
];
const LEGACY_SPOTIFY_TOKEN_FILE: &str = ".spotify_token_cache.json";

static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

pub fn app_dir() -> PathBuf {
    let dir = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Chocola");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn secrets_path() -> PathBuf {
    app_dir().join("secrets.dpapi")
}

/// Every place an older version may have left a plaintext Spotify token cache.
pub fn legacy_spotify_token_paths() -> Vec<PathBuf> {
    let mut paths = vec![
        app_dir().join("spotify_token.json"),
        PathBuf::from(LEGACY_SPOTIFY_TOKEN_FILE),
    ];
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
        paths.push(dir.join(LEGACY_SPOTIFY_TOKEN_FILE));
    }
    paths
}

fn cache() -> &'static Mutex<HashMap<String, String>> {
    CACHE.get_or_init(|| Mutex::new(load_or_migrate()))
}

pub fn get(key: &str) -> Option<String> {
    let map = cache().lock().ok()?;
    map.get(key)
        .cloned()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Reads one key straight from disk without loading, migrating or writing
/// the store. For short-lived helper processes (the VRChat yt-dlp stub), whose
/// writes would race the running app's copy.
pub fn peek(key: &str) -> Option<String> {
    let map = decrypt_store(&fs::read(secrets_path()).ok()?)?;
    map.get(key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn set(key: &str, value: &str) {
    let Ok(mut map) = cache().lock() else {
        return;
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        map.remove(key);
    } else {
        map.insert(key.to_string(), trimmed.to_string());
    }
    if let Err(e) = persist(&map) {
        eprintln!("[secrets] Failed to save encrypted keys: {e}");
    }
}

pub fn remove(key: &str) {
    set(key, "");
}

/// Encrypt and write atomically (temp file + rename) so a crash mid-write
/// can never leave a truncated store behind.
fn persist(map: &HashMap<String, String>) -> std::io::Result<()> {
    let json = serde_json::to_vec(map)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let enc = dpapi_protect(&json)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    let path = secrets_path();
    let tmp = path.with_extension("dpapi.tmp");
    fs::write(&tmp, enc)?;
    fs::rename(&tmp, &path)
}

fn decrypt_store(bytes: &[u8]) -> Option<HashMap<String, String>> {
    let plain = dpapi_unprotect(bytes).ok()?;
    serde_json::from_slice(&plain).ok()
}

fn load_or_migrate() -> HashMap<String, String> {
    let path = secrets_path();
    // `fresh` = no usable store yet (missing, or unreadable and set aside),
    // so legacy plaintext files are the best source we have.
    let loaded = match fs::read(&path) {
        Err(_) => None,
        Ok(bytes) => {
            let map = decrypt_store(&bytes);
            if map.is_none() {
                // Never overwrite a store we can't read (other Windows user,
                // profile restore, corruption): set it aside so it can be recovered.
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = path.with_extension(format!("dpapi.unreadable-{stamp}"));
                match fs::rename(&path, &backup) {
                    Ok(()) => eprintln!("[secrets] Could not decrypt secrets file; kept it as {}", backup.display()),
                    Err(e) => {
                        // Leave both the store and any plaintext files untouched.
                        eprintln!("[secrets] Could not decrypt secrets file and could not back it up: {e}");
                        return HashMap::new();
                    }
                }
            }
            map
        }
    };
    let fresh = loaded.is_none();
    let mut map = loaded.unwrap_or_default();

    // Plaintext leftovers from older versions. Key files are only imported
    // into a brand-new store (an existing store is authoritative, so a stale
    // file can't resurrect a logged-out session); the Spotify token is
    // imported whenever the store lacks one. Every copy is deleted once the
    // encrypted store holds the data.
    let mut leftovers = Vec::new();
    let mut changed = fresh;
    for (key, file) in LEGACY_KEY_FILES {
        let file = PathBuf::from(file);
        if let Some(v) = read_trimmed(&file) {
            if fresh {
                map.entry(key.to_string()).or_insert(v);
            }
            leftovers.push(file);
        }
    }
    for file in legacy_spotify_token_paths() {
        if let Some(v) = read_trimmed(&file) {
            if !map.contains_key(SPOTIFY_TOKEN) {
                map.insert(SPOTIFY_TOKEN.to_string(), v);
                changed = true;
            }
            leftovers.push(file);
        }
    }
    if fresh {
        ingest_env(&mut map, SPOTIFY_CLIENT_ID, "RSPOTIFY_CLIENT_ID");
        ingest_env(&mut map, SPOTIFY_CLIENT_SECRET, "RSPOTIFY_CLIENT_SECRET");
        ingest_env(&mut map, SPOTIFY_REDIRECT_URI, "RSPOTIFY_REDIRECT_URI");
        map.entry(SPOTIFY_REDIRECT_URI.to_string())
            .or_insert_with(|| DEFAULT_SPOTIFY_REDIRECT.to_string());
    }

    let saved = !changed || match persist(&map) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("[secrets] Failed to save encrypted keys: {e}");
            false
        }
    };
    if saved && !leftovers.is_empty() {
        for file in &leftovers {
            let _ = fs::remove_file(file);
        }
        println!("[secrets] Removed {} plaintext key file(s); the encrypted store holds them.", leftovers.len());
    }
    map
}

fn read_trimmed(path: &Path) -> Option<String> {
    let v = fs::read_to_string(path).ok()?;
    let v = v.trim();
    (!v.is_empty()).then(|| v.to_string())
}

fn ingest_env(map: &mut HashMap<String, String>, key: &str, env: &str) {
    if let Ok(v) = std::env::var(env) {
        let v = v.trim();
        if !v.is_empty() {
            map.insert(key.to_string(), v.to_string());
        }
    }
}

fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        CryptProtectData(
            &input,
            w!("Chocola"),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|e| e.to_string())?;
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData as *mut core::ffi::c_void));
        Ok(out)
    }
}

fn dpapi_unprotect(blob: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: blob.len() as u32,
        pbData: blob.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|e| e.to_string())?;
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(output.pbData as *mut core::ffi::c_void));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_is_encrypted() {
        let data = br#"{"weather_api_key":"dummy-not-a-real-key"}"#;
        let enc = dpapi_protect(data).expect("protect");
        assert_ne!(&enc[..], &data[..]);
        assert!(!enc.starts_with(b"{"), "ciphertext must not be plaintext JSON");
        let dec = dpapi_unprotect(&enc).expect("unprotect");
        assert_eq!(dec, data);
    }
}
