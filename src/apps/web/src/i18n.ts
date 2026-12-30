// Codes in, text out.
//
// The server sends `partners.field.code`, never "Kod". That is what lets an
// English source-available core carry a Turkish product, and it is the same decision
// that fixes the error contract (ADR 0007). Dictionaries are shipped by modules
// and merged here.

import { createSignal } from "solid-js";
import { registered } from "./languages";
import { toServer } from "./door";

export type Dictionary = Record<string, string>;

const KEY = "xlarge.language";
/** The other side of the pair, kept next to the choice (spec 152). */
const OTHER = "xlarge.language.other";

/** What the device is set to. `navigator.languages`, then `navigator.language`,
 *  and the first tag the registry has: the full tag first (`de-CH`), then
 *  shorter ones (`de`) before the next device language. English when this
 *  product does not speak the device (spec 152). A phone set to English opens
 *  in English, as a product's own front page does (Yerly, 2026-10-10). */
function device(): string {
  const asked = typeof navigator === "undefined" ? [] : [...(navigator.languages ?? []), navigator.language];
  for (const tag of asked) {
    let candidate = tag;
    while (candidate) {
      const match = registered(candidate);
      if (match) return match.tag;
      const dash = candidate.lastIndexOf("-");
      if (dash < 0) break;
      candidate = candidate.slice(0, dash);
    }
  }
  return "en";
}

/** The pair's other side on a first visit: English, or Turkish when the
 *  device was already English, the product's other home language. */
function fallbackOther(current: string): string {
  return current === "en" ? "tr" : "en";
}

/** The language being read, and the one a tap switches to. A language already
 *  in this browser is kept, so a reload does not ask again. */
function readPair(): { current: string; other: string } {
  let current: string | null = null;
  let other: string | null = null;
  try {
    current = registered(window.localStorage.getItem(KEY))?.tag ?? null;
    other = registered(window.localStorage.getItem(OTHER))?.tag ?? null;
  } catch {
    // No storage: the device decides, and a reload asks the device again.
  }
  const chosen = current ?? device();
  const beside = other && other !== chosen ? other : fallbackOther(chosen);
  try {
    window.localStorage.setItem(KEY, chosen);
    window.localStorage.setItem(OTHER, beside);
  } catch {
    // A browser that refuses storage still speaks; it forgets at a reload.
  }
  return { current: chosen, other: beside };
}

const pair = readPair();
const [dictionary, setDictionary] = createSignal<Dictionary>({});
const [language, setLanguageSignal] = createSignal(pair.current);
const [other, setOtherSignal] = createSignal(pair.other);

function remember(current: string, beside: string): void {
  try {
    window.localStorage.setItem(KEY, current);
    window.localStorage.setItem(OTHER, beside);
  } catch {
    // A browser that refuses storage still changes language; it just forgets.
  }
  setOtherSignal(beside);
  setLanguageSignal(current);
}

/** Change the language, and remember it. The button's other side becomes the
 *  language that was being read, so the pair is this one and the one before.
 *  The dictionary is fetched again by whoever calls this: the words and the
 *  formatting have to change together. */
function setLanguage(next: string): void {
  const chosen = registered(next)?.tag;
  if (!chosen || chosen === language()) return;
  remember(chosen, language());
}

export function loadDictionary(next: Dictionary): void {
  setDictionary((before) => ({ ...before, ...next }));
}

/// The screen whose words stand for the shell before a screen is opened: the
/// platform's first screen, which every build has. Its answer carries the
/// shell's words, so the home screen after signing in asks for nothing more.
const SHELL = "shell.dashboard";

/// The screens already read in the current language, and the requests still
/// on their way. A screen someone returns to is not downloaded again (spec
/// 170); a language change forgets both, because the words are different.
let readFor = "";
let languageTurn = 0;
let loadedTurn = 0;
const read = new Set<string>();
const reading = new Map<string, Promise<void>>();

