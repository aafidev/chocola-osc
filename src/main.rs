mod osc;
mod app;
mod rspotify;

mod ytdl;
mod weather;
mod media;
mod video_cache;
mod public_proxy;
mod vrchat_log;
mod win_util;
mod track_info;
mod fonts;
mod rich_presence;
mod player;
mod vrchat_api;
mod vr_overlay;
mod playspace;
mod chatbox;
mod console;
mod discord_ipc;
mod theme;
mod style;
mod assets;
mod secrets;
mod shader_package;
mod rt;
mod utils {
    pub mod process;
}

mod loopback;
mod ha_bridge;

#[cfg(feature = "dev")]
mod dev;
mod updater;

use eframe::egui;
use ctrlc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    // Started by VRChat as its yt-dlp.exe (see `video_cache`): resolve the
    // video and exit, before anything app-related runs.
    if video_cache::is_stub() {
        std::process::exit(video_cache::run_stub());
    }

    // One Chocola at a time: a second launch just brings the first forward.
    if win_util::another_instance_running() {
        win_util::focus_other_instance();
        return Ok(());
    }

    // Developer convenience only: release builds never read a `.env` from the
    // working directory (keys live in the encrypted store).
    #[cfg(debug_assertions)]
    dotenv::dotenv().ok();

    crate::console::init();
    // Open and validate the font chain (17 system fonts) while the workers
    // and window start, instead of on the first frame.
    std::thread::spawn(|| once_cell::sync::Lazy::force(&fonts::CHAIN));
    crate::console::step("starting background workers");

    // Setup Ctrl+C handler
    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
        std::process::exit(0);
    }).expect("Error setting Ctrl-C handler");

    // Start the SteamVR overlay worker (idles until enabled in the UI).
    vr_overlay::spawn();
    // Desktop audio → OSC for the Perplexity shader Voice path.
    loopback::spawn();
    // VR battery -> Home Assistant (idles unless turned on in Settings).
    ha_bridge::spawn();
    // Check GitHub for a newer signed release.
    updater::spawn();
    // Webcam face tracking → OSC (idles until enabled in the UI).

    crate::console::step("loading the window icon");
    let icon = load_window_icon();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Chocola")
            .with_inner_size([980.0, 660.0])
            .with_min_inner_size([720.0, 480.0])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Chocola",
        options,
        Box::new(|_cc| Box::new(app::AppMonitor::default())),
    )
}

/// Window / taskbar icon. This is separate from the .exe resource that
/// `build.rs` embeds via winres — without this, egui shows the default "e".
fn load_window_icon() -> egui::IconData {
    match eframe::icon_data::from_png_bytes(include_bytes!("../chocola_icon.png")) {
        Ok(icon) => {
            println!("✅ Window icon loaded (Chocola).");
            icon
        }
        Err(e) => {
            println!("❌ Failed to load window icon: {e}");
            egui::IconData::default()
        }
    }
}
