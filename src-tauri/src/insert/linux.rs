//! Linux. On X11 the app presses Ctrl+V in the focused app. On Wayland an app may not
//! press keys in other apps, so the text is only copied and the user pastes.

use enigo::Key;
use mirza_desktop_core::insert::{is_wayland_session, COPIED_NOTICE_FA};

pub const PASTE_MODIFIER: Key = Key::Control;
pub const PASTE_KEY: Key = Key::Unicode('v');

/// Why the text is only copied, for the log and the window; `None` when it is pasted.
pub fn copy_only_reason() -> Option<&'static str> {
    let session = std::env::var("XDG_SESSION_TYPE").ok();
    let display = std::env::var("WAYLAND_DISPLAY").ok();
    is_wayland_session(session.as_deref(), display.as_deref()).then_some("wayland")
}

pub fn copy_notice() -> &'static str {
    COPIED_NOTICE_FA
}
