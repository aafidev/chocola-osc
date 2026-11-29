use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

/// World + instance info parsed from VRChat logs.
#[derive(Debug, Clone, Default)]
pub struct WorldInfo {
    /// Display name of the current world, e.g. "The Black Cat"
    pub world_name: String,
    /// Raw instance number, e.g. "12345"
    pub instance_id: String,
    /// Human-readable instance type, e.g. "Public", "Friends+", "Invite"
    pub instance_type: String,
    /// Full VRChat location string for deep-linking, e.g. "wrld_xxx:12345~hidden(usr_yyy)~region(us)"
    pub full_location: String,
}

impl WorldInfo {
    /// "World Name · #12345 (Friends+)"  or just "Not in world"
    #[allow(dead_code)]
    pub fn display(&self) -> String {
        if self.world_name.is_empty() {
            return "Not in world".to_string();
        }
        if self.instance_id.is_empty() {
            return self.world_name.clone();
        }
        format!("{}  ·  #{} ({})", self.world_name, self.instance_id, self.instance_type)
    }
}

/// Returns full world + instance info, searching recent log files newest-first.
/// VRChat creates a new log file each launch — world join may be in a previous file.
pub fn get_world_info() -> WorldInfo {
    let dir = match vrc_log_dir() {
        Some(d) => d,
        None => return WorldInfo::default(),
    };
    // Collect all logs sorted newest-first
    let mut logs: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(rd) => rd.flatten()
            .filter(|e| {
                let n = e.file_name();
                let s = n.to_string_lossy();
                s.starts_with("output_log") && s.ends_with(".txt")
            })
            .map(|e| e.path())
            .collect(),
        Err(_) => return WorldInfo::default(),
    };
    logs.sort_by_key(|p| {
        fs::metadata(p).and_then(|m| m.modified()).ok()
    });
    logs.reverse(); // newest first

    // Search up to 5 recent log files — VRChat may have restarted
    for path in logs.iter().take(5) {
        if let Some(info) = read_world_info_from_log(path) {
            if !info.world_name.is_empty() {
                return info;
            }
        }
    }
    WorldInfo::default()
}

/// Diagnostic info — fast (no large file read), safe to call from UI thread.
pub struct LogDiagnostics {
    /// Absolute path to the VRChat log directory, or why it wasn't found.
    pub log_dir: String,
    /// Summary of recent log files (name + size), newest first.
    pub log_file: String,
    /// Size of the most recent log file in MB.
    pub log_size_mb: f64,
}

pub fn get_log_diagnostics() -> LogDiagnostics {
    let dir = match vrc_log_dir() {
        Some(d) => d,
        None => {
            return LogDiagnostics {
                log_dir: "Not found (LOCALAPPDATA env var missing or LocalLow\\VRChat\\VRChat doesn't exist)".to_string(),
                log_file: "—".to_string(),
                log_size_mb: 0.0,
            };
        }
    };
    let dir_str = dir.display().to_string();

    // Collect all logs sorted newest-first
    let mut logs: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(rd) => rd.flatten()
            .filter(|e| {
                let n = e.file_name();
                let s = n.to_string_lossy();
                s.starts_with("output_log") && s.ends_with(".txt")
            })
            .map(|e| e.path())
            .collect(),
        Err(_) => {
            return LogDiagnostics {
                log_dir: dir_str,
                log_file: "No output_log_*.txt files found".to_string(),
                log_size_mb: 0.0,
            };
        }
    };
    logs.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    logs.reverse();

    if logs.is_empty() {
        return LogDiagnostics {
            log_dir: dir_str,
            log_file: "No output_log_*.txt files found".to_string(),
            log_size_mb: 0.0,
        };
    }

    // Build summary of up to 5 most recent files
    let summary: Vec<String> = logs.iter().take(5).map(|p| {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let kb = fs::metadata(p).map(|m| m.len() / 1024).unwrap_or(0);
        format!("{name} ({kb} KB)")
    }).collect();

    let top_size_mb = fs::metadata(&logs[0])
        .map(|m| m.len() as f64 / (1024.0 * 1024.0))
        .unwrap_or(0.0);

    LogDiagnostics {
        log_dir: dir_str,
        log_file: summary.join(" │ "),
        log_size_mb: top_size_mb,
    }
}

