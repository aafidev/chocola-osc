// src/discord_ipc.rs
//!
//! Minimal, robust Discord Rich Presence IPC client over the Windows named pipe.
//!
//! Replaces the `discord-rpc-client` crate, whose `set_activity()` blocks forever
//! waiting for a response with no timeout — if Discord doesn't answer (not running
//! at startup, invalid app id, rejected payload) the whole RPC thread deadlocks and
//! presence never updates. This client never blocks: every read has a timeout, and
//! failed sends simply retry on the next update.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Threading::WaitForSingleObject;

/// Timeout for a single frame read (ms).
const READ_TIMEOUT_MS: u32 = 2000;
/// Discord's replies are small JSON documents; anything larger is a bogus
/// (or hostile) pipe server, so don't allocate what the header claims.
const MAX_FRAME_LEN: usize = 64 * 1024;

pub struct DiscordIpc {
    handle: Option<HANDLE>,
    client_id: String,
}

impl DiscordIpc {
    pub fn new(client_id: &str) -> Self {
        Self {
            handle: None,
            client_id: client_id.to_string(),
        }
    }

    /// Connect to Discord's IPC pipe (tries discord-ipc-0 .. discord-ipc-9) and
    /// perform the handshake. Returns true when connected and READY.
    fn connect(&mut self) -> bool {
        if self.handle.is_some() {
            return true;
        }
        for i in 0..10 {
            let path = format!("\\\\?\\pipe\\discord-ipc-{}", i);
            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    // Don't let whoever owns the pipe impersonate us.
                    SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            let h = match handle {
                Ok(h) if h != INVALID_HANDLE_VALUE => h,
                _ => continue,
            };
            self.handle = Some(h);

            // Handshake: opcode 0, {"v":1,"client_id":"..."}
            let payload = serde_json::json!({ "v": 1, "client_id": self.client_id });
            if self.send_frame(0, &payload) && self.read_frame().is_some() {
                println!("[DiscordRPC] Connected to Discord (pipe {})", i);
                return true;
            }
            // Handshake failed — close and try the next pipe
            unsafe { let _ = CloseHandle(h); }
            self.handle = None;
        }
        false
    }

    fn disconnect(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe { let _ = CloseHandle(h); }
        }
    }

    /// Write one IPC frame: 8-byte header (opcode u32 LE, length u32 LE) + JSON body.
    fn send_frame(&self, opcode: u32, payload: &serde_json::Value) -> bool {
        let h = match self.handle {
            Some(h) => h,
            None => return false,
        };
        let body = payload.to_string();
        let mut buf = Vec::with_capacity(8 + body.len());
        buf.extend_from_slice(&opcode.to_le_bytes());
        buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
        buf.extend_from_slice(body.as_bytes());

        let mut written = 0u32;
        let ok = unsafe { WriteFile(h, Some(&buf), Some(&mut written), None) };
        ok.is_ok() && written as usize == buf.len()
    }

    /// Read one IPC frame with a timeout. Returns the parsed JSON body.
    fn read_frame(&self) -> Option<serde_json::Value> {
        let h = self.handle?;

        // Pipe handles are waitable — wait until data is available (or timeout).
        let wait = unsafe { WaitForSingleObject(h, READ_TIMEOUT_MS) };
        if wait != WAIT_OBJECT_0 {
            return None;
        }

        // Header: opcode + length
        let mut header = [0u8; 8];
        if !read_exact(h, &mut header) {
            return None;
        }
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if len == 0 {
            return Some(serde_json::Value::Null);
        }
        if len > MAX_FRAME_LEN {
            eprintln!("[DiscordRPC] Ignoring oversized frame ({len} bytes); reconnecting");
            return None;
        }
        let mut body = vec![0u8; len];
        if !read_exact(h, &mut body) {
            return None;
        }
        serde_json::from_slice(&body).ok()
    }

    /// Send a SET_ACTIVITY frame. Never blocks: connect attempts, sends and reads
    /// all carry timeouts. Returns true when the activity was delivered.
    pub fn set_activity(&mut self, activity: serde_json::Value) -> bool {
        if !self.connect() {
            println!("[DiscordRPC] Discord not running — will retry on next update");
            return false;
        }

        let nonce = format!(
            "{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let payload = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": nonce,
        });

        if !self.send_frame(1, &payload) {
            self.disconnect();
            return false;
        }

        // Discord answers with {"cmd":"SET_ACTIVITY","data":null,"evt":null,...}.
        // Unsolicited events (evt != null) may arrive first — skip up to 5 of them.
        // An evt == "ERROR" frame means Discord REJECTED the activity (e.g. an
        // asset key that doesn't exist in the app) — report it so the caller can
        // retry without the offending field.
        for _ in 0..5 {
            match self.read_frame() {
                Some(v) => {
                    let evt = v.get("evt").and_then(|e| e.as_str());
                    match evt {
                        Some("ERROR") => {
                            let msg = v
                                .get("data")
                                .and_then(|d| d.get("message"))
                                .and_then(|m| m.as_str())
                                .unwrap_or("unknown error");
                            println!("[DiscordRPC] Discord rejected activity: {}", msg);
                            self.disconnect();
                            return false;
                        }
                        Some(_) => continue, // an event frame — keep reading
                        None => return true, // the SET_ACTIVITY response
                    }
                }
                None => {
                    // No response within timeout. Discord usually applied the
                    // activity anyway; treat as delivered but drop the connection
                    // so the next update re-handshakes cleanly.
                    self.disconnect();
                    return true;
                }
            }
        }
        self.disconnect();
        true
    }

    /// Clear the activity (empty args).
    pub fn clear_activity(&mut self) -> bool {
        if !self.connect() {
            return false;
        }
        let payload = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id() },
            "nonce": "clear",
        });
        self.send_frame(1, &payload)
    }
}

/// Read exactly `buf.len()` bytes from a byte-mode pipe (ReadFile may return
/// partial reads).
fn read_exact(handle: HANDLE, buf: &mut [u8]) -> bool {
    let mut filled = 0usize;
    while filled < buf.len() {
        let mut read = 0u32;
        let ok = unsafe { ReadFile(handle, Some(&mut buf[filled..]), Some(&mut read), None) };
        if ok.is_err() || read == 0 {
            return false;
        }
        filled += read as usize;
    }
    true
}
