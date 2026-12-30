// Opening one help article in the bubble, from a field's mark (spec 153).
//
// The bubble owns the reading. A mark only asks, so neither side imports the
// other.

import { createSignal } from "solid-js";

const [pending, setPending] = createSignal<string | null>(null);
const [asked, setAsked] = createSignal(0);

/** Ask the bubble to open this article. The id is the one the surface named. */
export function openArticle(id: string): void {
  setPending(id);
  setAsked((n) => n + 1);
}

export function clearArticle(): void {
  setPending(null);
}

/** The article a mark asked for, and a count so asking again is a new ask. */
export function articleAsk(): { id: string | null; asked: number } {
  return { id: pending(), asked: asked() };
}
