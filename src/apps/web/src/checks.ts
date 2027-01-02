// What a field says about itself before it is sent: `checks` on a `Field`.
//
// The server is the authority and refuses whatever this lets through, with the
// same {code, field} this produces. What this adds is the answer without a
// round trip, on the box that is wrong, in the reader's language — the
// browser's own `required` bubble is in the browser's language and says
// nothing a dictionary controls, which is why the forms carry `novalidate`.
//
// Until 2026-09-19 `checks` was written on twenty-one fields and
// read by nothing. The list below is the catalog's (`xlarge_catalog::check`),
// and `src/catalog/tests/the_client_speaks_the_catalogs_words.rs` keeps the two
// the same; the `Record` makes TypeScript refuse a check with no rule.

import { readTyped, type FigureInput } from "./figures";
import { language } from "./i18n";
import { atPath, CHECKS, type AppError, type Component } from "./protocol";

/** A box's default: what it says, or — written as a path, `/_period/from` —
 *  what the screen holds there (spec 038), so a box can start at the period
 *  the screen was read for. */
export function defaultOf(props: Record<string, unknown>, model?: unknown, draft?: Record<string, unknown>): unknown {
  const given = props.default;
  if (given && typeof given === "object" && "saved" in given) return atPath(model, String(given.saved));
  // The day the server used. It chooses the next one too, when it is asked.
  if (given && typeof given === "object" && "yearStartOf" in given && "path" in given) return atPath(model, String(given.path));
  if (given && typeof given === "object" && "monthOf" in given) {
    const day = draft?.[String(given.monthOf)];
    return typeof day === "string" ? day.slice(0, 7) : undefined;
  }
  return typeof given === "string" && given.startsWith("/") ? atPath(model, given) ?? undefined : given;
}

type Check = (typeof CHECKS)[number];

/** Nothing typed. The meaning HTML's own `required` has: spaces are
 *  something. Whether spaces make a name is the schema's rule — it trims, and
 *  its refusal lands on the same box (`partners.spec.ts` watches that). */
function blank(value: unknown): boolean {
  return value === undefined || value === null || String(value) === "";
}

/** Each check, as a refusal code or nothing. A check that is not `required`
 *  has nothing to say about an empty box: an optional address left empty is
 *  not a bad address. */
const RULES: Record<Check, (value: unknown) => string | undefined> = {
  // A required checkbox that was ticked and then cleared is `false`. That is
  // empty: the box is not agreed. `String(false)` is `"false"`, which would
  // otherwise count as filled.
  required: (value) => (value === false || blank(value) ? "field.required" : undefined),
  // Something, an @, something, and no spaces: what HTML's own `email` input
  // accepts, which takes `dev@localhost`. A rule that wanted a dot after the @
  // refused the development account at the door, and every test with it.
  email: (value) =>
    blank(value) || /^[^\s@]+@[^\s@]+$/.test(String(value).trim()) ? undefined : "field.not_an_email",
};

// turkish-on-purpose: the word the dropdown was showing is what was lost.
/**
 * Where a box keeps what the person set.
 *
 * A flag is keyed by the component. The draft is the screen's, and the pay
 * screen asks the same three questions on a month, a quarter and a year: keyed
 * by the field name, ticking one period ticked the other two and turned
 * their buttons on. The action still receives the field's own name. Every
 * other box is keyed by that name, which is what the action reads.
 */
export function draftKey(field: Component): string {
  const props = field.properties ?? {};
  if (props.input === "flag") return field.id;
  return String(props.field ?? "");
}

/** Under which a draft keeps the languages its boxes were typed in. A symbol:
 *  a copy of the draft carries it, and nothing that lists or sends the draft
 *  sees it. */
const TYPED_IN = Symbol("the languages typed in");

type Draft = Record<string, unknown> & { [TYPED_IN]?: Record<string, readonly string[]> };

/**
 * The draft with something typed into one of its boxes, and the language it
 * was typed in. A German "1.234,5" stays that number even if the page
 * is in English by the time it is sent. A value from the server enters
 * the draft without a language and keeps its original meaning.
 */
export function typedInto(draft: Record<string, unknown>, key: string, value: unknown): Record<string, unknown> {
  const before = (draft as Draft)[TYPED_IN] ?? {};
  const now = language();
  // An emptied box starts again; one typed on in after the language changed
  // was typed in both.
  const goesOn = typeof value === "string" && value !== "" && !blank(draft[key]);
  const languages = goesOn ? [...new Set([...(before[key] ?? []), now])] : [now];
  const next: Draft = { ...draft, [key]: value };
  next[TYPED_IN] = { ...before, [key]: languages };
  return next;
}