function bare(screen: string): string {
  return screen.startsWith("screen:") ? screen.slice("screen:".length) : screen;
}

/// The words of one screen: the shell's, its module's, and the menu's. Asked
/// for the screen about to be drawn and never for one that is not opened. A
/// name the server does not serve answers the whole dictionary instead, which
/// is how a product with screens of its own keeps every label.
export async function loadScreenWords(
  screen?: string,
  asked_language?: string,
  whole = false,
): Promise<void> {
  const chosen = asked_language ?? language();
  const forgot = readFor !== chosen;
  if (forgot) {
    languageTurn++;
    readFor = chosen;
    read.clear();
    reading.clear();
  }
  const turn = languageTurn;
  const asked = screen ? bare(screen) : SHELL;
  const key = whole ? "*" : asked;
  if (read.has("*") || read.has(key)) return;
  const already = reading.get(key);
  if (already) return already;
  const load = (async () => {
    const screen = whole ? "" : `?screen=${encodeURIComponent(asked)}`;
    const response = await fetch(toServer(`/api/v1/i18n/${chosen}${screen}`));
    if (!response.ok) throw new Error(`the dictionary answered ${response.status}`);
    // The screens this answer already carries, so opening the next one of the
    // same module — or the door after the shell — asks for nothing. `*` is the
    // whole dictionary, which covers every screen (spec 170).
    const covers = whole ? "*" : response.headers.get("x-xl-screens");
    const next = (await response.json()) as Dictionary;
    if (turn !== languageTurn) return;
    // The previous language's words are not this one's: a module not read
    // yet must show its code, not a Turkish word to an English reader. After
    // the answer, so the write is not made inside the component that asked.
    if (loadedTurn !== turn) {
      loadedTurn = turn;
      setDictionary({});
    }
    loadDictionary(next);
    if (covers?.trim() === "*") read.add("*");
    for (const name of (covers ?? asked).split(",")) {
      const known = name.trim();
      if (known) read.add(known);
    }
    read.add(key);
  })();
  reading.set(key, load);
  try {
    await load;
  } finally {
    if (reading.get(key) === load) reading.delete(key);
  }
}

/// The whole dictionary, for the one door action that draws a screen before
/// the client can name it: a customer's link, whose refusal is the portal
/// module's words. A screen open still asks only for its screen (spec 170).
export async function loadWholeWords(asked_language?: string): Promise<void> {
  return loadScreenWords(undefined, asked_language, true);
}

export { language, other, setLanguage };

// turkish-on-purpose: the dotted and the dotless I are the two letters this
// fold exists to make one, matching the database's fn::fold_key.
export function foldKey(text: string): string {
  return text.replaceAll("İ", "I").replaceAll("ı", "i").toLowerCase();
}

/** Refusals can come from a different module than the open screen.
 * Keep the localized shell sentence until the reactive dictionary fills in. */
export function refusalText(code: string, params?: Record<string, string>): string {
  if (dictionary()[code]) return t(code, params);
  const module = code.split(".")[0];
  if (module && !read.has("*")) {
    void loadScreenWords(`module:${module}`).catch(() => {});
  }
  return t("shell.failed");
}

export function t(code: string, params?: Record<string, string>): string {
  const template = dictionary()[code];
  if (template === undefined) {
    // A missing code is visible rather than silently blank, so it gets fixed.
    return code;
  }
  // A parameter that names a word of the dictionary is shown as that word: a
  // refusal can say which role decides — `identity.role.manager` — and each
  // language reads its own word for it rather than the key. One that was not
  // given is an ellipsis, never the braces: an import's problems keep the
  // refusal's code and not the file's cells, and a person was shown
  // "Sample {sample} is not on the bench" (the phase-3 audit).
  return template.replace(/\{(\w+)\}/g, (_whole, key: string) => {
    const given = params?.[key];
    if (given === undefined) return "…";
    return dictionary()[given] ?? given;
  });
}
