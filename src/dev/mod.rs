//! Developer-only features.
//!
//! This whole module is compiled only with `--features dev`. Public builds
//! (the MSI, `cargo build` with default features) contain none of it: no
//! hidden page.
//!
//! On a dev build, the Developer page opens with Ctrl+Shift+D and unlocks only
//! while Chocola is signed in to VRChat with an allowed account (hashed ids
//! from the build-time `CHOCOLA_DEV_ALLOW`, see `account`). The tools then
//! also appear in the sidebar.
//!
//! This hides features; it doesn't protect them: the source is public, so
//! anyone can build with their own allowlist. Never put real secrets in this
//! module. Keys and tokens belong in `secrets`.

pub mod account;
