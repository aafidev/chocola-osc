//! Encrypted-at-rest secrets for end-user API keys.
//!
//! Stored under `%APPDATA%\Chocola\secrets.dpapi`, protected with Windows DPAPI
//! so only this Windows user on this machine can decrypt them. The installer
//! never ships keys; the user pastes them in the UI and they persist.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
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

const DEFAULT_SPOTIFY_REDIRECT: &str = "http://127.0.0.1:8000/callback";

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

pub fn spotify_token_path() -> PathBuf {
    app_dir().join("spotify_token.json")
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

fn persist(map: &HashMap<String, String>) -> std::io::Result<()> {
    fs::create_dir_all(app_dir())?;
    // Keep the directory around for the Spotify token cache too.
    let json = serde_json::to_vec(map)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let enc = dpapi_protect(&json)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    fs::write(secrets_path(), enc)
}

fn load_or_migrate() -> HashMap<String, String> {
    migrate_spotify_token();
    let path = secrets_path();
    if let Ok(bytes) = fs::read(&path) {
        if let Ok(plain) = dpapi_unprotect(&bytes) {
            if let Ok(map) = serde_json::from_slice::<HashMap<String, String>>(&plain) {
                return map;
            }
        }
        eprintln!("[secrets] Could not decrypt existing secrets file.");
    }

    let mut map = HashMap::new();
    ingest_file(&mut map, WEATHER_API_KEY, ".weather_api_key");
    ingest_file(&mut map, DISCORD_APP_ID, ".discord_app_id");
    ingest_file(&mut map, VRCHAT_AUTH, ".vrchat_auth");
    ingest_env(&mut map, SPOTIFY_CLIENT_ID, "RSPOTIFY_CLIENT_ID");
    ingest_env(&mut map, SPOTIFY_CLIENT_SECRET, "RSPOTIFY_CLIENT_SECRET");
    ingest_env(&mut map, SPOTIFY_REDIRECT_URI, "RSPOTIFY_REDIRECT_URI");
    if !map.contains_key(SPOTIFY_REDIRECT_URI) {
        map.insert(
            SPOTIFY_REDIRECT_URI.to_string(),
            DEFAULT_SPOTIFY_REDIRECT.to_string(),
        );
    }
    if !map.is_empty() {
        if persist(&map).is_ok() {
            println!("[secrets] Migrated existing keys into encrypted AppData store.");
        }
    }
    map
}

fn ingest_file(map: &mut HashMap<String, String>, key: &str, path: &str) {
    if let Ok(v) = fs::read_to_string(path) {
        let v = v.trim();
        if !v.is_empty() {
            map.insert(key.to_string(), v.to_string());
        }
    }
}

fn ingest_env(map: &mut HashMap<String, String>, key: &str, env: &str) {
    if let Ok(v) = std::env::var(env) {
        let v = v.trim();
        if !v.is_empty() {
            map.insert(key.to_string(), v.to_string());
        }
    }
}

fn migrate_spotify_token() {
    let dest = spotify_token_path();
    if dest.exists() {
        return;
    }
    let mut candidates = vec![PathBuf::from(".spotify_token_cache.json")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(".spotify_token_cache.json"));
        }
    }
    for src in candidates {
        if src.exists() {
            if fs::copy(&src, &dest).is_ok() {
                println!("[secrets] Copied Spotify token cache into AppData.");
            }
            return;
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
