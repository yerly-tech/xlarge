// Light or dark, as the person chooses (spec 007).
//
// Three settings: follow the computer, which is where everybody starts, or
// light, or dark. The choice is this browser's, like the language: a laboratory
// PC shared by a shift keeps what the room chose, and nothing about it is worth
// a round trip to the server.
//
// The class it sets on <html> is what every token in `index.css` answers to.
// `public/theme.js` sets the same class before the page is drawn, so a dark
// page never flashes light while this file is still on its way.

import { createSignal } from "solid-js";

export type Theme = "system" | "light" | "dark";

const KEY = "xlarge.theme";

/** The order the switch goes round in. */
const NEXT: Record<Theme, Theme> = { system: "light", light: "dark", dark: "system" };

function remembered(): Theme {
  try {
    const kept = window.localStorage.getItem(KEY);
    return kept === "light" || kept === "dark" ? kept : "system";
  } catch {
    return "system";
  }
}

const [theme, setThemeSignal] = createSignal<Theme>(remembered());
export { theme };

const computer = window.matchMedia("(prefers-color-scheme: dark)");

/** Put the class where the tokens look for it. */
function apply(chosen: Theme): void {
  const dark = chosen === "dark" || (chosen === "system" && computer.matches);
  document.documentElement.classList.toggle("dark", dark);
  const meta = document.querySelector<HTMLMetaElement>("meta[name=color-scheme]");
  if (meta) meta.setAttribute("content", chosen === "system" ? "light dark" : chosen);
}

// Following the computer means following it when it changes, too: a laptop
// that turns dark at sunset takes the product with it.
computer.addEventListener("change", () => apply(theme()));
apply(theme());

/** Choose, and remember the choice in this browser. */
export function setTheme(chosen: Theme): void {
  try {
    if (chosen === "system") window.localStorage.removeItem(KEY);
    else window.localStorage.setItem(KEY, chosen);
  } catch {
    // A browser that refuses storage still changes; it forgets at a reload.
  }
  setThemeSignal(chosen);
  apply(chosen);
}

/** The switch's one press: the next setting round. */
export function nextTheme(): void {
  setTheme(NEXT[theme()]);
}
