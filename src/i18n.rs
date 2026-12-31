//! Two languages, side by side at the call site: English (default) and Portuguese.

use std::sync::atomic::{AtomicBool, Ordering};

static PORTUGUESE: AtomicBool = AtomicBool::new(false);

pub fn set_portuguese(on: bool) {
    PORTUGUESE.store(on, Ordering::Relaxed);
}

pub fn portuguese() -> bool {
    PORTUGUESE.load(Ordering::Relaxed)
}

pub fn tr(en: &'static str, pt: &'static str) -> &'static str {
    if portuguese() { pt } else { en }
}

/// `format!` in the current language.
macro_rules! tf {
    ($en:literal, $pt:literal $(, $($arg:tt)*)?) => {
        if $crate::i18n::portuguese() { format!($pt $(, $($arg)*)?) } else { format!($en $(, $($arg)*)?) }
    };
}
pub(crate) use tf;
