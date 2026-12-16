// How close together a screen is drawn (spec 213, 1C).
//
// Two settings: comfortable, which is where everybody starts, and compact,
// which fits more rows on a laptop. The choice is this browser's, like the
// theme (spec 007): nothing about it is worth a round trip to the server.
//
// The class it sets on <html> is what the row and control heights answer to
// (`index.css`, applied by `styles/density.css`). Narrow screens and touch
// devices always keep comfortable targets.
// `public/theme.js` sets the same class before the page is drawn, so a
// compact page never flashes comfortable.

import { createSignal } from "solid-js";
import "./styles/density.css";

export type Density = "comfortable" | "compact";

const KEY = "xlarge.density";
const CLASS = "compact";

function remembered(): Density {
  try {
    return window.localStorage.getItem(KEY) === "compact" ? "compact" : "comfortable";
  } catch {
    return "comfortable";
  }
}

const [density, setDensitySignal] = createSignal<Density>(remembered());
export { density };

function apply(chosen: Density): void {
  document.documentElement.classList.toggle(CLASS, chosen === "compact");
}

apply(density());

/** Choose, and remember the choice in this browser. */
export function setDensity(chosen: Density): void {
  try {
    if (chosen === "comfortable") window.localStorage.removeItem(KEY);
    else window.localStorage.setItem(KEY, chosen);
  } catch {
    // A browser that refuses storage still changes; it forgets at a reload.
  }
  setDensitySignal(chosen);
  apply(chosen);
}
