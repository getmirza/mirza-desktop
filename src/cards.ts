// The cards that need the Mirza service: what is left of the dictation subscription and
// the packages to buy. It draws what the Rust side reports (event "cards"); every
// sentence comes from there.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./cards.css";

interface Cards {
  subscription: string | null;
  plans: { sku: string; label: string }[];
  buying: boolean;
}

function element<T extends HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`missing element #${id}`);
  return found as T;
}

function button(className: string, text: string, onClick: () => void): HTMLButtonElement {
  const made = document.createElement("button");
  made.type = "button";
  made.className = className;
  made.textContent = text;
  made.addEventListener("click", onClick);
  return made;
}

function render(cards: Cards): void {
  const line = element("subscription-text");
  line.hidden = cards.subscription === null;
  line.textContent = cards.subscription ?? "";
  element("plans").replaceChildren(
    ...cards.plans.map((plan) => {
      const buy = button("secondary", plan.label, () => void invoke("buy_plan", { sku: plan.sku }));
      buy.disabled = cards.buying;
      return buy;
    }),
  );
  element("buying").hidden = !cards.buying;
}

export async function startCards(): Promise<void> {
  await listen<Cards>("cards", (event) => render(event.payload));
  render(await invoke<Cards>("cards_get"));
  // Coming back to the window: the hours may have changed (a purchase in the browser).
  window.addEventListener("focus", () => void invoke("cards_refresh"));
}
