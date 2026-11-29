use std::path::{Path, PathBuf};

/// Fonts and the app icon are embedded so a Start Menu launch still works
/// even if the working directory isn't the install folder. Disk copies next
/// to the exe (what the installer ships) win when present, so you can swap
/// them without rebuilding.
pub const INTER_TTF: &[u8] = include_bytes!("../fonts/extras/ttf/Inter-Regular.ttf");
pub const NERD_TTF: &[u8] = include_bytes!("../fonts/FiraCodeNerdFont-Regular.ttf");
pub const ICON_PNG: &[u8] = include_bytes!("../chocola_icon.png");

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn candidates(rel: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    out.push(exe_dir().join(rel));
    if let Ok(cwd) = std::env::current_dir() {
        out.push(cwd.join(rel));
    }
    out.push(PathBuf::from(rel));
    out
}

pub fn read_asset(rel: &str, embedded: &[u8]) -> Vec<u8> {
    for p in candidates(rel) {
        if let Ok(bytes) = std::fs::read(&p) {
            println!("✅ Loaded {rel} from {}", p.display());
            return bytes;
        }
    }
    println!("✅ Using embedded {rel}");
    embedded.to_vec()
}
