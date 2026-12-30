// What this client knows about the workspace it is showing.
//
// One call answers it: who is signed in, what the workspace is called, how it
// writes its dates and its money, what is in the menu, and what can be asked
// for by name. The menu is not in this file and never will be: it comes from
// the module manifests the server was built with, so a new module appears by
// existing.

import { createSignal } from "solid-js";
import { fromKurus, learnPlaces, placesAt, placesOf } from "./figures";
import { applyStars } from "./menu";
import { headers, token } from "./session";
// Formatting and words read the same language, or a screen says one thing and
// shows another.
import { language } from "./i18n";
import { toServer } from "./door";
import { learnReads, request } from "./request";

export type NavEntry = {
  screen: string;
  label: string;
  group: string;
  order: number;
  /** What it shows in the menu (spec 007): an icon the catalog names, and its
   *  group's colour. Both the server's: the menu is laid out there. */
  icon: string;
  accent: string;
  /** Open activities still assigned to this person. Absent when there are none. */
  badge?: number;
  /** The module's stage when it is still being finished (`beta`). Absent
   *  means stable; the manifest is the only place that says it. */
  stage?: string;
  /** The first screen of a module that names a stage: where its notice sits. */
  first?: boolean;
};

/** A screen that finishes a piece of work, found by what it does. */
export type PaletteEntry = {
  screen: string;
  label: string;
  does: string;
};

export type Workspace = {
  person: { name?: string | null; email: string; role: string };
  workspace: {
    key: string;
    name: string;
    timezone: string;
    baseCurrency: string;
    /** The attachment holding the workspace's logo, the one its reports
     *  carry, when it has one. */
    logo?: string | null;
  };
  languages: string[];
  /** How many decimal places an amount in a currency is written to, by code. A
   *  code that is not here has two. */
  currencyPlaces?: Record<string, number>;
  /** Every action this build only reads (spec 141): one of these may be sent
   *  again by itself when a busy server asks the client to wait. */
  reads?: string[];
  nav: NavEntry[];
  palette: PaletteEntry[];
  /** YerlyBot's bubble, when this server has it on (spec 036): whether a
   *  person may write to the team here. Nothing means no bubble. */
  helper?: { team: boolean } | null;
  /** How many times this person opened each screen (spec 153). One number
   *  per screen, from the shell answer the page already loads. */
  opened: { screen: string; count: number }[];
  /** Which menu this person sees first (spec 153). Missing means today's menu. */
  menuMode?: "simple" | "advanced";
  /** Surface ids the server curated for this kind, in order. Empty for a kind
   *  with no list. Already limited to screens this person may open. */
  suggested?: string[];
  /** Surface ids this person starred, newest last. Empty when they have none. */
  stars?: string[];
  /** A row exists, including an empty one. The browser copies its own stars
   *  only when this is false. */
  starsKept?: boolean;
  /** The kind's tour, at most five steps. Help can open them after they were
   *  shown (spec 153). */
  tour?: { step: string; screen?: string }[];
  /** Whether to show the tour on this person's own. False after they saw it,
   *  and for someone who already worked here when it shipped. */
  tourDue?: boolean;
  /** Companies this person may switch to (spec 189). Absent, or fewer than
   *  two, and the header hides the control. */
  companies?: { id: string; name: string }[];
  /** The company this session is working in. */
  currentCompany?: string | null;
};

const [workspace, setWorkspace] = createSignal<Workspace | null>(null);
export { workspace };

/** Ask the server to describe itself. Returns false when nobody is signed in. */
export async function describe(): Promise<boolean> {
  const session = token();
  const response = await request(toServer("/api/v1/action"), {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({ surfaceId: "", action: "shell.describe", context: { reads: true } }),
  });
  if (session !== token()) return false;
  if (!response.ok) {
    setWorkspace(null);
    return false;
  }
  const body = (await response.json()) as Workspace;
  if (session !== token()) return false;
  learnReads(body.reads ?? []);
  learnPlaces(body.currencyPlaces);
  applyStars(body);
  setWorkspace(body);
  return true;
}

export function forget(): void {
  setWorkspace(null);
}

/** The menu this person sees, from the shell answer already loaded. */
export function menuMode(): "simple" | "advanced" {
  return workspace()?.menuMode === "simple" ? "simple" : "advanced";
}

/**
 * Switch simple and advanced from the answer the page already has.
 *
 * The menu is not asked for again. The choice is sent on its own, and a
 * failure leaves the menu as they just set it: a reload asks the server then.
 */
