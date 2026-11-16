//! Puts the dictated text into the focused app: save the clipboard, set the text,
//! press the paste keys, put the clipboard back.
//!
//! The clipboard and the keys are traits, so the order of the steps is tested without
//! a desktop. The Tauri crate has the real ones, per platform.

use std::time::Duration;

/// The text clipboard of the desktop.
pub trait Clipboard {
    /// `Ok(None)` when the clipboard is empty or holds something that is not text.
    fn get_text(&mut self) -> Result<Option<String>, String>;
    fn set_text(&mut self, text: &str) -> Result<(), String>;
}

/// Presses the platform's paste shortcut (Ctrl+V, or Cmd+V on macOS).
pub trait PasteKeys {
    fn paste(&mut self) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertMode {
    /// Paste into the focused app and put the clipboard back.
    Paste,
    /// Only copy: the desktop does not let the app press keys (Wayland, or macOS
    /// without the Accessibility permission). The user pastes.
    CopyOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertOutcome {
    /// The text was pasted. `clipboard_restored` is false when the old clipboard could
    /// not be put back (the text stays on the clipboard then).
    Pasted { clipboard_restored: bool },
    /// The text is on the clipboard and the user has to paste it.
    /// `paste_failed` is true when pasting was tried and the keys could not be pressed.
    Copied { paste_failed: bool },
}

/// The clipboard could not take the text, so nothing reached the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertError(pub String);

/// The clipboard owner needs a moment before another app can read the new text.
pub const SETTLE: Duration = Duration::from_millis(80);
/// The focused app reads the clipboard after the key press; restoring earlier would
/// paste the old content.
pub const PASTE_WAIT: Duration = Duration::from_millis(350);

/// The shown notice when the user has to paste.
pub const COPIED_NOTICE_FA: &str = "متن کپی شد؛ برای گذاشتن آن Ctrl+V را بزنید.";
pub const COPIED_NOTICE_MAC_FA: &str = "متن کپی شد؛ برای گذاشتن آن Cmd+V را بزنید.";

pub fn insert_text(
    text: &str,
    mode: InsertMode,
    clipboard: &mut dyn Clipboard,
    keys: &mut dyn PasteKeys,
    mut pause: impl FnMut(Duration),
) -> Result<InsertOutcome, InsertError> {
    if mode == InsertMode::CopyOnly {
        clipboard.set_text(text).map_err(InsertError)?;
        return Ok(InsertOutcome::Copied {
            paste_failed: false,
        });
    }
    // An unreadable clipboard is treated as "nothing to put back".
    let saved = clipboard.get_text().ok().flatten();
    clipboard.set_text(text).map_err(InsertError)?;
    pause(SETTLE);
    if keys.paste().is_err() {
        // The text stays on the clipboard: the user can still paste it.
        return Ok(InsertOutcome::Copied { paste_failed: true });
    }
    pause(PASTE_WAIT);
    let clipboard_restored = match saved {
        Some(previous) => clipboard.set_text(&previous).is_ok(),
        // Nothing was there before; the dictated text may stay.
        None => true,
    };
    Ok(InsertOutcome::Pasted { clipboard_restored })
}

/// True on a Linux Wayland session, where an app cannot press keys in other apps.
/// Takes the values of `XDG_SESSION_TYPE` and `WAYLAND_DISPLAY`.
pub fn is_wayland_session(xdg_session_type: Option<&str>, wayland_display: Option<&str>) -> bool {
    match xdg_session_type.map(str::trim).filter(|s| !s.is_empty()) {
        Some(kind) if kind.eq_ignore_ascii_case("wayland") => true,
        Some(kind) if kind.eq_ignore_ascii_case("x11") => false,
        _ => wayland_display.is_some_and(|display| !display.trim().is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Every step in order, shared by the fake clipboard, the fake keys and the pauses.
    type Steps = Rc<RefCell<Vec<String>>>;

    struct FakeClipboard {
        content: Option<String>,
        steps: Steps,
        fail_get: bool,
        /// Fails `set_text` from this call on (1-based); 0 never fails.
        fail_set_from: usize,
        sets: usize,
    }

    impl FakeClipboard {
        fn holding(content: Option<&str>, steps: &Steps) -> Self {
            Self {
                content: content.map(str::to_string),
                steps: steps.clone(),
                fail_get: false,
                fail_set_from: 0,
                sets: 0,
            }
        }
    }

    impl Clipboard for FakeClipboard {
        fn get_text(&mut self) -> Result<Option<String>, String> {
            self.steps.borrow_mut().push("get".into());
            if self.fail_get {
                return Err("not text".into());
            }
            Ok(self.content.clone())
        }

        fn set_text(&mut self, text: &str) -> Result<(), String> {
            self.sets += 1;
            if self.fail_set_from != 0 && self.sets >= self.fail_set_from {
                self.steps.borrow_mut().push("set failed".into());
                return Err("clipboard busy".into());
            }
            self.steps.borrow_mut().push(format!("set {text}"));
            self.content = Some(text.to_string());
            Ok(())
        }
    }

    struct FakeKeys {
        steps: Steps,
        fail: bool,
    }

    impl PasteKeys for FakeKeys {
        fn paste(&mut self) -> Result<(), String> {
            if self.fail {
                self.steps.borrow_mut().push("paste failed".into());
                return Err("no display".into());
            }
            self.steps.borrow_mut().push("paste".into());
            Ok(())
        }
    }

    fn run(
        mode: InsertMode,
        clipboard: &mut FakeClipboard,
        fail_keys: bool,
    ) -> (Result<InsertOutcome, InsertError>, Vec<String>) {
        let steps = clipboard.steps.clone();
        let mut keys = FakeKeys {
            steps: steps.clone(),
            fail: fail_keys,
        };
        let pauses = steps.clone();
        let result = insert_text("سلام دنیا", mode, clipboard, &mut keys, |d| {
            pauses.borrow_mut().push(format!("wait {}", d.as_millis()));
        });
        let recorded = steps.borrow().clone();
        (result, recorded)
    }

    #[test]
    fn saves_sets_pastes_then_restores() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(Some("old"), &steps);
        let (result, steps) = run(InsertMode::Paste, &mut clipboard, false);
        assert_eq!(
            result,
            Ok(InsertOutcome::Pasted {
                clipboard_restored: true
            })
        );
        assert_eq!(
            steps,
            [
                "get",
                "set سلام دنیا",
                "wait 80",
                "paste",
                "wait 350",
                "set old"
            ]
        );
        assert_eq!(clipboard.content.as_deref(), Some("old"));
    }

    #[test]
    fn an_empty_clipboard_has_nothing_to_restore() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(None, &steps);
        let (result, steps) = run(InsertMode::Paste, &mut clipboard, false);
        assert_eq!(
            result,
            Ok(InsertOutcome::Pasted {
                clipboard_restored: true
            })
        );
        assert_eq!(
            steps,
            ["get", "set سلام دنیا", "wait 80", "paste", "wait 350"]
        );
    }

    #[test]
    fn a_clipboard_that_is_not_text_is_not_an_error() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(Some("image"), &steps);
        clipboard.fail_get = true;
        let (result, steps) = run(InsertMode::Paste, &mut clipboard, false);
        assert_eq!(
            result,
            Ok(InsertOutcome::Pasted {
                clipboard_restored: true
            })
        );
        assert_eq!(steps.last().map(String::as_str), Some("wait 350"));
    }

    #[test]
    fn when_the_keys_fail_the_text_stays_on_the_clipboard() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(Some("old"), &steps);
        let (result, steps) = run(InsertMode::Paste, &mut clipboard, true);
        assert_eq!(result, Ok(InsertOutcome::Copied { paste_failed: true }));
        assert_eq!(steps, ["get", "set سلام دنیا", "wait 80", "paste failed"]);
        assert_eq!(clipboard.content.as_deref(), Some("سلام دنیا"));
    }