/** The number typed in a box, or nothing when nobody typed there: a stored
 *  value and a default are numbers already, and are never asked about. */
export function figureIn(draft: Record<string, unknown>, key: string, input: FigureInput): string | AppError | undefined {
  const languages = (draft as Draft)[TYPED_IN]?.[key];
  const text = draft[key];
  if (!languages || typeof text !== "string") return undefined;
  const figure = readTyped(text, languages, language(), input);
  if (input === "number" && typeof figure !== "string") {
    return figure
      ? { code: "field.ambiguous_integer", params: { grouped: figure.grouped } }
      : { code: "field.invalid_integer" };
  }
  if (figure === null) return { code: "field.invalid_number" };
  return typeof figure === "string" ? figure : { code: "field.ambiguous_number", params: figure };
}

/** Whether the server chooses this start until somebody types one. */
export function startsItself(field: Component): boolean {
  const given = field.properties?.default;
  return !!given && typeof given === "object" && "yearStartOf" in given;
}

/**
 * The draft as it is sent: what was typed, and for every box the person left
 * alone, the `default` that box is showing.
 *
 * A control draws `draft[draftKey] ?? default` and only writes to the draft
 * when somebody changes it, so an untouched dropdown showing "Diğer" sent
 * nothing at all — and `refusals` below reads the same default, so the
 * client's own `required` counted it as typed. The server then refused
 * `action.bad_input` on a box that was visibly filled in, which is the client
 * telling a person the answer they can see is missing. A default is where the
 * choice starts, not a picture of one.
 */
export function withDefaults(
  fields: Component[],
  draft: Record<string, unknown>,
  model?: unknown,
): Record<string, unknown> {
  // Only this form's own boxes: the draft is the screen's, and a second form
  // on it — recording a meter reading beside striking the last one out
  // (spec 034) — left its box in what the first one sent, which a server
  // that refuses a key it does not know rightly refused.
  const sent: Record<string, unknown> = {};
  for (const field of fields) {
    const props = field.properties ?? {};
    const name = String(props.field);
    // Leave an untouched derived month to the server. Typing that same
    // month explicitly pins it even if the purchase date later changes.
    const fallback = props.default;
    if (fallback && typeof fallback === "object" && "saved" in fallback && "company" in fallback) {
      sent.company = atPath(model, String(fallback.company));
      const edit = draft[draftKey(field)];
      if (edit === undefined || edit === defaultOf(props, model)) continue;
    }
    if (fallback && typeof fallback === "object" && "monthOf" in fallback && draft[draftKey(field)] === undefined) continue;
    // A start nobody typed is the server's to choose: the one in the box
    // belongs to the last day asked before.
    if (startsItself(field) && blank(draft[draftKey(field)])) continue;
    const value = draft[draftKey(field)] ?? defaultOf(props, model, draft);
    if (value !== undefined) sent[name] = value;
    const figure = fieldFigure(field, draft);
    if (typeof figure === "string") sent[name] = figure === "" ? null : figure;
  }
  return sent;
}

/** Only these three kinds of field read the text as a number. */
export function fieldFigure(field: Component, draft: Record<string, unknown>): string | AppError | undefined {
  const input = field.properties?.input;
  if (input === "decimal" || input === "money" || input === "number") return figureIn(draft, draftKey(field), input);
  return undefined;
}

/** The fields among these components that refuse what is in the draft, by
 *  field name, the first refusal of each. */
export function refusals(
  fields: Component[],
  draft: Record<string, unknown>,
  model?: unknown,
): Record<string, AppError> {
  const refused: Record<string, AppError> = {};
  for (const field of fields) {
    const props = field.properties ?? {};
    const name = String(props.field);
    const value = draft[draftKey(field)] ?? defaultOf(props, model, draft);
    const figure = fieldFigure(field, draft);
    if (typeof figure === "object") {
      refused[name] = { ...figure, field: name };
      continue;
    }
    for (const check of (props.checks as Check[] | undefined) ?? []) {
      const code = RULES[check]?.(value);
      if (code) {
        refused[name] = { code, field: name };
        break;
      }
    }
  }
  return refused;
}
