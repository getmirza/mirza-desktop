//! Windows. The app presses Ctrl+V in the focused app. A window that runs as
//! administrator ignores key presses from an app that does not.

use enigo::Key;
use mirza_desktop_core::insert::COPIED_NOTICE_FA;

pub const PASTE_MODIFIER: Key = Key::Control;
/// The "V" key by its virtual-key code (VK_V), so it is the same key under a Persian layout.
pub const PASTE_KEY: Key = Key::Other(0x56);

pub fn copy_only_reason() -> Option<&'static str> {
    None
}

pub fn copy_notice() -> &'static str {
    COPIED_NOTICE_FA
}