    #[test]
    fn copy_only_never_touches_the_keys_or_the_old_clipboard() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(Some("old"), &steps);
        let (result, steps) = run(InsertMode::CopyOnly, &mut clipboard, false);
        assert_eq!(
            result,
            Ok(InsertOutcome::Copied {
                paste_failed: false
            })
        );
        assert_eq!(steps, ["set سلام دنیا"]);
        assert_eq!(clipboard.content.as_deref(), Some("سلام دنیا"));
    }

    #[test]
    fn a_clipboard_that_refuses_the_text_is_an_error_and_no_key_is_pressed() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(Some("old"), &steps);
        clipboard.fail_set_from = 1;
        let (result, steps) = run(InsertMode::Paste, &mut clipboard, false);
        assert_eq!(result, Err(InsertError("clipboard busy".into())));
        assert_eq!(steps, ["get", "set failed"]);
        assert_eq!(clipboard.content.as_deref(), Some("old"));
    }

    #[test]
    fn a_failed_restore_is_reported() {
        let steps = Steps::default();
        let mut clipboard = FakeClipboard::holding(Some("old"), &steps);
        clipboard.fail_set_from = 2;
        let (result, _) = run(InsertMode::Paste, &mut clipboard, false);
        assert_eq!(
            result,
            Ok(InsertOutcome::Pasted {
                clipboard_restored: false
            })
        );
    }

    #[test]
    fn wayland_is_detected_from_the_session_variables() {
        assert!(is_wayland_session(Some("wayland"), Some("wayland-0")));
        assert!(is_wayland_session(Some("Wayland"), None));
        assert!(!is_wayland_session(Some("x11"), None));
        // XWayland apps see both; the session type decides.
        assert!(!is_wayland_session(Some("x11"), Some("wayland-0")));
        assert!(is_wayland_session(None, Some("wayland-0")));
        assert!(is_wayland_session(Some("tty"), Some("wayland-1")));
        assert!(!is_wayland_session(None, None));
        assert!(!is_wayland_session(Some(""), Some("")));
    }
}
