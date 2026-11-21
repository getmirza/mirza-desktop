//! Puts text into the focused app with the real clipboard and real key presses.
//!
//! The order of the steps (save, set, paste, restore) is `mirza_desktop_core::insert`.
//! This module has the devices; each platform file says which keys paste and whether
//! the desktop lets the app press them.

use std::sync::{mpsc, Mutex};
use std::time::Duration;

use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use mirza_desktop_core::insert::{
    insert_text, Clipboard, InsertError, InsertMode, InsertOutcome, PasteKeys,
};
use tauri::AppHandle;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

pub use platform::{copy_notice, copy_only_reason};

/// One clipboard for the life of the app: on Linux the app that set the clipboard has
/// to stay around to hand the text over, also after the dictation.
static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

struct SystemClipboard<'a>(&'a mut arboard::Clipboard);

impl Clipboard for SystemClipboard<'_> {
    fn get_text(&mut self) -> Result<Option<String>, String> {
        match self.0.get_text() {
            Ok(text) => Ok(Some(text)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.0.set_text(text.to_owned()).map_err(|e| e.to_string())
    }
}

/// Presses the paste keys on the main thread (macOS needs that for key events).
struct MainThreadKeys<'a> {
    app: &'a AppHandle,
}

impl PasteKeys for MainThreadKeys<'_> {
    fn paste(&mut self) -> Result<(), String> {
        let (done, result) = mpsc::channel();
        self.app
            .run_on_main_thread(move || {
                let _ = done.send(press(platform::PASTE_MODIFIER, platform::PASTE_KEY));
            })
            .map_err(|e| e.to_string())?;
        result
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "the paste keys did not answer".to_string())?
    }
}

/// Holds `modifier`, taps `key`, releases `modifier`.
fn press(modifier: Key, key: Key) -> Result<(), String> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;
    // The user may still hold keys of the dictation shortcut; with them down the
    // focused app would see another shortcut, not paste.
    for held in [Key::Alt, Key::Shift, Key::Control, Key::Meta] {
        if held != modifier {
            let _ = enigo.key(held, Direction::Release);
        }
    }
    enigo
        .key(modifier, Direction::Press)
        .map_err(|e| e.to_string())?;
    let tapped = enigo.key(key, Direction::Click).map_err(|e| e.to_string());
    let released = enigo
        .key(modifier, Direction::Release)
        .map_err(|e| e.to_string());
    tapped.and(released)
}

/// Whether the text is pasted or only copied on this desktop.
pub fn mode() -> InsertMode {
    if copy_only_reason().is_some() {
        InsertMode::CopyOnly
    } else {
        InsertMode::Paste
    }
}

/// Presses the paste keys on the calling thread.
struct ThisThreadKeys;

impl PasteKeys for ThisThreadKeys {
    fn paste(&mut self) -> Result<(), String> {
        press(platform::PASTE_MODIFIER, platform::PASTE_KEY)
    }
}

fn insert_with(text: &str, keys: &mut dyn PasteKeys) -> Result<InsertOutcome, InsertError> {
    let mut guard = CLIPBOARD
        .lock()
        .map_err(|_| InsertError("clipboard lock".into()))?;
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new().map_err(|e| InsertError(e.to_string()))?);
    }
    let Some(clipboard) = guard.as_mut() else {
        return Err(InsertError("no clipboard".into()));
    };
    insert_text(
        text,
        mode(),
        &mut SystemClipboard(clipboard),
        keys,
        std::thread::sleep,
    )
}

/// Inserts `text` into the focused app. Blocks for about half a second; never call it
/// on the main thread (the key press runs there).
pub fn insert(app: &AppHandle, text: &str) -> Result<InsertOutcome, InsertError> {
    insert_with(text, &mut MainThreadKeys { app })
}

/// The same without the app, pressing the keys on the calling thread. For the
/// `paste_check` tool, which tries the real clipboard and keys on a desktop.
pub fn insert_from_this_thread(text: &str) -> Result<InsertOutcome, InsertError> {
    insert_with(text, &mut ThisThreadKeys)
}

/// Puts `text` on the clipboard and leaves it there (the copy buttons of the window).
pub fn copy(text: &str) -> Result<(), String> {
    let mut guard = CLIPBOARD.lock().map_err(|_| "clipboard lock".to_string())?;
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    match guard.as_mut() {
        Some(clipboard) => clipboard
            .set_text(text.to_owned())
            .map_err(|e| e.to_string()),
        None => Err("no clipboard".to_string()),
    }
}

/// The text on the clipboard now, for the `paste_check` tool.
pub fn clipboard_text() -> Option<String> {
    let mut guard = CLIPBOARD.lock().ok()?;
    guard.as_mut()?.get_text().ok()
}

/// True on macOS while the app is not allowed under Accessibility, so pasting cannot work yet.
pub fn needs_accessibility() -> bool {
    #[cfg(target_os = "macos")]
    {
        !platform::accessibility_allowed()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