export function rememberMode(mode: "simple" | "advanced"): void {
  const here = workspace();
  if (!here || menuMode() === mode) return;
  setWorkspace({ ...here, menuMode: mode });
  if (!token()) return;
  void request(toServer("/api/v1/action"), {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({ surfaceId: "", action: "shell.set_mode", context: { mode } }),
  }).catch(() => null);
}

/**
 * A moment, as the workspace writes it.
 *
 * Not as the browser would: a laboratory in Istanbul with a manager in Berlin
 * has one working day, and a report that says a different time to each of them
 * is a report they cannot discuss. The workspace's timezone wins, always.
 */
export function moment(value: unknown, withTime = true): string {
  if (typeof value !== "string" || value === "") return "";
  // A day is not an instant, and turning one into the other moves it.
  //
  // `<input type="date">` produces `2026-09-17`, and `new Date` reads that as
  // **UTC midnight**. Formatted in a timezone behind UTC that is the evening of
  // the sixteenth, so an expiry date entered in New York showed as the day
  // before it was typed. A date with no time in it has no timezone to be
  // converted into: it is shown as the day it says.
  const dayOnly = /^\d{4}-\d{2}-\d{2}$/.exec(value);
  if (dayOnly) {
    const [year, month, day] = value.split("-").map(Number) as [number, number, number];
    return formatter({
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
    }).format(new Date(year, month - 1, day));
  }
  const at = new Date(value);
  if (Number.isNaN(at.getTime())) return String(value);
  const here = workspace();
  const options: Intl.DateTimeFormatOptions = {
    timeZone: here?.workspace.timezone ?? "UTC",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  };
  if (withTime) {
    options.hour = "2-digit";
    options.minute = "2-digit";
  }
  return formatter(options).format(at);
}

/**
 * A day and a month, never a year.
 *
 * The first screen's birthdays name the day one falls on. The value is still
 * a calendar day (`YYYY-MM-DD`), the next time it falls, and drawing it as a
 * `date` would print that year's number. A day with no time is read as the
 * day it says, the same way `moment` reads one, so the twenty-ninth of
 * February stays that day in a year that has one.
 */
export function monthDay(value: unknown): string {
  if (typeof value !== "string" || value === "") return "";
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return String(value);
  // The same reading as `moment`: the parts of a day, not an amount.
  const [year, month, day] = value.split("-").map(Number) as [number, number, number];
  return formatter({ month: "2-digit", day: "2-digit" }).format(new Date(year, month - 1, day));
}

/**
 * A formatter for these options, or the same one in the browser's own zone.
 *
 * `Intl.DateTimeFormat` throws on a timezone it does not recognise, and the
 * timezone is the workspace's: a value this client reads and never chooses. A
 * throw here is not a wrong date, it is no page at all — nothing in this client
 * catches it, so one workspace saved with a misspelt zone turns every screen
 * with a date into a blank rectangle, and the person cannot even reach the
 * screen that would let them correct it. A time in the reader's own zone is
 * wrong by hours; a blank page is wrong by everything.
 */
function formatter(options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  try {
    return new Intl.DateTimeFormat(language(), options);
  } catch {
    return new Intl.DateTimeFormat(language(), { ...options, timeZone: undefined });
  }
}

/**
 * An amount, in the workspace's own currency.
 *
 * The number itself is formatted for the language being read, because that is
 * about the person, while the currency is the workspace's, because that is
 * about the business.
 *
 * This one does **not** name `FRACTION_CEILING`, and that is deliberate: the
 * fraction digits are the currency's, so an amount in lira shows two and an
 * amount in dinars shows three. The server says how many, because a browser's
 * own list is not always the one the amount was rounded by. A figure that
 * needs more precision than its currency has — a unit price at four decimals —
 * is a `decimal`, not a `money`, and the catalog has both for this reason.
 */
export function money(value: unknown, currency?: string): string {
  const amount = exactly(value);
  if (amount === null) return "";
  // A settled credit can arrive as -0.00. Keep every nonzero digit intact.
  const exact = /^-0+(\.0+)?$/.test(amount) ? "0" : amount;
  const here = workspace();
  const code = currency ?? here?.workspace.baseCurrency ?? "TRY";
  const places = placesOf(code);
  // The same throw as `formatter` above, for the same reason: the currency is
  // the workspace's or a column's, never this client's choice, and
  // `Intl.NumberFormat` throws on a code it does not know. The figure and its
  // code beside it are wrong by a symbol; a blank screen is wrong by
  // everything.
  try {
    return new Intl.NumberFormat(language(), {
      style: "currency",
      currency: code,
      minimumFractionDigits: places,
      maximumFractionDigits: places,
    }).format(exact as unknown as number);
  } catch {
    // The figure and the code beside it. `maximumFractionDigits` is named
    // because a formatter built without it rounds at three — see
    // `FRACTION_CEILING` — and an amount that has lost digits is worse than an
    // amount with no symbol.
    return `${new Intl.NumberFormat(language(), {
      maximumFractionDigits: FRACTION_CEILING,
    }).format(exact as unknown as number)} ${code}`;
  }
}