/// Read the log tail and return diagnostic lines.
/// Returns: world marker lines (if any) + last 15 raw lines.
/// Reads 256 KB max — safe to call from UI on click.
pub fn get_log_marker_sample() -> Vec<String> {
    let dir = match vrc_log_dir() {
        Some(d) => d,
        None => return vec!["── Log directory not found ──".to_string()],
    };

    // Search all log files (newest first) so we don't miss one with world data
    let mut all_logs: Vec<std::path::PathBuf> = match fs::read_dir(&dir) {
        Ok(rd) => rd.flatten()
            .filter(|e| {
                let n = e.file_name();
                let s = n.to_string_lossy();
                s.starts_with("output_log") && s.ends_with(".txt")
            })
            .map(|e| e.path())
            .collect(),
        Err(e) => return vec![format!("Cannot read log dir: {}", e)],
    };
    all_logs.sort_by_key(|p| {
        fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
    });
    all_logs.reverse(); // newest first

    let mut out: Vec<String> = Vec::new();

    for path in &all_logs {
        let fname = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) => { out.push(format!("[{fname}] open error: {e}")); continue; }
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let size_kb = len / 1024;
        let tail = len.saturating_sub(256 * 1024);
        let _ = file.seek(SeekFrom::Start(tail));
        let mut buf = Vec::new();
        let _ = file.read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf);
        let all_lines: Vec<&str> = text.lines().collect();

        // World marker lines
        let markers: Vec<&str> = all_lines.iter()
            .filter(|l| l.contains("Entering Room") || l.contains("Joining wrld_"))
            .copied()
            .collect();

        out.push(format!("── {} ({} KB) ─── {} marker line(s)", fname, size_kb, markers.len()));
        if !markers.is_empty() {
            for m in markers.iter().rev().take(4) {
                out.push(format!("  WORLD  {}", m.trim()));
            }
        }
        // Last 12 raw lines regardless of content
        out.push("  Last lines:".to_string());
        for line in all_lines.iter().rev().take(12).rev() {
            if !line.trim().is_empty() {
                out.push(format!("  {}", line.trim()));
            }
        }
        out.push(String::new());

        // Stop after 2 files to keep output readable
        if out.len() > 50 { break; }
    }

    if out.is_empty() {
        out.push("No log files found".to_string());
    }
    out
}

/// Kept for backward compat.
#[allow(dead_code)]
pub fn get_current_world() -> Option<String> {
    let info = get_world_info();
    if info.world_name.is_empty() { None } else { Some(info.world_name) }
}

// ── Internal helpers ─────────────────────────────────────────────────────────

fn vrc_log_dir() -> Option<PathBuf> {
    let local = std::env::var("LOCALAPPDATA").ok()?;
    let appdata = PathBuf::from(local).parent()?.to_path_buf();
    let dir = appdata.join("LocalLow").join("VRChat").join("VRChat");
    dir.exists().then_some(dir)
}

#[allow(dead_code)]
fn latest_log(dir: &PathBuf) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            s.starts_with("output_log") && s.ends_with(".txt")
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

fn read_world_info_from_log(path: &PathBuf) -> Option<WorldInfo> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    // World-join entries can be hours old in a long session.
    // 32 MB covers even very verbose worlds running for 24+ h.
    const TAIL: u64 = 32 * 1024 * 1024;
    let tail = len.saturating_sub(TAIL);
    file.seek(SeekFrom::Start(tail)).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);

    const ROOM_MARKER: &str = "[Behaviour] Entering Room: ";
    const JOIN_MARKER: &str = "[Behaviour] Joining wrld_";

    let world_name = text
        .lines()
        .rev()
        .find_map(|line| {
            line.find(ROOM_MARKER).map(|pos| {
                line[pos + ROOM_MARKER.len()..].trim().to_string()
            })
        })
        .filter(|s| !s.is_empty())?;

    // Parse the most recent Joining line for instance details.
    let (instance_id, instance_type, full_location) = text
        .lines()
        .rev()
        .find_map(|line| {
            let pos = line.find(JOIN_MARKER)?;
            let rest = &line[pos + JOIN_MARKER.len()..]; // starts with "<world_id_tail>:..."
            // Build full location string: "wrld_<rest>" trimmed of whitespace
            let full_loc = format!("wrld_{}", rest.trim());
            // Find the colon separating world-id from instance-id
            let colon = rest.find(':')?;
            let after_colon = &rest[colon + 1..];
            // First segment before '~' is the instance number
            let parts: Vec<&str> = after_colon.split('~').collect();
            let id = parts[0].trim().to_string();
            if id.is_empty() {
                return None;
            }
            let mods: Vec<&str> = parts[1..]
                .iter()
                .map(|s| s.split('(').next().unwrap_or("").trim())
                .collect();
            let itype = if mods.contains(&"hidden") {
                "Friends+"
            } else if mods.contains(&"friends") {
                "Friends"
            } else if mods.contains(&"private") && after_colon.contains("canRequestInvite") {
                "Invite+"
            } else if mods.contains(&"private") {
                "Invite"
            } else if mods.contains(&"group") {
                "Group"
            } else {
                "Public"
            };
            Some((id, itype.to_string(), full_loc))
        })
        .unwrap_or_default();

    Some(WorldInfo { world_name, instance_id, instance_type, full_location })
}
