// Turns a key press in the window into the shortcut text the app registers,
// e.g. Ctrl+Alt+Space. Kept free of the DOM and Tauri so it is tested alone.

export interface KeyPress {
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

const MODIFIER_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
  "OSLeft",
  "OSRight",
]);

/** True while only Ctrl, Alt, Shift or the system key is down: the shortcut is not complete yet. */
export function isModifierOnly(press: KeyPress): boolean {
  return MODIFIER_CODES.has(press.code);
}

function keyName(code: string): string | null {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  const named = ["Space", "Enter", "Tab", "Backquote", "Minus", "Equal", "Comma", "Period", "Slash", "Semicolon", "Quote", "BracketLeft", "BracketRight", "Backslash", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown", "Insert", "Delete"];
  return named.includes(code) ? code : null;
}

/**
 * The shortcut for a key press, or null when the press cannot be one.
 * A shortcut needs Ctrl, Alt or the system key (a plain letter would be taken away
 * from typing); only the function keys may stand alone.
 */
export function shortcutFromKeyPress(press: KeyPress): string | null {
  if (isModifierOnly(press)) return null;
  const key = keyName(press.code);
  if (!key) return null;
  const parts: string[] = [];
  if (press.ctrlKey) parts.push("Ctrl");
  if (press.altKey) parts.push("Alt");
  if (press.shiftKey) parts.push("Shift");
  if (press.metaKey) parts.push("Super");
  const strong = press.ctrlKey || press.altKey || press.metaKey;
  if (!strong && !/^F\d+$/.test(key)) return null;
  parts.push(key);
  return parts.join("+");
}
