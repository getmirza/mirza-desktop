// The cards that need the Mirza service: what is left of the dictation subscription.
// It draws what the Rust side reports (event "cards"); every sentence comes from there.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface Cards {
  subscription: string | null;
}

function element<T extends HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`missing element #${id}`);
  return found as T;
}

function render(cards: Cards): void {
  element("subscription-card").hidden = cards.subscription === null;
  element("subscription-text").textContent = cards.subscription ?? "";
}

export async function startCards(): Promise<void> {
  await listen<Cards>("cards", (event) => render(event.payload));
  render(await invoke<Cards>("cards_get"));
  // Coming back to the window: the hours may have changed (a purchase in the browser).
  window.addEventListener("focus", () => void invoke("cards_refresh"));
}
