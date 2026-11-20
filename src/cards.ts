// The cards that need the Mirza service: what is left of the dictation subscription and
// the packages to buy, and the settings of online dictation. It draws what the Rust side reports (event "cards"); every
// sentence comes from there.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./cards.css";

interface Cards {
  subscription: string | null;
  plans: { sku: string; label: string }[];
  buying: boolean;
  languages: Choice[];
  cleanup: Choice[];
}

interface Choice {
  code: string;
  title: string;
  chosen: boolean;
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

/** The choices of one setting side by side; the chosen one is marked. */
function drawChoices(id: string, choices: Choice[], command: string): void {
  element(id).replaceChildren(
    ...choices.map((choice) => {
      const made = button("", choice.title, () => void invoke(command, { code: choice.code }));
      made.setAttribute("aria-pressed", String(choice.chosen));
      return made;
    }),
  );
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
  drawChoices("languages", cards.languages, "set_language");
  drawChoices("cleanup", cards.cleanup, "set_cleanup");
}

export async function startCards(): Promise<void> {
  await listen<Cards>("cards", (event) => render(event.payload));
  render(await invoke<Cards>("cards_get"));
  // Coming back to the window: the hours may have changed (a purchase in the browser).
  window.addEventListener("focus", () => void invoke("cards_refresh"));
}
