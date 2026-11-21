import { expect, test } from "bun:test";
import { isModifierOnly, shortcutFromKeyPress, type KeyPress } from "./shortcut";

function press(code: string, modifiers: Partial<KeyPress> = {}): KeyPress {
  return { code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...modifiers };
}

test("the default shortcut is written as the app registers it", () => {
  expect(shortcutFromKeyPress(press("Space", { ctrlKey: true, altKey: true }))).toBe("Ctrl+Alt+Space");
});

test("letters and digits lose their Key and Digit prefix", () => {
  expect(shortcutFromKeyPress(press("KeyD", { ctrlKey: true, shiftKey: true }))).toBe("Ctrl+Shift+D");
  expect(shortcutFromKeyPress(press("Digit1", { metaKey: true }))).toBe("Super+1");
});

test("a key without Ctrl, Alt or the system key is not a shortcut", () => {
  expect(shortcutFromKeyPress(press("KeyD"))).toBeNull();
  expect(shortcutFromKeyPress(press("KeyD", { shiftKey: true }))).toBeNull();
});

test("a function key may stand alone", () => {
  expect(shortcutFromKeyPress(press("F9"))).toBe("F9");
  expect(shortcutFromKeyPress(press("F9", { shiftKey: true }))).toBe("Shift+F9");
});

test("a modifier alone is not a shortcut yet", () => {
  expect(isModifierOnly(press("ControlLeft", { ctrlKey: true }))).toBe(true);
  expect(shortcutFromKeyPress(press("AltRight", { altKey: true }))).toBeNull();
});

test("keys the app does not know are refused", () => {
  expect(shortcutFromKeyPress(press("AudioVolumeUp", { ctrlKey: true }))).toBeNull();
});
