// The «حالت دیکته» card: online or offline, the spoken language, and the levels to
// download. It draws what the Rust side reports (event "offline"); every sentence and
// every decision comes from there.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface Row {
  id: string;
  label: string;
  state: "active" | "downloaded" | "downloading" | "partial" | "too_heavy" | "missing";
  tag: string;
  detail: string;
  percent: number | null;
  error: string | null;
  canUse: boolean;
  canDownload: boolean;
  downloadLabel: string;
  canStop: boolean;
  canDelete: boolean;
}

interface Card {
  preferOffline: boolean;
  ready: boolean;
  languages: { code: string; name: string; selected: boolean }[];
  rows: Row[];
  status: string;
  notice: string | null;
  canDeleteAll: boolean;
}

function make<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const made = document.createElement(tag);
  made.className = className;
  if (text !== undefined) made.textContent = text;
  return made;
}

function button(className: string, text: string, onClick: () => void): HTMLButtonElement {
  const made = make("button", className, text);
  made.type = "button";
  made.addEventListener("click", (event) => {
    // A button inside a row must not also "use" the row.
    event.stopPropagation();
    onClick();
  });
  return made;
}

/** Two or more choices side by side; the chosen one is marked. */
function segmented(label: string, choices: { text: string; chosen: boolean; choose: () => void }[]): HTMLElement {
  const group = make("div", "segmented");
  group.setAttribute("role", "group");
  group.setAttribute("aria-label", label);
  for (const choice of choices) {
    const made = button("segment", choice.text, () => {
      if (!choice.chosen) choice.choose();
    });
    made.setAttribute("aria-pressed", String(choice.chosen));
    group.append(made);
  }
  return group;
}

function levelRow(row: Row): HTMLElement {
  const item = make("li", "level");
  item.dataset.state = row.state;
  if (row.canUse) {
    // The whole row turns the level on, as a radio button would.
    item.classList.add("usable");
    item.tabIndex = 0;
    item.setAttribute("role", "button");
    item.setAttribute("aria-label", `فعال کردن کیفیت ${row.label}`);
    const use = () => void invoke("offline_use", { id: row.id });
    item.addEventListener("click", use);
    item.addEventListener("keydown", (event) => {
      if (event.target === item && (event.key === "Enter" || event.key === " ")) {
        event.preventDefault();
        use();
      }
    });
  }

  item.append(make("span", "mark"));

  const middle = make("div", "level-text");
  const title = make("div", "level-title");
  title.append(make("strong", "", row.label), make("span", "tag", row.tag));
  middle.append(title, make("p", "muted small", row.detail));
  if (row.state === "downloading") {
    const bar = make("progress", "bar");
    bar.max = 100;
    if (row.percent !== null) bar.value = row.percent;
    bar.setAttribute("aria-label", `دانلود کیفیت ${row.label}`);
    middle.append(bar);
  }
  if (row.error) middle.append(make("p", "level-error small", row.error));
  item.append(middle);

  const actions = make("div", "level-actions");
  if (row.canStop) actions.append(button("secondary", "توقف", () => void invoke("offline_stop")));
  if (row.canDownload) {
    actions.append(button("secondary", row.downloadLabel, () => void invoke("offline_download", { id: row.id })));
  }
  if (row.canDelete) actions.append(button("plain", "حذف", () => void invoke("offline_delete", { id: row.id })));
  item.append(actions);
  return item;
}

function render(root: HTMLElement, card: Card): void {
  const head = make("div", "row");
  head.append(
    make("h2", "", "حالت دیکته"),
    segmented("حالت دیکته", [
      { text: "آنلاین", chosen: !card.preferOffline, choose: () => void invoke("offline_set_mode", { offline: false }) },
      { text: "آفلاین", chosen: card.preferOffline, choose: () => void invoke("offline_set_mode", { offline: true }) },
    ]),
  );
  const parts: HTMLElement[] = [head];
  if (card.status) parts.push(make("p", "muted small", card.status));

  if (card.preferOffline) {
    parts.push(make("h3", "", "زبانی که صحبت می‌کنید"));
    const languages = segmented(
      "زبانی که صحبت می‌کنید",
      card.languages.map((language) => ({
        text: language.name,
        chosen: language.selected,
        choose: () => void invoke("offline_set_language", { language: language.code }),
      })),
    );
    languages.classList.add("wide");
    parts.push(languages);
    if (card.notice) parts.push(make("p", "banner warn", card.notice));
    parts.push(make("h3", "", "کیفیت"));
    const list = make("ul", "levels");
    list.append(...card.rows.map(levelRow));
    parts.push(list);
    if (card.canDeleteAll) {
      parts.push(button("plain delete-all", "حذف همهٔ فایل‌های آفلاین", () => void invoke("offline_delete_all")));
    }
  }
  root.replaceChildren(...parts);
}

export async function startOffline(): Promise<void> {
  const root = document.getElementById("offline");
  if (!root) return;
  await listen<Card>("offline", (event) => render(root, event.payload));
  render(root, await invoke<Card>("offline_get"));
  root.hidden = false;
}
