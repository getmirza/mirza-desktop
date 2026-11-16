//! macOS. The app presses Cmd+V, which needs the Accessibility permission
//! (System Settings › Privacy & Security › Accessibility). Without it the key press
//! fails, the text stays on the clipboard, and the user pastes.

use enigo::Key;
use mirza_desktop_core::insert::COPIED_NOTICE_MAC_FA;

pub const PASTE_MODIFIER: Key = Key::Meta;
/// The "V" key by its position (kVK_ANSI_V), so it is the same key under a Persian layout.
pub const PASTE_KEY: Key = Key::Other(9);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

/// True when the user has allowed the app under Accessibility.
pub fn accessibility_allowed() -> bool {
    // SAFETY: the function takes no arguments and only reads the process's trust state.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Pasting is always tried: the first try without the permission makes macOS show its
/// prompt, and the text stays on the clipboard.
pub fn copy_only_reason() -> Option<&'static str> {
    None
}

pub fn copy_notice() -> &'static str {
    COPIED_NOTICE_MAC_FA
}