/** An amount kept in whole minor units, in its currency or the workspace's own:
 *  1250 is 12.50 lira, 1,250 yen and 1.250 dinars. */
export function minorUnits(value: unknown, currency?: string): string {
  const code = currency ?? workspace()?.workspace.baseCurrency ?? "TRY";
  return money(fromKurus(value, placesAt(code)), code);
}

/** How many places the workspace's own currency has. */
export function basePlaces(): number {
  return placesAt(workspace()?.workspace.baseCurrency ?? "TRY");
}

/**
 * How many fraction digits this runtime will print.
 *
 * `maximumFractionDigits` defaults to **3**, so a formatter built without it
 * rounds — 0.000001 prints as 0 and 1.23456789 prints as 1,235. That default
 * is the reason this constant exists; taking a decimal string is not enough on
 * its own.
 *
 * The ceiling went from 20 to 100 in the same revision of `Intl` that made
 * `format` take a string, so a runtime with one should have the other.
 * "Should" is not "does", so it is measured here rather than assumed: an older
 * runtime throws and gets 20, which is still every digit of anything this
 * product stores.
 */
const FRACTION_CEILING = ((): number => {
  for (const digits of [100, 20]) {
    try {
      new Intl.NumberFormat("en", { maximumFractionDigits: digits });
      return digits;
    } catch {
      // An older runtime refuses the higher ceiling. Try the lower one.
    }
  }
  return 3; // Unreachable: 20 has been legal since the first version.
})();

/** A plain number, grouped the way the language being read groups them. */
export function count(value: unknown): string {
  const exact = exactly(value);
  if (exact === null) return "";
  // `Intl.NumberFormat` has taken a decimal string since ES2023 and keeps every
  // digit of it; TypeScript's own lib still types the parameter as a number, so
  // the cast is about the types being behind and not about the value. Turning
  // the string into a number here is the one thing this function exists to
  // avoid.
  //
  // The ceiling is named because the default is three. A unit factor of
  // 0.000001 is legal — the schema asserts only that a factor is above zero —
  // and it printed as `0`, which is the one value that unit's own comment says
  // would make every quantity it converts come out zero.
  //
  // And the places it came with are kept (spec 010): a result entered as
  // `7.20` is sent as `7.20`, and how many places a result is reported to is
  // part of the result. `Intl` would drop the zero; the floor says not to.
  const places = Math.min(exact.split(".")[1]?.length ?? 0, FRACTION_CEILING);
  return new Intl.NumberFormat(language(), {
    minimumFractionDigits: places,
    maximumFractionDigits: FRACTION_CEILING,
  }).format(exact as unknown as number);
}

/** A decimal, grouped for the language being read. */
export function decimal(value: unknown): string {
  return count(value);
}

/**
 * A number as it arrived, without a float in the middle.
 *
 * An amount crosses the wire as a string, because a float cannot hold 0.1
 * (`docs/module-contract.md` rule 13). This is where that nearly stopped being
 * true: `Number(value)` on the way to the screen is a float, one layer further
 * out than anybody was looking, and it rounds a long decimal and loses digits
 * past 2^53 on a money amount. `Intl.NumberFormat` takes the string itself, so
 * the whole part survives however long it is.
 *
 * That is half of it, and this comment used to claim it was all of it. The
 * fraction is rounded by `Intl`'s own default of three digits whatever the
 * input was, which is why every caller that shows a plain number names
 * `FRACTION_CEILING`.
 *
 * Returns null for anything that is not a number, so a caller shows nothing
 * rather than showing `NaN`.
 */
function exactly(value: unknown): string | null {
  const text = typeof value === "string" ? value.trim() : String(value ?? "");
  // A decimal string and nothing else: no exponent, no thousands separator, no
  // stray sign. What the product sends is what this expects.
  return /^-?\d+(\.\d+)?$/.test(text) ? text : null;
}
