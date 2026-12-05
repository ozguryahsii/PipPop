//! The language of messages that come from the backend (errors, Tor
//! status). The window translates its own text; this only follows the
//! choice made in Settings ("tr" or "en").

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set(lang: &str) {
    ENGLISH.store(lang == "en", Ordering::Relaxed);
}

pub fn en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// The Turkish or the English text, whichever is in use.
pub fn t(tr: &str, en_text: &str) -> String {
    if en() { en_text } else { tr }.to_owned()
}
