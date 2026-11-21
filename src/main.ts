// The window: shows what the Rust side reports (event "state") and sends the
// user's clicks to it. All logic lives in Rust; this file only draws.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { startCards } from "./cards";
import { isModifierOnly, shortcutFromKeyPress } from "./shortcut";
import { startOffline } from "./offline";

interface Notice {
  kind: "error" | "info";
  text: string;
}

interface AppState {
  signedIn: boolean;
  account: string | null;
  signIn: { userCode: string; verificationUri: string } | null;
  signInStarting: boolean;
  phase: "idle" | "recording" | "finishing";
  liveText: string;
  notice: Notice | null;
  shortcut: string;
  shortcutError: string | null;
  copyOnlyReason: string | null;
  needsAccessibility: boolean;
  platform: string;
  version: string;
}

function element<T extends HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`missing element #${id}`);
  return found as T;
}

const views = {
  signedOut: element("view-signed-out"),
  waiting: element("view-waiting"),
  main: element("view-main"),
};
const notice = element("notice");
const noticeText = element("notice-text");
const signInButton = element<HTMLButtonElement>("sign-in");
const toggle = element<HTMLButtonElement>("toggle");
const toggleLabel = element("toggle-label");
const status = element("status");
const liveText = element("live-text");
const shortcut = element("shortcut");
const shortcutHint = element("shortcut-hint");
const shortcutMessage = element("shortcut-message");
const changeShortcut = element<HTMLButtonElement>("change-shortcut");

const STATUS: Record<AppState["phase"], string> = {
  idle: "آماده",
  recording: "در حال شنیدن… برای پایان دوباره بزنید.",
  finishing: "در حال نوشتن…",
};
const TOGGLE_LABEL: Record<AppState["phase"], string> = {
  idle: "شروع دیکته",
  recording: "پایان دیکته",
  finishing: "کمی صبر کنید",
};

/** True while the window waits for the keys of a new shortcut. */
let capturing = false;
/** A message about the last shortcut change; shown until the next one. */
let shortcutNote: Notice | null = null;
let current: AppState | null = null;

function render(state: AppState): void {
  current = state;
  const waiting = state.signIn !== null;
  views.signedOut.hidden = state.signedIn || waiting;
  views.waiting.hidden = state.signedIn || !waiting;
  views.main.hidden = !state.signedIn;

  notice.hidden = state.notice === null;
  notice.dataset.kind = state.notice?.kind ?? "";
  noticeText.textContent = state.notice?.text ?? "";

  signInButton.disabled = state.signInStarting;
  signInButton.textContent = state.signInStarting ? "در حال آماده کردن ورود…" : "ورود با حساب میرزا";
  element("user-code").textContent = state.signIn?.userCode ?? "";
  element("verification-uri").textContent = state.signIn?.verificationUri ?? "";

  toggle.dataset.phase = state.phase;
  toggle.disabled = state.phase === "finishing";
  toggle.setAttribute("aria-pressed", String(state.phase === "recording"));
  toggleLabel.textContent = TOGGLE_LABEL[state.phase];
  status.textContent = STATUS[state.phase];
  liveText.textContent = state.liveText || "هنوز چیزی نگفته‌اید.";
  liveText.classList.toggle("empty", state.liveText === "");

  element("copy-only").hidden = state.copyOnlyReason !== "wayland";
  element("accessibility").hidden = !state.needsAccessibility;

  shortcutHint.textContent = state.shortcut;
  shortcut.textContent = capturing ? "کلیدهای تازه را بزنید…" : state.shortcut;
  shortcut.dir = capturing ? "rtl" : "ltr";
  changeShortcut.textContent = capturing ? "انصراف" : "تغییر";
  const note: Notice | null = shortcutNote ?? (state.shortcutError ? { kind: "error", text: state.shortcutError } : null);
  shortcutMessage.hidden = note === null;
  shortcutMessage.dataset.kind = note?.kind ?? "";
  shortcutMessage.textContent = note?.text ?? "";

  element("account").textContent = state.account ?? "";
  element("version").textContent = `v${state.version}`;
}

function rerender(): void {
  if (current) render(current);
}

async function saveShortcut(value: string): Promise<void> {
  try {
    await invoke("set_shortcut", { shortcut: value });
    shortcutNote = { kind: "info", text: "میان‌بر عوض شد." };
  } catch (error) {
    shortcutNote = { kind: "error", text: String(error) };
  }
  rerender();
}

window.addEventListener("keydown", (event) => {
  if (!capturing) return;
  event.preventDefault();
  if (event.code === "Escape") {
    capturing = false;
    rerender();
    return;
  }
  if (isModifierOnly(event)) return;
  const value = shortcutFromKeyPress(event);
  if (!value) {
    shortcutNote = { kind: "error", text: "میان‌بر باید Ctrl یا Alt داشته باشد، یا یکی از کلیدهای F باشد." };
    rerender();
    return;
  }
  capturing = false;
  void saveShortcut(value);
});

changeShortcut.addEventListener("click", () => {
  capturing = !capturing;
  shortcutNote = null;
  changeShortcut.blur();
  rerender();
});

signInButton.addEventListener("click", () => void invoke("sign_in_start"));
element("open-page").addEventListener("click", () => void invoke("sign_in_open_page"));
element("cancel-sign-in").addEventListener("click", () => void invoke("sign_in_cancel"));
element("sign-out").addEventListener("click", () => void invoke("sign_out"));
element("notice-close").addEventListener("click", () => void invoke("dismiss_notice"));
element("open-accessibility").addEventListener("click", () => void invoke("open_accessibility_settings"));
toggle.addEventListener("click", () => void invoke("toggle_dictation"));

async function start(): Promise<void> {
  await listen<AppState>("state", (event) => render(event.payload));
  render(await invoke<AppState>("get_state"));
}

void startCards();
void start();
void startOffline();
