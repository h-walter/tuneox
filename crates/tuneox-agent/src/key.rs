//! The Anthropic API key: in the macOS Keychain, or `ANTHROPIC_API_KEY`.

const SERVICE: &str = "TuneOx";
const ACCOUNT: &str = "anthropic-api-key";

/// The saved key, else `ANTHROPIC_API_KEY`.
pub fn get() -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Ok(k) = security_framework::passwords::get_generic_password(SERVICE, ACCOUNT) {
        return String::from_utf8(k).ok();
    }
    std::env::var("ANTHROPIC_API_KEY")
        .ok()
        .filter(|k| !k.is_empty())
}

/// Saves the key in the Keychain; an empty one deletes it.
#[cfg(target_os = "macos")]
pub fn set(key: &str) -> Result<(), String> {
    use security_framework::passwords::{delete_generic_password, set_generic_password};
    let key = key.trim();
    let out = if key.is_empty() {
        delete_generic_password(SERVICE, ACCOUNT).or(Ok(()))
    } else {
        set_generic_password(SERVICE, ACCOUNT, key.as_bytes())
    };
    out.map_err(|e: security_framework::base::Error| e.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn set(_key: &str) -> Result<(), String> {
    Err("saving the key needs macOS; set ANTHROPIC_API_KEY instead".into())
}
