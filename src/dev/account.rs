//! Developer access: unlocked by the VRChat account signed in to Chocola.
//!
//! The allowlist is never in the source. It's a comma-separated list of
//! SHA-256 hashes (see [`id_hash`]) baked in at build time from the
//! `CHOCOLA_DEV_ALLOW` env var, which is set in an untracked local
//! `.cargo/config.toml`. A dev build made without it unlocks for nobody.
//!
//! The account id comes from Chocola's own VRChat session (`/auth/user`), so
//! being "signed in" here means being signed in to VRChat in Chocola with an
//! allowed account. Signing out of VRChat hides the tools again.
//!
//! This hides features; it isn't tamper-proof. Anyone building from source
//! can bake in their own hash or delete the check. Keep secrets out of dev code.

use sha2::{Digest, Sha256};
use std::sync::Mutex;

const ALLOW: Option<&str> = option_env!("CHOCOLA_DEV_ALLOW");
/// Domain-separates these hashes from any other SHA-256 of a VRChat id.
const SALT: &str = "chocola-dev-allow:v1:";

/// Hex SHA-256 of a VRChat user id, the form stored in `CHOCOLA_DEV_ALLOW`.
pub fn id_hash(user_id: &str) -> String {
    let digest = Sha256::digest(format!("{SALT}{}", user_id.trim()).as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn allowed_hashes() -> impl Iterator<Item = &'static str> {
    ALLOW.unwrap_or("").split(',').map(str::trim).filter(|h| h.len() == 64)
}

/// True when this build has an allowlist at all.
pub fn allowlist_configured() -> bool {
    allowed_hashes().next().is_some()
}

fn is_allowed(user_id: &str) -> bool {
    let h = id_hash(user_id);
    allowed_hashes().any(|a| a.eq_ignore_ascii_case(&h))
}

/// (last user id checked, result): avoids hashing every frame.
static CACHE: Mutex<(String, bool)> = Mutex::new((String::new(), false));

/// Signed in to VRChat in Chocola with an allowed account.
pub fn signed_in() -> bool {
    let Some(id) = crate::vrchat_api::current_user_id() else {
        return false;
    };
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.0 != id {
        *c = (id.clone(), is_allowed(&id));
    }
    c.1
}

pub fn vrchat_signed_in() -> bool {
    crate::vrchat_api::current_user_id().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_and_salted() {
        let h = id_hash("usr_00000000-0000-0000-0000-000000000000");
        assert_eq!(h.len(), 64);
        assert_eq!(h, id_hash("  usr_00000000-0000-0000-0000-000000000000 "));
        let plain: String = Sha256::digest(b"usr_00000000-0000-0000-0000-000000000000")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_ne!(h, plain);
    }

    /// Checks the local allowlist against a real id without committing it:
    /// `CHOCOLA_TEST_ID=usr_… cargo test --features dev -- --ignored allowlist`
    #[test]
    #[ignore]
    fn allowlist_accepts_test_id() {
        let id = std::env::var("CHOCOLA_TEST_ID").expect("set CHOCOLA_TEST_ID");
        assert!(allowlist_configured());
        assert!(is_allowed(&id));
    }

    #[test]
    fn unknown_id_is_not_allowed() {
        assert!(!is_allowed("usr_ffffffff-ffff-ffff-ffff-ffffffffffff"));
    }
}
