// src/console.rs
//
// The animated boot readout: ASCII banner, a spinning per-step log and
// durations, printed to stdout while Chocola starts. Visible whenever the
// app runs with a console attached (debug runs from an IDE, launching from
// a terminal); the installed GUI build has no console and this is silent.
// All output is plain ANSI; if the terminal can't do colors it still reads
// fine.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Caramel / chocolate tones.
const C_ACCENT: &str = "\x1b[38;5;179m";
const C_PINK: &str = "\x1b[38;5;218m";
const C_DIM: &str = "\x1b[38;5;244m";
const C_OK: &str = "\x1b[38;5;114m";
const C_RESET: &str = "\x1b[0m";

static BOOTING: AtomicBool = AtomicBool::new(false);
/// Current boot step; owned by `step`/`done`, read by the spinner thread.
static STEP: Mutex<String> = Mutex::new(String::new());
static STEP_START: Mutex<Option<Instant>> = Mutex::new(None);
static BOOT_START: Mutex<Option<Instant>> = Mutex::new(None);
/// Width of the last spinner line, so a shorter overwrite clears it fully.
static LINE: AtomicUsize = AtomicUsize::new(0);

fn enable_vt() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, CONSOLE_MODE,
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_OUTPUT_HANDLE,
        };
        unsafe {
            if let Ok(h) = GetStdHandle(STD_OUTPUT_HANDLE) {
                let mut mode = CONSOLE_MODE(0);
                if GetConsoleMode(h, &mut mode).is_ok() {
                    let _ = SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
                }
            }
        }
    }
}

const BANNER: &str = r"          ██████╗██╗  ██╗ ██████╗  █████╗  ██████╗ ██╗ █████╗     
         ██╔════╝██║  ██║██╔═══██╗██╔════╝██╔═══██╗██║██╔══██╗    
         ██║     ███████║██║   ██║██║     ██║   ██║██║███████║    
         ██║     ██╔══██║██║   ██║██║     ██║   ██║██║██╔══██║    
         ╚██████╗██║  ██║╚██████╔╝╚██████╗╚██████╔╝██████╗██║  ██║
          ╚═════╝╚═╝  ╚═╝ ╚═════╝  ╚═════╝ ╚═════╝ ╚═════╝╚═╝  ╚═╝";

/// Print the banner and start the spinner thread. Call once, first thing in
/// `main` after the single-instance check.
pub fn init() {
    enable_vt();
    *BOOT_START.lock().unwrap() = Some(Instant::now());
    let w = std::io::stdout();
    let mut out = w.lock();
    let _ = writeln!(out, "{C_ACCENT}{BANNER}{C_RESET}");
    let _ = writeln!(
        out,
        "  {C_PINK}Chocola {C_DIM}— VRChat OSC toolkit {C_DIM}v{}{C_RESET}\n",
        env!("CARGO_PKG_VERSION")
    );
    drop(out);
    BOOTING.store(true, Ordering::Relaxed);
    std::thread::Builder::new()
        .name("boot-console".into())
        .spawn(|| {
            let mut i = 0usize;
            while BOOTING.load(Ordering::Relaxed) {
                let step = STEP.lock().unwrap().clone();
                let w = std::io::stdout();
                let mut out = w.lock();
                let line = format!("  {} {}", SPINNER[i % SPINNER.len()], step);
                if !step.is_empty() {
                    let _ = write!(out, "\r{line} ");
                    let _ = out.flush();
                    LINE.store(line.chars().count() + 1, Ordering::Relaxed);
                }
                drop(out);
                i = i.wrapping_add(1);
                std::thread::sleep(Duration::from_millis(90));
            }
        })
        .ok();
}

/// Move on to the next boot step. The previous step's line is finalized with
/// a ✓ and its duration.
pub fn step(name: &str) {
    let (prev, dur) = {
        let mut step = STEP.lock().unwrap();
        let mut started = STEP_START.lock().unwrap();
        let prev = step.clone();
        let dur = started.take().map(|t| t.elapsed());
        *step = name.to_string();
        *started = Some(Instant::now());
        (prev, dur)
    };
    let w = std::io::stdout();
    let mut out = w.lock();
    if !prev.is_empty() {
        let time = dur.map(|d| format!("{C_DIM}{}ms{C_RESET}", d.as_millis())).unwrap_or_default();
        let _ = write!(out, "\r  {C_OK}✓{C_RESET} {prev} {time}");
        let pad = LINE.load(Ordering::Relaxed).saturating_sub(prev.chars().count() + 6);
        let _ = write!(out, "{}\n", " ".repeat(pad));
    }
    let _ = out.flush();
}

/// Boot finished: finalize the last step and print the total.
pub fn done() {
    let total = BOOT_START.lock().unwrap().take().map(|t| t.elapsed());
    step("");
    let w = std::io::stdout();
    let mut out = w.lock();
    let _ = write!(out, "\r                        ");
    let secs = total.map(|t| t.as_secs_f64()).unwrap_or(0.0);
    let _ = writeln!(
        out,
        "\r  {C_OK}ready{C_RESET} {C_DIM}in {secs:.2}s — press Ctrl+C to quit{C_RESET}\n",
    );
    let _ = out.flush();
    BOOTING.store(false, Ordering::Relaxed);
}
