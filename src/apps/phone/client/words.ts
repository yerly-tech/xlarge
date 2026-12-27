import { localeSettings } from "nsh";
import de from "./i18n/de.json";
import en from "./i18n/en.json";
import tr from "./i18n/tr.json";

/** The app's own words. Everything on a server's screen is the server's. */
export type Word = keyof typeof en;

const own: Readonly<Record<string, Readonly<Record<Word, string>>>> = { tr, en, de };

/** The first of the person's languages this app has; English when none is. */
export function language(): string {
  for (const tag of localeSettings().languages) {
    const short = tag.split("-")[0]?.toLowerCase() ?? "";
    if (short in own) return short;
  }
  return "en";
}

export const say = (word: Word): string => (own[language()] ?? en)[word];

/** One of its words with a number in it. */
export const sayOf = (word: Word, n: number): string => say(word).replace("{n}", String(n));

export type Dictionary = Readonly<Record<string, string>>;

/** A code of the server in its words. A code with no word shows as it is, and
 *  a parameter that names a word is read as that word. */
export function tell(
  dictionary: Dictionary,
  code: string,
  params: Readonly<Record<string, string>> = {},
): string {
  // Its own words only: a code may be called as something every object has.
  const word = (each: string): string =>
    Object.hasOwn(dictionary, each) ? (dictionary[each] ?? each) : each;
  return word(code).replace(/\{(\w+)\}/g, (_whole, name: string) =>
    Object.hasOwn(params, name) ? word(params[name] ?? "…") : "…",
  );
}
