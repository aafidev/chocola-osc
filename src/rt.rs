//! One tokio runtime for the whole app.
//!
//! `Runtime::new()` starts one worker thread per CPU core, so every ad-hoc
//! runtime (Spotify poll, weather, each search/playlist/transport command)
//! used to cost a few dozen threads. Everything async now shares this one;
//! callers on plain threads use `block_on`, which is safe from many threads
//! at once (never call it from inside async code).

use std::sync::OnceLock;
use tokio::runtime::Runtime;

pub fn get() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("chocola-rt")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    get().block_on(f)
}
