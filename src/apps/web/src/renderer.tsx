// The A2UI renderer: catalog v1, fourteen components.
//
// This file is the entire drawing layer. It knows Card, Text, Table, Form,
// Field, Button, Toast, Detail, Metric, Wizard, Confirm, Refusal, Columns and
// Image, and it knows nothing about partners, samples or invoices. A screen arrives as data and is drawn; a click becomes an action
// name and is sent back. That is why one mobile application can serve both
// editions later: the sector knowledge never leaves the server.
//
// How it looks is spec 007: the previous panel's tokens (`index.css`), a
// header on every screen with its icon in its menu group's colour, states as
// badges in the tone the surface gives them, and a record's forms behind
// buttons rather than all open at once. Every colour here is a token.

// SolidJS 2.0 splits the library in two: the reactive core stays in `solid-js`,
// and everything that touches a document, including the control-flow
// components and the JSX types, moved to `@solidjs/web`.
import { createEffect, createMemo, createSignal, createUniqueId, onCleanup, untrack } from "solid-js";
import { For, Portal, Show, type JSX } from "@solidjs/web";
import { atPath, MORE, type AppError, type Component } from "./protocol";
import { count, decimal, minorUnits, moment, money, monthDay } from "./workspace";
import { defaultOf, draftKey, refusals } from "./checks";
import { listKey } from "./list-answer";
import { Icon } from "./icons";
import { ACCENT, accentOf, toneOf, type Tone } from "./look";
import { headers, token } from "./session";
import { toServer } from "./door";
import { isRead, request } from "./request";
import { refusalText, language, loadWholeWords, t } from "./i18n";
import { amountIn, clearsFields, confirmation, reviewBatch, type Resume, fieldsOf, presentFields, type ReviewColumn, type ReviewStep, type SendStep } from "./assistant-step";
import { MonthCalendar } from "./calendar";
import type { Draft } from "./components/detail";
import type { FileShelf } from "./files";
import { flightGuard } from "./flight";
import { Badge } from "./components/badge";
import { EmptyState } from "./components/empty";
import { Refusal, Toast } from "./components/feedback";
import { HeaderActions } from "./components/header";
import { DialogForm } from "./components/dialog";
import { Form, Wizard } from "./components/form";
import { Chart } from "./components/chart";
import { Metric, holdsTiles, needsAttention, tileSpan } from "./components/metric";
import { Detail } from "./components/detail";
import { Table } from "./components/table";
import { Field } from "./components/field";
export { Badge } from "./components/badge";
export { Dialog } from "./components/dialog";
export { TYPING_PAUSE_MS } from "./components/field";

/** Where the screen on display sits in the menu: the icon and the colour its
 *  header wears. The shell knows; the renderer only draws it. */
export type Section = {
  icon: string;
  accent: string;
  /** The screen this section is, so a first screen can be told from the
   *  others of its module. */
  screen?: string;
  /** The module's stage when it is still being finished (`beta`). */
  stage?: string;
  /** The first screen of a module that names a stage: where its notice sits. */
  first?: boolean;
};

export type RenderContext = {
  /** The surface's data model. */
  model: () => unknown;
  /** Send an action back to the server, then follow `after` if given. */
  dispatch: (action: string, context?: unknown, after?: string) => void;
  /** The same, answering whether it went through: a form in a dialog closes
   *  when its save did, and stays open, with the refusal on its box, when it
   *  did not. */
  send: SendStep;
  /** Ask for the next page of the list whose rows sit under this key. */
  more: (key: string) => void;
  /** Narrow the picker filled from this action to what was typed into it. */
  /** A picker's rows asked again with what was typed, and with what the
   *  screen's read of them was asked (`searchInput`), when it was one. */
  search: (action: string, typed: string, asked?: Record<string, unknown>) => void;
  /** Ask a list on this screen again, narrowed: what was typed into its box,
   *  or what a form that filters it holds (spec 008). */
  narrow: (key: string, action: string, input: Record<string, unknown>) => void;
  /** Why this list's last search failed, when it did. The rows stay. */
  looking: (key: string) => boolean;
  listFault: (key: string) => AppError | null;
  /** The surface drawn right now, so a box can tell whether it is still on
   *  the screen it was drawn for. */
  surface: () => string | null;
  /** The tables currently asking for a search or showing saved filters. */
  searchBoxes: Map<string, () => void>;
  filterLists: Set<() => Promise<void>>;
  /** What was typed into the list under this key, while its screen is open. */
  searchText: (key: string) => string | undefined;
  setSearchText: (key: string, text: string) => void;
  /** Save one corrected value through the action a detail names (spec 009),
   *  and read the screen again when it went through; answers the refusal,
   *  which belongs beside the value rather than on the screen, or the version
   *  the record has now, where the action says it. What is sent is asked for
   *  when the last correction of the same record has been answered. */
  correct: (
    action: string,
    id: unknown,
    context: () => Record<string, unknown>,
  ) => Promise<{ error?: AppError; version?: unknown }>;
  /** The values being corrected in place, by their row: a box is drawn again
   *  with the screen, and what is in it is not lost with it. */
  corrections: Map<string, Draft>;
  /** Say that this row could not be saved, when its box is no longer there. */
  notSaved: (label: string, refusal: AppError) => void;
  /** Ask the server for something that goes into a box rather than onto the
   *  screen — a first version of a text (spec 095): the answer, or why it was
   *  refused. Nothing is saved and the screen is not read again. */
  ask: (
    action: string,
    context: Record<string, unknown>,
    surface?: string | null,
    lang?: string,
  ) => Promise<{ answer?: Record<string, unknown>; refused?: AppError }>;
  /** Show a refusal found on this computer, before or beside a send: the
   *  signer did not answer, or a question asked on the way was refused.
   *  The same notice a failed send shows. */
  tell: (error: AppError) => void;
  /** Read the screen on display again, about the same thing. */
  again: () => void;
  /** The same, keeping what is being typed anywhere on it. */
  refresh: () => void;
  /** The person began or typed something, or opened this form; or left it. An
   *  answer on its way is not about that (`drafts.ts`). */
  began: (form?: string) => void;
  left: (form: string) => void;
  /** The version to send for what was typed over this one: the person's own
   *  writes since then are no conflict. */
  since: (id: unknown, version: unknown) => unknown;
  /** A component of this screen, by id. */
  find: (id: string) => Component | undefined;
  /** The record the last action answered with, while this screen is open. */
  answer: () => Record<string, unknown> | null;
  /** The files the boxes of `draft` hold. One is put where the product keeps
   *  files the moment it is chosen, and the draft then holds the attachment's
   *  id, which is what a `file` field sends. */
  files: Pick<FileShelf, "held" | "waiting" | "take" | "apart">;
  /** Whether something this screen is waiting for is still on its way — a
   *  file going up. A form is not submitted while it is: what a box shows and
   *  what it would send are the same thing only once it has arrived. */
  busy: () => boolean;
  setBusy: (waiting: boolean) => void;
  /** What this screen was opened **about**: the context it was dispatched
   *  with, which for a screen reached from a table row is that row's id. A
   *  button on such a screen acts on it without the person naming it again. */
  about: () => unknown;
  /** Local form state, kept here so typing never goes to the server. */
  draft: () => Record<string, unknown>;
  setDraft: (field: string, value: unknown) => void;
  /** The dialog a filled open is showing. A dialog the person opened
   *  themselves is not this: closing one must not close the other. */
  openedDialog: () => string | null;
  /** The filled dialog was closed, saved or cancelled. A later screen must
   *  not open it again. */
  closeOpenedDialog: () => void;
  /** Display names for draft record fields a picker has not loaded. */
  draftNames: () => Record<string, string>;
  /** Server-side validation, by field. */
  errors: () => Record<string, AppError>;
  /** Show refusals found before anything was sent, the way the server's are
   *  shown: on the field, by code. */
  refuse: (errors: Record<string, AppError>) => void;
  /** Translate a code. Text never arrives as prose (ADR 0007). */
  t: (code: string, params?: Record<string, string>) => string;
  /** The components that sit inside this one. Looked up rather than passed,
   *  because `children` is a reserved prop in Solid and because a component at
   *  any depth must be able to find its own. */
  childrenOf: (id: string) => Component[];
  /** The menu entry this screen belongs to, for its header. */
  section: () => Section | null;
  /** The component a guide is ringing, when one is. The ring focuses the
   *  field and does not activate it (spec 150, part D). */
  highlight?: () => string | null;
};

type Props = { component: Component; ctx: RenderContext };

/** Every `Field` inside this component, however deep. */
function fieldsUnder(id: string, ctx: RenderContext): Component[] {
  return ctx.childrenOf(id).flatMap((child) =>
    child.componentType === "Field" ? [child] : fieldsUnder(child.id, ctx),
  );
}

/** A required checkbox that is not ticked. The pay forms use this so the
 *  button does nothing until every required box is on, and again after one
 *  is cleared. Other required boxes still answer on submit. */
function consentHeld(fields: Component[], ctx: RenderContext): boolean {
  return fields.some((field) => {
    const props = field.properties ?? {};
    const checks = props.checks;
    const required = Array.isArray(checks) && checks.includes("required");
    if (props.input !== "flag" || !required) return false;
    const value = ctx.draft()[draftKey(field)] ?? defaultOf(props, ctx.model(), ctx.draft());
    return value !== true;
  });
}

/** The public doors that collect an address. The privacy notice sits beside
 *  their button. A signed-in form is not one of these. */
const PUBLIC_ADDRESS = [
  "auth.sign_in",
  "auth.sign_in_with_code",
  "auth.request_code",
  "auth.request_password_reset",
];

function asksForAPerson(fields: Component[]): boolean {
  return fields.some((field) => {
    const props = field.properties ?? {};
    const input = String(props.input ?? "");
    const name = String(props.field ?? "");
    return (
      input === "email" ||
      input === "tel" ||
      name === "email" ||
      name === "name" ||
      name === "phone" ||
      name === "address"
    );
  });
}

/** Phrases in a label that open a page. A phrase the sentence does not
 *  contain is still shown, so the page can be opened. */
function linkList(raw: unknown): { phrase: string; href: string }[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((item) => {
    if (item == null || typeof item !== "object") return [];
    const row = item as Record<string, unknown>;
    return typeof row.phrase === "string" && typeof row.href === "string"
      ? [{ phrase: row.phrase, href: row.href }]
      : [];
  });
}

function LinkedWords(props: {
  text: string;
  links: { phrase: string; href: string }[];
  t: RenderContext["t"];
}): JSX.Element {
  const parts = (): { text: string; href?: string }[] => {
    let chunks: { text: string; href?: string }[] = [{ text: props.text }];
    const missing: { text: string; href: string }[] = [];
    for (const link of props.links) {
      const phrase = props.t(link.phrase);
      if (!phrase) continue;
      let found = false;
      const next: { text: string; href?: string }[] = [];
      for (const chunk of chunks) {
        if (chunk.href) {
          next.push(chunk);
          continue;
        }
        const bits = chunk.text.split(phrase);
        if (bits.length === 1) {
          next.push(chunk);
          continue;
        }
        found = true;
        bits.forEach((bit, index) => {
          if (bit) next.push({ text: bit });
          if (index < bits.length - 1) next.push({ text: phrase, href: link.href });
        });
      }
      chunks = next;
      if (!found) missing.push({ text: phrase, href: link.href });
    }
    return [...chunks, ...missing];
  };
  return (
    <>
      <For each={parts()}>
        {(part) =>
          part.href ? (
            <a href={part.href} class="break-words underline" target="_blank" rel="noopener noreferrer">
              {part.text}
            </a>
          ) : (
            part.text
          )
        }
      </For>
    </>
  );
}

/** Whether these fields let the draft go. When they do not, the refusals are
 *  shown on their fields and nothing is sent. */
function passes(fields: Component[], ctx: RenderContext): boolean {
  const refused = refusals(fields, ctx.draft(), ctx.model());
  if (Object.keys(refused).length === 0) return true;
  ctx.refuse(refused);
  return false;
}

/** Resolve a property that may be a literal or a path into the data model. */
function value(raw: unknown, ctx: RenderContext): unknown {
  if (typeof raw === "string" && raw.startsWith("/")) return atPath(ctx.model(), raw);
  return raw;
}

/** A label's words filled from what the screen holds: `label_params = { name
 *  = "/singleSignOn/name" }` puts the value at that path into `{name}` (spec
 *  074, "Sign in with Acme"). */
function labelParams(p: Record<string, unknown>, ctx: RenderContext): Record<string, string> | undefined {
  return filled(p.labelParams, ctx);
}

/** A sentence's words filled the same way: `params = { plan = "/set/plan/name" }`
 *  puts the value at that path into `{plan}`. A number is shown as its digits. */
function textParams(p: Record<string, unknown>, ctx: RenderContext): Record<string, string> | undefined {
  return filled(p.params, ctx);
}

function filled(asked: unknown, ctx: RenderContext): Record<string, string> | undefined {
  if (typeof asked !== "object" || asked === null) return undefined;
  return Object.fromEntries(
    Object.entries(asked as Record<string, unknown>).map(([name, path]) => [name, String(value(path, ctx) ?? "")]),
  );
}

/** What a form or a button changing the record sends beside its own values:
 *  the version the screen read it at, where the screen says where that is
 *  (contract rule 5, spec 009), and the digest it showed, the same way. */
function readAt(p: Record<string, unknown>, ctx: RenderContext): Record<string, unknown> {
  const sent: Record<string, unknown> = {};
  if (typeof p.version === "string") sent.version = value(p.version, ctx);
  if (typeof p.digest === "string") sent.digest = value(p.digest, ctx);
  return sent;
}

/** Whether a component is something to do rather than something to read: a
 *  button, or a form that opens from one. On a screen these go in its header;
 *  in a card, in the card's title bar. */
function isAction(component: Component): boolean {
  return (
    component.componentType === "Button" ||
    (component.componentType === "Form" && component.properties?.dialog === true)
  );
}

/** The screen's first list: the first block under its root, when that block is
 *  a Table. A record's page is not a list: its first block is a Detail or a
 *  Card. Spec 213, 2A: an empty list draws the empty state with the screen's
 *  first action. */
function firstList(root: Component, ctx: RenderContext): Component | undefined {
  if (root.componentType !== "Card") return undefined;
  const first = ctx.childrenOf(root.id).find((child) => !isAction(child));
  return first?.componentType === "Table" ? first : undefined;
}

/** The root a component hangs from, by the parent the wire puts on each. */
function rootOf(component: Component, ctx: RenderContext): Component | undefined {
  let at = component;
  const seen = new Set<string>([at.id]);
  for (;;) {
    const parent = at.properties?.parent;
    if (typeof parent !== "string" || seen.has(parent)) return at;
    const up = ctx.find(parent);
    if (!up) return at;
    seen.add(parent);
    at = up;
  }
}

/** The screen's first action: the first Button, or form behind one, that the
 *  root holds. The page header draws it; an empty list draws it instead. */
export function firstAction(component: Component, ctx: RenderContext): Component | undefined {
  const root = rootOf(component, ctx);
  return root ? ctx.childrenOf(root.id).filter(isAction)[0] : undefined;
}

/** Whether this table is the screen's first list, the one whose empty state
 *  offers the screen's first action. */
export function isFirstList(component: Component, ctx: RenderContext): boolean {
  const root = rootOf(component, ctx);
  return root ? firstList(root, ctx)?.id === component.id : false;
}

/** Whether the screen's first list draws its empty state now: its rows have
 *  arrived and there are none, and it is not a board or a dashboard's tiles.
 *  The waiting, the failures and the arrangement a table keeps for itself are
 *  the table's; this is what the header needs to stand aside for the empty
 *  state, so that the first action is drawn once. */
function listEmpty(component: Component, ctx: RenderContext): boolean {
  const p = component.properties ?? {};
  if (typeof p.cards === "string") return false;
  if (typeof p.group === "string" && p.group !== "" && p.boardFirst === true) return false;
  const path = typeof p.rows === "string" ? String(p.rows) : "";
  if (!path) return false;
  const key = listKey(path);
  if (ctx.looking(key) || atPath(ctx.model(), `/${MORE}/${key}`) || ctx.listFault(key)) return false;
  const rows = value(path, ctx);
  return Array.isArray(rows) && rows.length === 0;
}

/**
 * A picture, or several: the attachment ids the data model holds at `src`,
 * each fetched through the files route with whatever session this tab has,
 * and shown as it is. Fetched rather than linked, because a plain `<img>`
 * carries no token and a product's own pictures may need one; a public
 * picture comes back either way.
 */
function Pictures(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const ids = createMemo(() => {
    const raw = value(p().src, props.ctx);
    if (Array.isArray(raw)) return raw.filter((id): id is string => typeof id === "string" && id !== "");
    return typeof raw === "string" && raw !== "" ? [raw] : [];
  });
  const alt = () => props.ctx.t(String(p().label ?? "shell.picture"));
  return (
    <Show when={ids().length > 0}>
      <div class="flex flex-wrap gap-3">
        <For each={ids()}>{(id) => <Picture id={id} alt={alt()} />}</For>
      </div>
    </Show>
  );
}

function Picture(props: { id: string; alt: string }): JSX.Element {
  const [url, setUrl] = createSignal<string | null>(null);
  // Solid 2.0's effect: what is read, then what is done with it; the object
  // URL is let go when the id changes or the picture leaves the screen.
  createEffect(
    () => [props.id, language()] as const,
    ([id, lang]) => {
      let made: string | null = null;
      let gone = false;
      void fetch(toServer(`/api/v1/files/${encodeURIComponent(id)}`), { headers: headers(lang) })
        .then((response) => (response.ok ? response.blob() : null))
        .then((blob) => {
          if (!blob || gone) return;
          made = URL.createObjectURL(blob);
          setUrl(made);
        })
        .catch(() => { if (!gone) setUrl(null); });
      return () => {
        gone = true;
        if (made) URL.revokeObjectURL(made);
      };
    },
  );
  return (
    <Show when={url()}>
      {(src) => <img src={src()} alt={props.alt} class="max-h-48 max-w-full rounded-xl object-cover" />}
    </Show>
  );
}

/** One step of what an agent did, as the door answers it (spec 033). */
type AgentStep = ReviewStep & {
  outcome: "done" | "refused" | "waiting";
  code?: string;
  opens?: { screen: string; about: unknown };
};

/** What an agent did for a request in words (spec 033), from the answer the
 *  form above it got back: the model's last words, each step and how it
 *  ended, a link to the record a step made, and what was left for the person
 *  to take. Drawn by the product from the answer, never by the model. */
function Steps(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  type Result = Record<string, unknown>;
  const [continuation, setContinuation] = createSignal<{ original: unknown; body: Result } | null>(null);
  const answered = () => {
    const more = continuation();
    return more && more.original === props.ctx.answer() ? more.body : props.ctx.answer();
  };
  const steps = () =>
    (answered()?.[String(p().answer ?? "steps")] as AgentStep[] | undefined) ?? [];
  const [asking, setAsking] = createSignal<AgentStep | null>(null);
  const [taken, setTaken] = createSignal<AgentStep[]>([]);
  const batch = createMemo(() => {
    const original = props.ctx.answer();
    const here = answered();
    const session = token();
    if (!here || !steps().some((step) => step.outcome === "waiting")) return;
    const group = reviewBatch({ steps: steps(), resume: here.resume as Resume }, props.ctx.send,
      () => answered() === here && token() === session,
      (body) => setContinuation({ original, body }));
    window.addEventListener("pagehide", group.stop);
    onCleanup(() => {
      window.removeEventListener("pagehide", group.stop);
      group.stop();
    });
    return group;
  });
  const decision = (step: AgentStep) => {
    const state = batch()?.card(step)?.state();
    return state === "approval" || state === "approved" || state === "refused" || state === "unknown" ? state : undefined;
  };
  const cancelled = (step: AgentStep) => batch()?.card(step)?.state() === "cancelled";
  const failed = (step: AgentStep) => batch()?.card(step)?.state() === "failed";
  // A write has its words in the chain's dictionary; a read is a look, into
  // the module's own list when its menu names one.
  const named = (action: string) => {
    const code = `audit.action.${action}`;
    const said = props.ctx.t(code);
    if (said !== code) return said;
    const module = action.split(".")[0];
    const listCode = `${module}.nav.${module}`;
    const list = props.ctx.t(listCode);
    return list === listCode
      ? props.ctx.t("agents.step.looked")
      : props.ctx.t("agents.step.looked_in", { place: list });
  };
  // Where the run stands (spec 213, 2C): the first step still waiting for the
  // person, or else the last one. Marked by a shape and by aria-current, never
  // by colour alone. Each step's own outcome is the server's.
  const current = () => {
    const waiting = steps().findIndex((step) => step.outcome === "waiting" && !decision(step) && !taken().includes(step) && !cancelled(step) && !failed(step));
    return waiting >= 0 ? waiting : steps().length - 1;
  };
  const stateOf = (step: AgentStep) =>
    decision(step) ?? (failed(step) || cancelled(step) ? "refused" :
    step.outcome === "waiting" && taken().includes(step) ? "taken" : step.outcome);
  const MARK: Record<string, string> = { done: "check", taken: "check", approved: "check", refused: "x", waiting: "circle" };
  return (
    <Show when={answered() && Array.isArray(answered()?.[String(p().answer ?? "steps")])}>
      <section class="flex flex-col gap-3" aria-live="polite">
        <Show when={typeof answered()?.words === "string" && answered()?.words}>
          {(words) => <p class="whitespace-pre-wrap text-sm text-xl-navy">{String(words())}</p>}
        </Show>
        <Show when={typeof answered()?.stopped === "string" && answered()?.stopped}>
          {(stopped) => <p class="text-sm text-xl-warning">{props.ctx.t(String(stopped()))}</p>}
        </Show>
        <Show
          when={steps().length > 0}
          fallback={<EmptyState words={props.ctx.t("agents.step.none")} icon="list-checks" />}
        >
          {/* A line of stages where there is room for one, one under another
              where there is not (a phone): styles/state.css. */}
          <div class="xl-steps-frame">
            <ol class="xl-steps" aria-label={props.ctx.t("agents.steps")}>
              <For each={steps()}>
                {(step, at) => (
                  <li
                    class="xl-step"
                    data-state={stateOf(step)}
                    data-current={current() === at() ? "true" : undefined}
                    aria-current={current() === at() ? "step" : undefined}
                  >
                    <span class="xl-step-mark" aria-hidden="true">
                      <Icon name={MARK[stateOf(step)] ?? "circle"} class="size-3.5" />
                    </span>
                    <div class="xl-step-body">
                      <span class="xl-step-name">{named(step.action)}</span>
                      <div class="xl-step-tools">
                        <Show when={step.outcome === "done"}>
                          <Badge tone="success">{props.ctx.t("agents.outcome.done")}</Badge>
                        </Show>
                        <Show when={step.outcome === "refused"}>
                          <Badge tone="danger">{props.ctx.t(step.code ?? "agents.outcome.refused")}</Badge>
                        </Show>
                        <Show when={step.outcome === "waiting" && !failed(step) && !decision(step)}>
                          <Show
                            when={taken().includes(step) || cancelled(step)}
                            fallback={
                              <>
                                <Badge tone="warning">{props.ctx.t("agents.outcome.waiting")}</Badge>
                                <button
                                  type="button"
                                  class="xl-button"
                                  disabled={steps().some((candidate) => candidate === asking())}
                                  onClick={() => setAsking(step)}
                                >
                                  {props.ctx.t("agents.action.take")}
                                </button>
                              </>
                            }
                          >
                            <span tabindex="-1" ref={(element) => queueMicrotask(() => element.focus())}>
                              <Badge tone={cancelled(step) ? "warning" : "success"}>{props.ctx.t(cancelled(step) ? "agents.outcome.cancelled" : "agents.outcome.taken")}</Badge>
                            </span>
                          </Show>
                        </Show>
                        <Show when={step.opens}>
                          {(opens) => (
                            <button
                              type="button"
                              class="xl-button"
                              onClick={() => props.ctx.dispatch(opens().screen, opens().about)}
                            >
                              {props.ctx.t("agents.action.open")}
                            </button>
                          )}
                        </Show>
                      </div>
                      <Show keyed when={(asking() === step || decision(step)) && batch()?.card(step)}>
                        {(card) => (
                          <StepReview
                            step={step}
                            card={card}
                            onClose={(done) => {
                              if (done) setTaken((previous) => [...previous, step]);
                              setAsking((current) => current === step ? null : current);
                            }}
                          />
                        )}
                      </Show>
                    </div>
                  </li>
                )}
              </For>
            </ol>
          </div>
        </Show>
      </section>
    </Show>
  );
}

/** Only read the declared name as the signed-in person. A masked value
 *  never reaches this lookup, and an unavailable name leaves the code. */
function ReviewName(props: { lookup: string; code: string }): JSX.Element {
  const [name, setName] = createSignal("");
  createEffect(
    () => ({ action: props.lookup, code: props.code, lang: language() }),
    ({ action, code, lang }) => {
      setName("");
      if (!isRead(action)) return;
      const controller = new AbortController();
      void request(toServer("/api/v1/action"), {
        method: "POST",
        headers: headers(lang),
        signal: controller.signal,
        body: JSON.stringify({ surfaceId: "", action, context: { code } }),
      }).then(async (response) => {
        if (!response.ok) return;
        const record = await response.json();
        if (!controller.signal.aborted && typeof record?.name === "string" && record.name) setName(record.name);
      }).catch(() => {});
      return () => controller.abort();
    },
  );
  return <span>{name() || props.code}</span>;
}

/** Both places where a person takes a waiting step use the same card. */
export function StepReview(props: {
  step: ReviewStep;
  focusOnMount?: boolean;
  card: ReturnType<typeof confirmation>;
  onClose?: (done: boolean) => void;
}): JSX.Element {
  const card = props.card;
  const step = card.step;
  const description = createUniqueId();
  const previous = document.activeElement;
  let submitted = false;
  const focusAnswer = (answer: HTMLElement) => {
    if (!submitted || props.onClose) return;
    queueMicrotask(() => {
      const next = answer.parentElement?.querySelector<HTMLElement>("[data-waiting-step]");
      (next ?? answer).focus();
    });
  };
  const restoreFocus = () => {
    if (previous instanceof HTMLElement) queueMicrotask(() => previous.focus());
  };
  const busy = () => card.state() === "sending";
  // The form can belong to a module the person has never opened.
  createEffect(language, (lang) => {
    void loadWholeWords(lang).catch(() => {});
  });
  const label = (code: string, fallback: string) => {
    const translated = t(code);
    return translated === code ? fallback : translated;
  };
  const fieldLabel = (key: string, code?: string) => {
    const snake = key.replace(/([a-z0-9])([A-Z])/g, "$1_$2").replace(/-/g, "_").toLowerCase();
    const words = snake.replace(/_+/g, " ");
    const readable = words.charAt(0).toUpperCase() + words.slice(1);
    const fallback = label(`${props.step.action.split(".")[0]}.field.${snake}`, readable);
    return code && code !== key ? label(code, fallback) : fallback;
  };
  const display = (value: unknown, format?: string, columns?: Record<string, ReviewColumn>, lookup?: string, currency?: string, inRow = false): JSX.Element => {
    if (value === "[unnamed]") return t("agents.step.unnamed");
    if (value === "[personal]" || value === "[masked]" || value === "[redacted]") return t("agents.step.hidden");
    if (typeof value === "string" && lookup) return <ReviewName lookup={lookup} code={value} />;
    if (typeof value === "boolean") return t(value ? "agents.step.yes" : "agents.step.no");
    if (Array.isArray(value)) {
      if (!value.length) return "[]";
      return (
        <ol class="list-decimal space-y-2 ps-5">
          <For each={value}>{(row) => <li>{display(row, format, columns, undefined, undefined, true)}</li>}</For>
        </ol>
      );
    }
    if (value && typeof value === "object") {
      // A row is written whole, so an empty cell of it removes nothing.
      const entries = presentFields(value, !inRow && clearsFields(props.step.action));
      if (!entries.length) return "{}";
      return (
        <dl class="grid min-w-0 gap-1">
          <For each={entries}>
            {([key, item]) => (
              <div class="min-w-0">
                <dt class="font-semibold">{fieldLabel(key, columns?.[key]?.label)}</dt>
                <dd>{item == null || item === "" ? t("agents.step.removed")
                  : display(item, columns?.[key]?.format, undefined, columns?.[key]?.lookup, undefined, inRow)}</dd>
              </div>
            )}
          </For>
        </dl>
      );
    }
    if (value == null || value === "") return "";
    const date = typeof value === "string" && /^\d{4}-\d{2}-\d{2}$/.test(value);
    const drawn = amountIn(format, currency ?? props.step.input.currency);
    const words = shown(value, drawn.format || (date ? "date" : ""), drawn.currency) || String(value);
    // A price keeps every place it has, so its currency stands beside it.
    return format === "decimal" && currency ? `${words} ${currency}` : words;
  };
  return (
    <Show when={card.state() !== "cancelled"} fallback={<p>{t("agents.outcome.cancelled")}</p>}>
      <Show when={card.state() !== "failed"} fallback={
        <p role="alert">{card.error()?.code === "shell.failed" || card.error()?.code === "once.in_flight"
          ? t("agents.outcome.uncertain") : refusalText(card.error()?.code ?? "agents.outcome.refused", card.error()?.params)}</p>
      }>
      <Show when={card.state() === "approval" || card.state() === "refused" || card.state() === "approved" || card.state() === "unknown"}>
        <Show when={props.step.companyName}>
          <p>{t("agents.review_in", { company: props.step.companyName! })}</p>
        </Show>
        <p role="status">{t(card.state() === "approval" ? "agents.approval_waiting" :
          card.state() === "approved" ? "agents.approval_done" :
          card.state() === "unknown" ? "shell.write_unknown" : "agents.approval_refused")}</p>
        <Show when={(card.state() === "approval" || card.state() === "unknown") && card.canCheck}>
          <button type="button" class="xl-button" disabled={card.checking()} onClick={card.check}>{t("agents.check_approval")}</button>
          <Show when={card.error()}>{(reason) => <p role="alert">{refusalText(reason().code, reason().params)}</p>}</Show>
        </Show>
      </Show>
      <Show when={card.state() === "ready" || card.state() === "sending" || card.state() === "taken"}>
      <Show when={card.state() !== "taken"} fallback={<p tabindex="-1" ref={focusAnswer}>{t("agents.outcome.taken")}</p>}>
        <div
          role="alertdialog"
          aria-label={t("action.confirm")}
          aria-describedby={description}
          data-waiting-step={props.step.outcome === "waiting" ? "" : undefined}
          tabindex="-1"
          ref={(element) => {
            if (props.focusOnMount !== false) queueMicrotask(() => element.focus());
          }}
          class="xl-confirm xl-confirm-inline min-w-0 text-sm [overflow-wrap:anywhere]"
        >
          <div id={description} class="w-full min-w-0">
            <p class="xl-confirm-words">
              {t("agents.outcome.waiting")} — {label(`audit.action.${props.step.action}`, props.step.action)}
            </p>
            <Show when={props.step.companyName}>
              <p>{t("agents.review_in", { company: props.step.companyName! })}</p>
            </Show>
            <Show when={props.step.outcome === "waiting"}>
              <dl class="grid w-full min-w-0 gap-1">
                <For each={fieldsOf(step())}>
                  {(field) => (
                    <div class="min-w-0">
                      <dt class="font-semibold">{fieldLabel(field.key, field.label)}</dt>
                      <dd class="whitespace-pre-wrap">{field.removed ? t("agents.step.removed") : display(field.value, field.format, field.columns, undefined, field.currency)}</dd>
                      <For each={field.records}>
                        {(record) => <dd class="text-xl-muted" data-step-record>{t("agents.step.record", record)}</dd>}
                      </For>
                      <Show when={field.twice}>
                        <dd class="text-xl-danger" data-step-twice>{t("agents.step.field_twice")}</dd>
                      </Show>
                      <Show when={field.unknown}>
                        <dd class="text-xl-danger" data-step-unknown>{t("agents.step.unknown_field")}</dd>
                      </Show>
                    </div>
                  )}
                </For>
              </dl>
            </Show>
          </div>
          <Show when={step().blocked}>
            {(reason) => <p role="alert" class="w-full text-xl-danger">{t(reason())}</p>}
          </Show>
          <Show when={card.error()}>
            {(reason) => <p role="alert" class="w-full text-xl-danger">{refusalText(reason().code, reason().params)}</p>}
          </Show>
          <Show when={!step().blocked}>
          <button
            type="button"
            class="xl-button xl-button-danger"
            aria-disabled={busy() ? "true" : "false"}
            onClick={async () => {
              submitted = true;
              if (await card.take()) props.onClose?.(true);
              else if (["approval", "approved", "refused", "unknown"].includes(card.state())) props.onClose?.(false);
              if (props.step.outcome !== "waiting") restoreFocus();
            }}
          >
            {t("action.yes_go_ahead")}
          </button>
          </Show>
          <button
            type="button"
            class="xl-button"
            disabled={busy()}
            onClick={() => {
              if (!(props.onClose ? card.dismiss() : card.cancel())) return;
              props.onClose?.(false);
              restoreFocus();
            }}
          >
            {t("action.cancel")}
          </button>
        </div>
      </Show>
      </Show>
      </Show>
    </Show>
  );
}

/** "Are you sure?", beside what is about to happen, with a yes that does it
 *  and a no that does nothing. `yes` is a function, or `"submit"` for the
 *  form it sits in, so a form's own checks and defaults still apply. */
function Asking(props: {
  ctx: RenderContext;
  label: string;
  yes: (() => void) | "submit";
  onNo: () => void;
}): JSX.Element {
  return (
    <div role="alertdialog" class="xl-confirm xl-confirm-inline" aria-label={props.ctx.t("action.confirm")}>
      <p class="xl-confirm-words">
        {props.ctx.t("action.confirm")} — {props.ctx.t(props.label)}
      </p>
      <button
        type={props.yes === "submit" ? "submit" : "button"}
        class="xl-button xl-button-danger"
        onClick={() => {
          if (typeof props.yes === "function") props.yes();
        }}
      >
        {props.ctx.t("action.yes_go_ahead")}
      </button>
      <button type="button" class="xl-button" onClick={() => props.onNo()}>
        {props.ctx.t("action.cancel")}
      </button>
    </div>
  );
}

/**
 * A screen: its header, and what is on it (spec 007).
 *
 * The root component is the page. A root `Card` gives the header its title and
 * its buttons, and what else it holds is laid out below, each block on a card
 * of its own. A root `Form` or `Wizard` is a page with one card. A refusal is
 * its own page and has no header.
 */
export function Page(props: { root: Component; ctx: RenderContext }): JSX.Element {
  const kids = () => props.ctx.childrenOf(props.root.id);
  // An empty list offers the screen's first action in its empty state
  // (spec 213, 2A), so the header draws the second and later ones there:
  // the action is drawn once, never twice.
  const actions = () => {
    if (props.root.componentType !== "Card") return [];
    const all = kids().filter(isAction);
    const list = firstList(props.root, props.ctx);
    return list && listEmpty(list, props.ctx) ? all.slice(1) : all;
  };
  // The manifest says the module is beta, and this is the first screen it
  // names: one line before the work says to check the figures. Every
  // other screen of the module is unchanged.
  const betaNotice = () => {
    const section = props.ctx.section();
    const here = props.ctx.surface();
    return section?.stage && section.first && here && section.screen === "screen:" + here
      ? section.stage
      : null;
  };
  return (
    <Show
      when={props.root.componentType !== "Refusal"}
      fallback={
        <div class="py-10">
          <Render component={props.root} ctx={props.ctx} />
        </div>
      }
    >
      <div class="flex flex-col gap-(--safir-gap)">
        <Show when={betaNotice()}>
          <Toast tone="warning">{props.ctx.t("module.stage.beta_notice")}</Toast>
        </Show>
        <PageHeader
          root={props.root}
          ctx={props.ctx}
          actions={actions()}
        />
        <Show
          when={props.root.componentType === "Card"}
          fallback={
            <div class="max-w-3xl">
              <Block component={props.root} ctx={props.ctx} />
            </div>
          }
        >
          <Blocks
            components={activitiesLast(kids().filter((child) => !isAction(child)), props.ctx.childrenOf)}
            ctx={props.ctx}
          />
        </Show>
      </div>
    </Show>
  );
}

/**
 * What a screen is called, for its header and for the breadcrumb.
 *
 * A screen about one record may name where its heading is in the data — a
 * sample's number — and then that is the heading. Otherwise it is the screen's
 * title, which the server puts on the root as `pageTitle` whatever kind of
 * component the root is. A heading that is a code, a language's `de`, is
 * shown as its words when the screen gives `heading_prefix`, as a table's
 * `enum_prefix` does for a column.
 */
export function pageTitle(
  root: Component,
  model: unknown,
  t: (code: string) => string,
): string {
  const p = root.properties ?? {};
  const heading = typeof p.heading === "string" ? atPath(model, p.heading) : undefined;
  if (heading !== undefined && heading !== null && heading !== "") {
    return typeof p.headingPrefix === "string" ? t(`${p.headingPrefix}${String(heading)}`) : String(heading);
  }
  const title = p.title ?? p.pageTitle;
  return typeof title === "string" ? t(title) : "";
}

function PageHeader(props: {
  root: Component;
  ctx: RenderContext;
  actions: Component[];
}): JSX.Element {
  const p = () => props.root.properties ?? {};
  const title = () => pageTitle(props.root, props.ctx.model(), props.ctx.t);
  // The record's state beside its heading, in the tone the screen gives it.
  const state = () => (p().state ? value(p().state, props.ctx) : undefined);
  const subtitle = () => {
    const given = p().subtitle;
    if (typeof given !== "string" || given === "") return "";
    return given.startsWith("/") ? String(value(given, props.ctx) ?? "") : props.ctx.t(given);
  };
  const hasState = () => state() !== undefined && state() !== null && state() !== "";
  // The screen's icon chip, its title, a line under it with the record's
  // number and its state badge, and the main buttons on the right (spec 213,
  // 2C). The state's tone is the screen's: the client never picks one.
  return (
    <header class="xl-page-header" data-xl-page-header="">
      <Show when={props.ctx.section()}>
        {(section) => {
          // Read inside the markup, where a change of section redraws it.
          const accent = () => ACCENT[accentOf(section().accent)];
          return (
            <span
              class={`grid size-11 shrink-0 place-items-center rounded-xl ${accent().tint} ${accent().text}`}
            >
              <Icon name={section().icon} class="size-[22px]" />
            </span>
          );
        }}
      </Show>
      {/* The title keeps a width of its own: beside three actions on a phone
          it was squeezed to a letter a line (Yerly, 2026-10-06); below this
          width the actions go to the next line instead. */}
      {/* The state stays part of what the heading says, as it was (spec 007);
          styles/state.css draws it on the line under the title, after the
          record's number. */}
      <div class="xl-page-title">
        <h1 class="xl-page-heading">
          <span class="xl-page-name">{title()}</span>
          <Show when={hasState()}>
            <span class="xl-page-state">
              <Badge tone={toneOf(p().tones, state()) ?? "neutral"}>
                {props.ctx.t(`${String(p().enumPrefix ?? "")}${String(state())}`)}
              </Badge>
            </span>
          </Show>
        </h1>
        <Show when={subtitle()}>
          <p class="xl-page-number">{subtitle()}</p>
        </Show>
      </div>
      <Show when={props.actions.length > 0}>
        <HeaderActions actions={props.actions} ctx={props.ctx} />
      </Show>
    </header>
  );
}

/** Buttons, and forms that open from one. `Render` puts the ring on the
 *  button a guide names. `DialogForm` alone draws the button and no ring. */
function Actions(props: { components: Component[]; ctx: RenderContext }): JSX.Element {
  // By id, not by the component object. A screen read again hands each
  // action a new object, and keying by that object drew the button again,
  // which closed a dialog the person had open.
  return (
    <For each={props.components} keyed={(action) => action.id}>
      {(action) => <Render component={action()} ctx={props.ctx} />}
    </For>
  );
}

/** Siblings, grouped the way they read: numbers side by side as tiles,
 *  buttons in a row, everything else one block under another. */
type Group = { kind: "metrics" | "charts" | "buttons" | "one"; items: Component[] };

function grouped(components: Component[]): Group[] {
  const groups: Group[] = [];
  for (const component of components) {
    // A form that opens from its button is a button where it stands.
    // A sparkline is a tile beside the metrics (spec 038); the other charts
    // sit two to a row on a wide screen.
    const chart = component.componentType === "Chart";
    const kind =
      component.componentType === "Metric" || (chart && component.properties?.kind === "sparkline")
        ? "metrics"
        : chart
          ? "charts"
          : isAction(component)
            ? "buttons"
            : "one";
    const last = groups[groups.length - 1];
    if (last && kind !== "one" && last.kind === kind) last.items.push(component);
    else groups.push({ kind, items: [component] });
  }
  return groups;
}

/** The blocks as they are laid out: a plain card is no block of its own, and
 *  what it holds stands where it stands (spec 213, 3A). The numbers several
 *  modules hang in one slot then sit side by side, not a card apiece. */
function laidOut(components: Component[], childrenOf: (id: string) => Component[]): Component[] {
  return components.flatMap((component) =>
    component.componentType === "Card" && component.properties?.plain === true
      ? laidOut(childrenOf(component.id), childrenOf)
      : [component],
  );
}

/** The card of a record's activities, which the server hangs on every record's
 *  screen (`xlarge_catalog::surface::RECORD_ACTIVITIES`). */
const RECORD_ACTIVITIES = "record_activities";

/** A record's blocks with its activities after its own tables: the server puts
 *  them after the details, and an empty list of them then stood before the
 *  rows the record is about. */
function activitiesLast(blocks: Component[], childrenOf: (id: string) => Component[]): Component[] {
  const at = blocks.findIndex((block) => block.id === RECORD_ACTIVITIES);
  const holdsTable = (block: Component): boolean =>
    block.componentType === "Table" || childrenOf(block.id).some(holdsTable);
  const last = blocks.reduce(
    (found, block, index) => (block.id !== RECORD_ACTIVITIES && holdsTable(block) ? index : found),
    -1,
  );
  if (at < 0 || last < at) return blocks;
  return [...blocks.slice(0, at), ...blocks.slice(at + 1, last + 1), ...blocks.slice(at, at + 1), ...blocks.slice(last + 1)];
}

/** What a screen shows below its header (spec 213, 3A): one grid of twelve
 *  columns from 1024 px, each block as wide as `tileSpan` says, from what the
 *  surface holds (a number a quarter, a donut a third, a line or bars a half,
 *  a list the whole width), and one column on a phone. Buttons stand in a row.
 *
 * Keyed by the components in the group, not by the group object. `grouped`
 * builds new objects whenever the screen's data changes, and a list keyed by
 * those objects was drawn again on every arrival — its search box included,
 * so a name typed a moment earlier was gone and the first page stayed. */
function Blocks(props: { components: Component[]; ctx: RenderContext }): JSX.Element {
  return (
    <div class="xl-board" data-xl-board="">
      <For
        each={grouped(laidOut(props.components, props.ctx.childrenOf))}
        keyed={(group) => group.items.map((item) => item.id).join("\0")}
      >
        {(group) => {
          const items = () => group().items;
          return (
            <Show
              when={group().kind === "buttons"}
              fallback={
                <For each={items()} keyed={(item) => item.id}>
                  {(item) => {
                    const span = () => tileSpan(item(), props.ctx.childrenOf);
                    return (
                      <div
                        class="xl-span"
                        style={{ "--xl-span-wide": String(span().wide), "--xl-span-middle": String(span().middle) }}
                      >
                        <Block component={item()} ctx={props.ctx} />
                      </div>
                    );
                  }}
                </For>
              }
            >
              <div class="xl-span xl-board-actions">
                <For each={items()} keyed={(item) => item.id}>
                  {(item) => <Render component={item()} ctx={props.ctx} />}
                </For>
              </div>
            </Show>
          );
        }}
      </For>
    </div>
  );
}

/** One block of a screen: a table or a record's details on a card, a form on a
 *  card or behind its button, anything that draws its own card as itself. */
function Block(props: Props): JSX.Element {
  // The kind of block is fixed while this row exists, as `Render` is: a
  // screen read hands the same id a new object, and switching here drew the
  // card again.
  return untrack(() => {
    const p = () => props.component.properties ?? {};
    switch (props.component.componentType) {
      case "Table":
        // A dashboard's cards are tiles of their own, on the page (spec 213,
        // 3A): a card around them would be a card around cards.
        if (typeof p().cards === "string") return <Render component={props.component} ctx={props.ctx} />;
        return (
          <section class="xl-card overflow-hidden">
            <Render component={props.component} ctx={props.ctx} />
          </section>
        );
      case "Detail":
        return (
          <section class="xl-card px-(--safir-inset) py-1.5">
            <Render component={props.component} ctx={props.ctx} />
          </section>
        );
      case "Form":
        // `Render` rings the form a guide names. A dialog form is its button.
        if (p().dialog === true) return <Render component={props.component} ctx={props.ctx} />;
        return (
          <section class="xl-card p-(--safir-inset)">
            <Show when={p().title}>
              <h2 class="mb-4 text-xl-15 font-semibold">{props.ctx.t(String(p().title))}</h2>
            </Show>
            <Render component={props.component} ctx={props.ctx} />
          </section>
        );
      case "Wizard":
        return (
          <section class="xl-card p-(--safir-inset)">
            <Render component={props.component} ctx={props.ctx} />
          </section>
        );
      default:
        return <Render component={props.component} ctx={props.ctx} />;
    }
  });
}

/** A ring on the component a guide names. `contents` keeps the layout. The
 *  focus lands on the field or the button and does not press it. */
function Mark(props: { id: string; highlight: boolean; children: JSX.Element }): JSX.Element {
  let node: HTMLDivElement | undefined;
  // Solid 2.0's effect: what is read, then what is done with it. The ring
  // focuses the field or the button and does not press it.
  createEffect(
    () => props.highlight,
    (highlight) => {
      if (!highlight || !node) return;
      const field = node.querySelector("input, select, textarea, button");
      if (field instanceof HTMLElement) field.focus();
    },
  );
  return (
    <div
      ref={node}
      data-component={props.id}
      data-highlight={props.highlight ? "true" : "false"}
      class={props.highlight ? "rounded-xl outline outline-2 outline-offset-2 outline-xl-blue" : "contents"}
    >
      {props.children}
    </div>
  );
}

export function Render(props: Props): JSX.Element {
  // Once, while this row is created. Mark inserts its children in an effect,
  // and drawing reads the component. A screen read hands the same id a new
  // object, so that effect drew the form again: an open dialog's submit
  // button left the document and the dialog, whose open state is its own,
  // came back shut.
  const drawn = untrack(() => Drawn(props));
  return (
    <Mark highlight={props.ctx.highlight?.() === props.component.id} id={props.component.id}>
      {drawn}
    </Mark>
  );
}

type LeafPosition = { top?: number; left?: number };
type LeafStub = {
  number?: string;
  date?: string;
  payee?: string;
  amount?: string;
  memo?: string;
};
type LeafRow = LeafStub & {
  id?: string;
  state?: string;
  amountWords?: string;
  layout?: Record<string, LeafPosition | boolean>;
  stub?: LeafStub | null;
};

/** The physical leaf, using the account's whole-millimetre offsets. */
function ChequeLeaves(props: Props): JSX.Element {
  const rows = () => {
    const held = value(props.component.properties?.rows, props.ctx);
    return Array.isArray(held) ? (held as LeafRow[]) : [];
  };
  const at = (layout: LeafRow["layout"], field: string) => {
    const held = layout?.[field];
    const position = typeof held === "object" && held !== null ? held : {};
    return {
      top: `${Number(position.top ?? 0)}mm`,
      // physical-on-purpose: a printed cheque is laid out from the paper's left edge.
      left: `${Number(position.left ?? 0)}mm`,
    };
  };
  return (
    <div class="flex flex-col gap-6 overflow-x-auto" data-cheque-book>
      <For each={rows()}>
        {(leaf) => (
          <div class="flex w-max flex-col gap-4">
            <div
              class="relative h-[99mm] w-[210mm] shrink-0 border border-xl-stroke bg-xl-card text-sm text-xl-navy shadow-sm print:break-after-page print:shadow-none"
              data-cheque-leaf
              data-number={leaf.number}
              data-state={leaf.state}
            >
              {/* physical-on-purpose: a printed cheque is laid out from the paper's left edge. */}
              <span class="absolute left-[20mm] top-[5mm] font-mono font-semibold" data-cheque-number>
                {leaf.number}
                <Show when={leaf.state === "void"}>
                  <span class="ms-3 text-xl-danger">
                    {props.ctx.t(
                      `${String(props.component.properties?.statePrefix ?? "")}${String(leaf.state)}`,
                    )}
                  </span>
                </Show>
              </span>
              <time class="absolute" style={at(leaf.layout, "date")} data-cheque-date>
                {leaf.date}
              </time>
              <span class="absolute max-w-[115mm]" style={at(leaf.layout, "payee")} data-cheque-payee>
                {leaf.payee}
              </span>
              <span class="absolute whitespace-nowrap font-semibold" style={at(leaf.layout, "amount")} data-cheque-amount>
                {leaf.amount}
              </span>
              <span class="absolute max-w-[170mm]" style={at(leaf.layout, "words")} data-cheque-words>
                {leaf.amountWords}
              </span>
              <span class="absolute max-w-[170mm]" style={at(leaf.layout, "memo")} data-cheque-memo>
                {leaf.memo}
              </span>
            </div>
            <Show when={leaf.stub}>
              {(stub) => (
                <div class="w-[210mm] rounded-lg border border-xl-stroke p-4 text-xs" data-cheque-stub>
                  <span class="me-4 font-mono">{stub().number}</span>
                  <span class="me-4">{stub().date}</span>
                  <span class="me-4">{stub().payee}</span>
                  <span class="me-4 font-semibold">{stub().amount}</span>
                  <span>{stub().memo}</span>
                </div>
              )}
            </Show>
          </div>
        )}
      </For>
    </div>
  );
}

function Drawn(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const kids = () => props.ctx.childrenOf(props.component.id);

  switch (props.component.componentType) {
    case "Card":
      return <Card component={props.component} ctx={props.ctx} />;

    case "Text":
      // Words from the dictionary when the screen names a `code`, so a
      // sentence a screen says is in every language; otherwise the value the
      // screen points at.
      return (
        <p class="text-sm text-xl-navy">
          {p().code
            ? props.ctx.t(String(p().code), textParams(p(), props.ctx))
            : String(value(p().text, props.ctx) ?? "")}
        </p>
      );

    case "Table":
      return <Table component={props.component} ctx={props.ctx} />;

    case "Form":
      return p().dialog === true ? (
        <DialogForm component={props.component} ctx={props.ctx} />
      ) : (
        <Form component={props.component} ctx={props.ctx} />
      );

    case "Field":
      return <Field component={props.component} ctx={props.ctx} />;

    case "Button": {
      // A button on a screen opened about something acts on that thing:
      // "load this import", "approve this sample". Its own `context` wins
      // where a surface gives it one.
      // A second click while the first write is in flight is ignored: a
      // create has no version that would make the second arrival stale.
      const [sending, setSending] = createSignal(false);
      const once = flightGuard();
      const send = () => {
        const explicit = p().context;
        const given =
          explicit != null && typeof explicit === "object" && !Array.isArray(explicit)
            ? Object.fromEntries(
                Object.entries(explicit).map(([key, raw]) => [key, value(raw, props.ctx)]),
              )
            : (explicit ?? props.ctx.about());
        const at = readAt(p(), props.ctx);
        once(() => {
          setSending(true);
          return props.ctx
            .send(
              String(p().action),
              Object.keys(at).length > 0 && typeof given === "object" && given !== null ? { ...given, ...at } : given,
              p().after as string | undefined,
              props.component.id,
            )
            .finally(() => setSending(false));
        });
      };
      // One that asks to be confirmed asks first, as a form does.
      const [asking, setAsking] = createSignal(false);
      const stop = () => setAsking(false);
      // The yes is drawn on the document, not in the card title. The button
      // sits in a title bar: `display: contents` inside a wrapping flex row,
      // and the card is `overflow: hidden`. Left in there, a phone lays the
      // confirmation out as one more flex item. It leaves the document, and
      // the yes never lands.
      return (
        <Show
          when={asking()}
          fallback={
            <button
              type="button"
              class={`shrink-0 ${p().variant === "primary" ? "xl-button xl-button-primary" : "xl-button"}`}
              disabled={sending()}
              onClick={() => (p().confirm ? setAsking(true) : send())}
            >
              <Show when={p().icon}>
                <Icon name={p().icon} class="size-4" />
              </Show>
              {props.ctx.t(String(p().label), labelParams(p(), props.ctx))}
            </button>
          }
        >
          <Portal>
            <div
              class="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-xl-veil p-4 pt-[10vh]"
              onClick={stop}
            >
              <div class="w-full max-w-lg" onClick={(event) => event.stopPropagation()}>
                <Asking
                  ctx={props.ctx}
                  label={String(p().label)}
                  yes={() => {
                    setAsking(false);
                    send();
                  }}
                  onNo={stop}
                />
              </div>
            </div>
          </Portal>
        </Show>
      );
    }

    case "Toast":
      return (
        <Toast tone="success">
          {props.ctx.t(String(p().code), p().params as Record<string, string> | undefined)}
        </Toast>
      );

    case "Detail":
      return <Detail component={props.component} ctx={props.ctx} />;

    case "Metric":
      return <Metric component={props.component} ctx={props.ctx} />;

    case "Chart":
      return <Chart component={props.component} ctx={props.ctx} />;

    case "Arrange":
      return <Arrange component={props.component} ctx={props.ctx} />;

    case "Conversation":
      return <Conversation component={props.component} ctx={props.ctx} />;

    case "Calendar":
      return <MonthCalendar component={props.component} ctx={props.ctx} />;

    case "Preview":
      return <Preview component={props.component} ctx={props.ctx} />;

    case "Wizard":
      return <Wizard component={props.component} ctx={props.ctx} />;

    case "Steps":
      return <Steps component={props.component} ctx={props.ctx} />;

    case "Image":
      return <Pictures component={props.component} ctx={props.ctx} />;

    case "QrCode": {
      // A QR code the server drew from what it put in the data model (spec
      // 031), shown as a picture so nothing in it runs; and, where the screen
      // names one, the link it holds, for a phone to open in its app. Only an
      // `otpauth:` link is offered as one.
      const drawing = () => {
        const svg = value(p().src, props.ctx);
        return typeof svg === "string" && svg.includes("<svg") ? svg : undefined;
      };
      const link = () => {
        const held = value(p().link, props.ctx);
        return typeof held === "string" && held.startsWith("otpauth://") ? held : undefined;
      };
      return (
        <Show when={drawing()}>
          {(svg) => (
            <div class="flex flex-col items-center gap-3">
              <img
                class="size-56 rounded-lg"
                alt={props.ctx.t(String(p().label ?? "auth.field.second_step_qr"))}
                src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg())}`}
              />
              <Show when={link()}>
                {(href) => (
                  <a class="text-sm font-medium text-xl-blue underline" href={href()}>
                    {props.ctx.t("auth.action.open_in_app")}
                  </a>
                )}
              </Show>
            </div>
          )}
        </Show>
      );
    }

    case "ChequeLeaf":
      return <ChequeLeaves component={props.component} ctx={props.ctx} />;

    case "Columns": {
      // Side by side on a screen wide enough, one under another on a phone.
      // `widths` are shares, as the previous panel's detail pages had them:
      // [5, 7] is a narrow column of details beside a wide one of work.
      const widths = () => {
        const given = p().widths;
        return Array.isArray(given) && given.length === kids().length
          ? (given as number[])
          : kids().map(() => 1);
      };
      return (
        <div
          class="grid items-start gap-5 lg:[grid-template-columns:var(--xl-columns)]"
          style={{ "--xl-columns": widths().map((share) => `minmax(0, ${share}fr)`).join(" ") }}
        >
          <For each={kids()}>
            {(child) => (
              // A side that stays in view while the other one is scrolled:
              // a preview beside the long list it draws (spec 038).
              <div
                class={`flex min-w-0 flex-col gap-5 ${
                  child.properties?.sticky === true ? "lg:sticky lg:top-20" : ""
                }`}
              >
                <Block component={child} ctx={props.ctx} />
              </div>
            )}
          </For>
        </div>
      );
    }

    case "Confirm":
      return (
        <div class="xl-confirm" data-xl-confirm="">
          <p class="xl-confirm-words">{props.ctx.t(String(p().question ?? "action.confirm"))}</p>
          <div class="xl-confirm-actions">
            <button
              type="button"
              class="xl-button xl-button-danger"
              onClick={() =>
                props.ctx.dispatch(
                  String(p().action),
                  // The same fall-back a Button has: a confirmation on a
                  // screen about one thing is about that thing.
                  p().context ?? props.ctx.about(),
                  p().after as string | undefined,
                )
              }
            >
              {props.ctx.t(String(p().confirmLabel ?? "action.confirm"))}
            </button>
            {/* `cancel` with no default. One module's screen name compiled
                into the client sent whoever backed out of any confirmation
                anywhere to the partner list; the catalog now refuses a Confirm
                that does not say where cancelling goes, so there is nothing to
                fall back to. */}
            <button
              type="button"
              class="xl-button"
              onClick={() => props.ctx.dispatch(String(p().cancel))}
            >
              {props.ctx.t("action.cancel")}
            </button>
          </div>
        </div>
      );

    case "Refusal":
      // Being told "you may not" is not an error: grey and calm, with who can
      // help, never red (the previous panel's friendliest idea).
      return (
        <Refusal
          words={refusalText(String(p().code ?? "action.not_allowed"))}
          hint={p().hint ? props.ctx.t(String(p().hint)) : undefined}
          action={
            p().back ? (
              <button type="button" class="xl-button" onClick={() => props.ctx.dispatch(String(p().back))}>
                {props.ctx.t(String(p().backLabel ?? "action.cancel"))}
              </button>
            ) : undefined
          }
        />
      );

    default:
      // An unknown component is a bug on the server, not a reason to show the
      // user a blank page. A2UI expects the renderer to keep going.
      return (
        <div class="rounded-lg border border-xl-warning/40 bg-xl-warning-tint p-2 text-xs text-xl-warning">
          {props.component.componentType}?
        </div>
      );
  }
}

/**
 * A card inside a screen: a title bar with its own buttons, and what it holds.
 * A table runs edge to edge; anything else sits inside the card's margin.
 *
 * `plain` is a card that is only a column of other blocks — two cards stacked
 * in one side of a `Columns` — and draws no frame of its own.
 */
/** One message of a record's conversation, as the server reads it back. */
type Said = {
  id: string;
  by?: { id: string; name?: string | null } | null;
  text?: string | null;
  takenBack: boolean;
  at: string;
  mine?: boolean;
  reactions?: { emoji: string; count: number }[];
  /** The emojis this person put. The server names the field `myReaction`. */
  myReaction?: string[];
};

/** What a person can put under a record's message. Each once. */
const RECORD_EMOJI = ["👍", "✅", "👀"];

/** What is around a record's conversation: who may be told, whether the
 *  person has read the newest, and the conversation's id. */
type AroundTalk = { talk?: string; people?: { id: string; name: string }[]; unread?: boolean };

/**
 * A record's conversation (spec 077): the messages, oldest at the top, the
 * earlier ones a page at a time, a box to write in, the colleagues to tell,
 * and a message of one's own taken back. What is typed is kept in the
 * screen's draft, so a message arriving from somebody else — which reads the
 * screen again — leaves it where it was. Seen while unread, it is marked read.
 */
function Conversation(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const key = () => String(p().rows ?? "").replace(/^\//, "");
  const rows = createMemo(() => {
    const listed = value(p().rows, props.ctx);
    return (Array.isArray(listed) ? (listed as Said[]) : []).slice().reverse();
  });
  const around = createMemo(() => (value(p().around, props.ctx) ?? {}) as AroundTalk);
  const hasMore = createMemo(() => atPath(props.ctx.model(), `/${MORE}/${key()}`) != null);
  // What is being written and who to tell, as one value of the draft: a
  // write is seen on the next turn (Solid 2), so two writes in a row would
  // each start from the draft before either. The field id is this conversation's
  // for as long as the row exists.
  const composeKey = untrack(() => `${props.component.id}.compose`);
  type Compose = { text?: string; tell?: string[] };
  const compose = () => (props.ctx.draft()[composeKey] as Compose | undefined) ?? {};
  const text = () => compose().text ?? "";
  const tell = () => compose().tell ?? [];
  const setCompose = (change: Compose) => props.ctx.setDraft(composeKey, { ...compose(), ...change });
  const [sending, setSending] = createSignal(false);
  const [asking, setAsking] = createSignal<string | null>(null);
  const [telling, setTelling] = createSignal(false);
  const record = () => (props.ctx.about() as { id?: unknown } | null)?.id;

  // The workspace's mail templates for this kind of record (spec 178): one
  // chosen has its body filled from the record and put in the box, for the
  // person to read before sending. The subject is the mail's and is used when
  // a rule sends one; a note here has none.
  const [templates, setTemplates] = createSignal<{ id: string; title: string }[]>([]);
  createEffect(
    () => {
      const kind = typeof p().kind === "string" ? p().kind : "";
      return { kind, ask: props.ctx.ask, surface: props.ctx.surface(), lang: language() };
    },
    ({ kind, ask, surface, lang }) => {
      if (kind === "") return;
      let gone = false;
      void ask("mail.templates", { kind }, surface, lang).then(({ answer }) => {
        if (gone) return;
        const rows = (answer?.rows as { id?: unknown; title?: unknown }[] | undefined) ?? [];
        setTemplates(
          rows
            .filter((row) => typeof row.id === "string" && typeof row.title === "string")
            .map((row) => ({ id: String(row.id), title: String(row.title) })),
        );
      });
      return () => {
        gone = true;
      };
    },
  );
  let left = false;
  onCleanup(() => { left = true; });
  async function insertTemplate(id: string): Promise<void> {
    if (id === "") return;
    const about = record();
    const { answer } = await props.ctx.ask("mail.template", {
      template: id,
      about: typeof about === "string" ? about : undefined,
    });
    if (left || record() !== about || typeof answer?.body !== "string") return;
    const now = text().trim();
    setCompose({ text: now === "" ? answer.body : `${now}\n\n${answer.body}` });
  }

  // Seen while unread: read up to now, and its notice with it. Sent on its
  // own rather than as the screen's action, so whatever the screen is saying
  // — a saved field's word — stays said.
  createEffect(
    () => [around().unread, around().talk, language()] as const,
    ([unread, talk, lang]) => {
      if (!unread || typeof talk !== "string") return;
      void request(toServer("/api/v1/action"), {
        method: "POST",
        headers: headers(lang),
        body: JSON.stringify({ surfaceId: "", action: "talk.seen", context: { id: talk } }),
      }).catch(() => undefined);
    },
  );

  const post = async (): Promise<void> => {
    if (sending() || text().trim() === "") return;
    setSending(true);
    const wrote = compose();
    const about = record();
    const sent = await props.ctx.send("talk.write", {
      kind: p().kind,
      id: about,
      screen: p().screen,
      label: String(value(p().called, props.ctx) ?? ""),
      text: text(),
      tell: tell(),
    });
    setSending(false);
    if (sent && record() === about) {
      // Every edit makes a new draft, even when the words are identical.
      if (compose() === wrote) {
        props.ctx.setDraft(composeKey, {});
        setTelling(false);
      }
      props.ctx.refresh();
    }
  };

  const takeBack = async (id: string): Promise<void> => {
    setAsking(null);
    const about = record();
    if (await props.ctx.send("talk.take_back", { id }) && record() === about) props.ctx.refresh();
  };

  const reactOn = async (message: string, emoji: string): Promise<void> => {
    const kind = typeof p().kind === "string" ? p().kind : "";
    const id = record();
    if (kind === "" || typeof id !== "string") return;
    if (await props.ctx.send("talk.react_on", { kind, id, message, emoji }) && record() === id) props.ctx.refresh();
  };

  const toggle = (person: string): void => {
    const chosen = tell();
    setCompose({ tell: chosen.includes(person) ? chosen.filter((p) => p !== person) : [...chosen, person] });
  };

  return (
    <div class="flex flex-col gap-3">
      <Show when={hasMore()}>
        <button
          type="button"
          class="w-fit cursor-pointer text-xs font-semibold text-xl-blue"
          onClick={() => props.ctx.more(key())}
        >
          {props.ctx.t("talk.earlier")}
        </button>
      </Show>
      <Show
        when={rows().length > 0}
        fallback={<p class="text-sm text-xl-muted">{props.ctx.t("talk.none")}</p>}
      >
        <ol class="flex flex-col gap-2.5" aria-live="polite">
          <For each={rows()}>
            {(said) => {
              const offered = [
                ...RECORD_EMOJI,
                ...(said.reactions ?? [])
                  .map((row) => row.emoji)
                  .filter((emoji) => !RECORD_EMOJI.includes(emoji)),
              ];
              return (
              <li class={`flex flex-col gap-0.5 ${said.mine ? "items-end" : "items-start"}`}>
                <span class="px-1 text-xl-11 text-xl-faint">
                  {said.mine
                    ? props.ctx.t("talk.you")
                    : (said.by?.name ?? props.ctx.t("talk.former"))}
                  {" · "}
                  {moment(said.at)}
                </span>
                <Show
                  when={!said.takenBack}
                  fallback={
                    <p class="max-w-[85%] rounded-2xl border border-dashed border-xl-stroke px-3 py-2 text-sm italic text-xl-muted">
                      {props.ctx.t("talk.taken_back_line")}
                    </p>
                  }
                >
                  <p
                    class={`max-w-[85%] rounded-2xl px-3 py-2 text-sm whitespace-pre-wrap break-words ${
                      said.mine ? "bg-xl-blue text-xl-on-blue" : "bg-xl-field text-xl-navy"
                    }`}
                  >
                    {said.text ?? ""}
                  </p>
                </Show>
                <Show when={!said.takenBack}>
                  <div class="flex flex-wrap gap-1 px-1">
                    <For each={offered}>
                      {(emoji) => {
                        const count = said.reactions?.find((row) => row.emoji === emoji)?.count ?? 0;
                        const mine = (said.myReaction ?? []).includes(emoji);
                        return (
                          <button
                            type="button"
                            class={`cursor-pointer rounded-full border px-2 py-0.5 text-xs ${
                              mine
                                ? "border-xl-blue bg-xl-blue-tint text-xl-blue"
                                : "border-xl-stroke text-xl-navy"
                            }`}
                            aria-pressed={mine ? "true" : "false"}
                            aria-label={props.ctx.t("talk.react", { emoji, count: String(count) })}
                            onClick={() => void reactOn(said.id, emoji)}
                          >
                            <span aria-hidden="true">
                              {emoji}
                              {count > 0 ? ` ${count}` : ""}
                            </span>
                          </button>
                        );
                      }}
                    </For>
                  </div>
                </Show>
                <Show when={said.mine && !said.takenBack}>
                  <Show
                    when={asking() === said.id}
                    fallback={
                      <button
                        type="button"
                        class="cursor-pointer px-1 text-xl-11 text-xl-muted hover:text-xl-danger"
                        onClick={() => setAsking(said.id)}
                      >
                        {props.ctx.t("talk.take_back")}
                      </button>
                    }
                  >
                    <Asking
                      ctx={props.ctx}
                      label="talk.take_back"
                      yes={() => void takeBack(said.id)}
                      onNo={() => setAsking(null)}
                    />
                  </Show>
                </Show>
              </li>
              );
            }}
          </For>
        </ol>
      </Show>
      <form
        class="flex flex-col gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          void post();
        }}
      >
        <textarea
          class="min-h-20 w-full resize-y rounded-xl border border-xl-stroke bg-xl-field p-3 text-sm text-xl-navy outline-none focus:border-xl-blue"
          aria-label={props.ctx.t("talk.write_here")}
          placeholder={props.ctx.t("talk.write_here")}
          maxlength={2000}
          value={text()}
          onInput={(event) => setCompose({ text: event.currentTarget.value })}
          onKeyDown={(event) => {
            // Ctrl or ⌘ with Enter sends, as a chat does; Enter alone is a
            // new line in a message that may need several.
            if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
              event.preventDefault();
              void post();
            }
          }}
        />
        <div class="flex flex-wrap items-center gap-2">
          <Show when={templates().length > 0}>
            <select
              class="xl-input w-auto text-sm"
              aria-label={props.ctx.t("ready.action.insert")}
              onChange={(event) => {
                const chosen = event.currentTarget.value;
                event.currentTarget.value = "";
                void insertTemplate(chosen);
              }}
            >
              <option value="">{props.ctx.t("ready.action.insert")}</option>
              <For each={templates()}>
                {(one) => <option value={one.id}>{one.title}</option>}
              </For>
            </select>
          </Show>
          <Show when={(around().people ?? []).length > 0}>
            <button
              type="button"
              class="xl-button"
              aria-expanded={telling() ? "true" : "false"}
              onClick={() => void setTelling(!telling())}
            >
              <Icon name="bell" class="size-4" />
              {props.ctx.t("talk.tell")}
              <Show when={tell().length > 0}>
                <span class="rounded-full bg-xl-blue px-1.5 text-xl-11 text-xl-on-blue">{tell().length}</span>
              </Show>
            </button>
          </Show>
          <span class="flex-1" />
          <button
            type="submit"
            class="xl-button xl-button-primary"
            disabled={sending() || text().trim() === ""}
          >
            <Icon name="message-circle" class="size-4" />
            {props.ctx.t("talk.send")}
          </button>
        </div>
        <Show when={telling()}>
          <fieldset class="flex flex-col gap-1.5 rounded-xl border border-xl-stroke p-3">
            <legend class="px-1 text-xs text-xl-muted">{props.ctx.t("talk.tell_hint")}</legend>
            <For each={around().people ?? []}>
              {(person) => (
                <label class="flex cursor-pointer items-center gap-2 text-sm text-xl-navy">
                  <input
                    type="checkbox"
                    checked={tell().includes(person.id)}
                    onChange={() => toggle(person.id)}
                  />
                  {person.name}
                </label>
              )}
            </For>
          </fieldset>
        </Show>
      </form>
    </div>
  );
}

function Card(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const kids = () => props.ctx.childrenOf(props.component.id);
  const titled = () => Boolean(p().title);
  // A titled card's buttons go in its title bar, as a screen's go in its
  // header; an untitled card has no bar to put them in.
  const actions = () => (titled() ? kids().filter(isAction) : []);
  const held = () => (titled() ? kids().filter((child) => !isAction(child)) : kids());
  // Cards are one level deep (spec 213, 3A): a card that holds numbers or
  // charts, each a card of its own, draws them on the page under its title.
  const open = () => p().plain === true || holdsTiles(props.component.id, props.ctx.childrenOf);
  const title = () => (
    <>
      <h2 class="text-xl-15 font-semibold text-xl-navy">{props.ctx.t(String(p().title))}</h2>
      <Show when={p().subtitle}>
        <span class="text-sm text-xl-muted">{props.ctx.t(String(p().subtitle))}</span>
      </Show>
      <span class="flex-1" />
      <Actions components={actions()} ctx={props.ctx} />
    </>
  );
  return (
    <Show
      when={!open()}
      fallback={
        <Show when={titled() && p().plain !== true} fallback={<Blocks components={kids()} ctx={props.ctx} />}>
          <section class="xl-group" data-xl-group="">
            <div class="xl-group-head">{title()}</div>
            <Blocks components={held()} ctx={props.ctx} />
          </section>
        </Show>
      }
    >
      <section
        class="xl-card overflow-hidden"
        data-xl-attention={needsAttention(props.component, props.ctx.childrenOf) ? "" : undefined}
      >
        <Show when={titled()}>
          <div class="flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-xl-stroke px-5 py-3">{title()}</div>
        </Show>
        {/* Keyed by what is in the group, as `Blocks` is. `grouped` builds a
            new object whenever the screen's data changes. Keyed by that
            object, the card was drawn again on every arrival — an open
            dialog with it, so the press the person was about to make was
            gone and the action never went. */}
        <For each={grouped(held())} keyed={(group) => group.items.map((item) => item.id).join("\0")}>
          {(group) => {
            const kind = () => group().kind;
            const items = () => group().items;
            const first = () => items()[0]!;
            return (
              <Show
                when={kind() === "one" && first().componentType === "Table"}
                fallback={
                  <div class="flex flex-col gap-4 px-5 py-4">
                    <Show
                      when={kind() === "one"}
                      fallback={
                        <div class="flex flex-wrap items-center gap-2">
                          <For each={items()}>
                            {(item) => <Render component={item} ctx={props.ctx} />}
                          </For>
                        </div>
                      }
                    >
                      <Render component={first()} ctx={props.ctx} />
                    </Show>
                  </div>
                }
              >
                <Render component={first()} ctx={props.ctx} />
              </Show>
            );
          }}
        </For>
      </section>
    </Show>
  );
}

/** One item of an arranged list (spec 038), as the server reads it out: what
 *  it is, its words, whether it is shown, whether it may be hidden (`kept`
 *  says not) or taken out, its own words when it holds some, and the fields
 *  inside it, arranged the same way. `key` is the client's own, so a row keeps
 *  its place on the page — and a box its cursor — while it changes and moves;
 *  the server reads past it. */
type Arranged = {
  key?: string;
  kind: string;
  label: string;
  shown: boolean;
  kept?: boolean;
  removable?: boolean;
  text?: string;
  /** A field `kept` is moved and never hidden: a menu's screens (spec 081). */
  fields?: { key: string; label: string; shown: boolean; kept?: boolean }[];
};

/** One place up or down in a list, as a new list. */
function moved<T>(list: T[], from: number, to: number): T[] {
  if (to < 0 || to >= list.length || from === to) return list;
  const next = [...list];
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item!);
  return next;
}

/** A key for an item that has none: its kind when there is one of it, its
 *  kind and a number when a person may add more. */
let added = 0;
function keyed(items: Arranged[]): Arranged[] {
  return items.map((item) => ({
    ...item,
    key: item.key ?? (item.removable ? `${item.kind}-${++added}` : item.kind),
  }));
}

/**
 * An ordered list a person arranges (spec 038): each item shown or hidden,
 * moved up or down with its buttons — which a keyboard and a phone use — and
 * dragged by its handle on a computer; the fields inside an item, folded until
 * asked for, arranged the same way; and free text typed into the items that
 * hold some.
 *
 * What is arranged is the screen's draft at `field`, so a `Preview` beside it
 * draws it as it changes; nothing goes to the server until it is kept, at the
 * version the screen read. Every move is said aloud for whoever cannot see it.
 */
function Arrange(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const field = () => String(p().field);
  const items = (): Arranged[] => {
    const drafted = props.ctx.draft()[field()];
    if (Array.isArray(drafted)) return drafted as Arranged[];
    const held = value(p().items, props.ctx);
    return Array.isArray(held) ? keyed(held as Arranged[]) : [];
  };
  // What the screen read is the draft until something changes, so the
  // preview has something to draw from the start.
  createEffect(
    () => [value(p().items, props.ctx), field()] as const,
    ([held, name]) =>
      // Untracked on purpose: the draft is read to be added to, once.
      untrack(() => {
        if (Array.isArray(held) && !Array.isArray(props.ctx.draft()[name])) {
          props.ctx.setDraft(name, keyed(held as Arranged[]));
        }
      }),
  );
  const [changed, setChanged] = createSignal(false);
  const [said, setSaid] = createSignal("");
  const [dragged, setDragged] = createSignal<number | null>(null);
  const [over, setOver] = createSignal<number | null>(null);
  const [asking, setAsking] = createSignal(false);
  // Whose fields are unfolded, by the item's key.
  const [unfolded, setUnfolded] = createSignal<string[]>([]);
  const name = (item: Arranged) => props.ctx.t(item.label);
  const put = (next: Arranged[]) => {
    props.ctx.setDraft(field(), next);
    setChanged(true);
  };
  const move = (from: number, to: number) => {
    const list = items();
    if (to < 0 || to >= list.length) return;
    put(moved(list, from, to));
    setSaid(
      props.ctx.t("arrange.moved", {
        name: name(list[from]!),
        at: String(to + 1),
        count: String(list.length),
      }),
    );
  };
  const change = (key: string | undefined, given: Partial<Arranged>) =>
    put(items().map((item) => (item.key === key ? { ...item, ...given } : item)));
  const moveField = (item: Arranged, from: number, to: number) => {
    const fields = item.fields ?? [];
    if (to < 0 || to >= fields.length) return;
    change(item.key, { fields: moved(fields, from, to) });
    setSaid(
      props.ctx.t("arrange.moved", {
        name: props.ctx.t(fields[from]!.label),
        at: String(to + 1),
        count: String(fields.length),
      }),
    );
  };
  // On a screen opened about something — a language's own layout (spec
  // 133) — the arrangement is about that, as a form's or a button's is.
  const subject = (): Record<string, unknown> => {
    const about = props.ctx.about();
    return typeof about === "object" && about !== null ? (about as Record<string, unknown>) : {};
  };
  const keep = () =>
    void props.ctx.send(
      String(p().save),
      { ...subject(), [field()]: items(), ...readAt(p(), props.ctx) },
      p().after as string | undefined,
    );
  const reset = () =>
    void props.ctx.send(
      String(p().reset),
      { ...subject(), ...readAt(p(), props.ctx) },
      p().after as string | undefined,
    );
  const add = () => {
    put(
      keyed([
        ...items(),
        { kind: String(p().add), label: String(p().addItem ?? p().addLabel), shown: true, removable: true, text: "" },
      ]),
    );
    setSaid(props.ctx.t("arrange.added", { count: String(items().length) }));
  };
  const iconButton = "xl-icon-button disabled:cursor-default disabled:opacity-30";

  return (
    <div class="flex flex-col gap-3">
      <p class="sr-only" aria-live="polite">
        {said()}
      </p>
      <ol class="flex flex-col gap-2">
        <For each={items()} keyed={(item: Arranged) => item.key}>
          {(item, at) => (
            <li
              class={`rounded-xl border bg-xl-card p-3 ${
                over() === at() && dragged() !== at() ? "border-xl-blue" : "border-xl-stroke"
              } ${dragged() === at() ? "opacity-50" : ""}`}
              data-kind={item().kind}
              onDragOver={(event) => {
                if (dragged() === null) return;
                event.preventDefault();
                setOver(at());
              }}
              onDrop={(event) => {
                event.preventDefault();
                const from = dragged();
                setDragged(null);
                setOver(null);
                if (from !== null) move(from, at());
              }}
            >
              <div class="flex items-center gap-2">
                {/* Dragged by its handle, so a box inside it can still have
                    its words selected. A computer's way; the buttons beside
                    it are everybody's. */}
                <span
                  draggable="true"
                  class="hidden cursor-grab text-xl-faint sm:block"
                  aria-hidden="true"
                  title={props.ctx.t("arrange.drag", { name: name(item()) })}
                  onDragStart={(event) => {
                    setDragged(at());
                    event.dataTransfer?.setData("text/plain", String(at()));
                    if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
                    const row = event.currentTarget.closest("li");
                    if (row && event.dataTransfer) event.dataTransfer.setDragImage(row, 16, 16);
                  }}
                  onDragEnd={() => {
                    setDragged(null);
                    setOver(null);
                  }}
                >
                  <Icon name="grip-vertical" class="size-4" />
                </span>
                <Show
                  when={!item().kept}
                  fallback={<span class="min-w-0 flex-1 text-sm font-semibold text-xl-navy">{name(item())}</span>}
                >
                  <label class="flex min-w-0 flex-1 items-center gap-2">
                    <input
                      type="checkbox"
                      class="size-4 shrink-0 accent-xl-blue"
                      checked={item().shown}
                      onChange={(event) => change(item().key, { shown: event.currentTarget.checked })}
                    />
                    <span
                      class={`min-w-0 break-words text-sm font-semibold ${item().shown ? "text-xl-navy" : "text-xl-faint"}`}
                    >
                      {name(item())}
                    </span>
                  </label>
                </Show>
                <button
                  type="button"
                  class={iconButton}
                  aria-label={props.ctx.t("arrange.move_up", { name: name(item()) })}
                  disabled={at() === 0}
                  onClick={() => move(at(), at() - 1)}
                >
                  <Icon name="chevron-up" class="size-4" />
                </button>
                <button
                  type="button"
                  class={iconButton}
                  aria-label={props.ctx.t("arrange.move_down", { name: name(item()) })}
                  disabled={at() === items().length - 1}
                  onClick={() => move(at(), at() + 1)}
                >
                  <Icon name="chevron-down" class="size-4" />
                </button>
                <Show when={item().removable}>
                  <button
                    type="button"
                    class={iconButton}
                    aria-label={props.ctx.t("arrange.remove", { name: name(item()) })}
                    onClick={() => {
                      const gone = item();
                      put(items().filter((one) => one.key !== gone.key));
                      setSaid(props.ctx.t("arrange.removed", { name: name(gone) }));
                    }}
                  >
                    <Icon name="trash" class="size-4" />
                  </button>
                </Show>
              </div>
              <Show when={item().text !== undefined}>
                <textarea
                  class="xl-input mt-2 w-full"
                  rows={3}
                  aria-label={name(item())}
                  value={item().text ?? ""}
                  onInput={(event) => change(item().key, { text: event.currentTarget.value })}
                />
              </Show>
              <Show when={item().shown && (item().fields?.length ?? 0) > 0}>
                {(() => {
                  const open = () => unfolded().includes(item().key ?? "");
                  const fields = () => item().fields ?? [];
                  return (
                    <div class="mt-2 sm:ms-6">
                      {/* Folded until asked for, with how many are shown: a
                          header of eleven fields is a page of its own. */}
                      <button
                        type="button"
                        class="flex items-center gap-1.5 rounded-lg px-1 py-0.5 text-xs font-medium text-xl-muted hover:text-xl-navy"
                        aria-expanded={open() ? "true" : "false"}
                        onClick={() =>
                          setUnfolded((keys) =>
                            open() ? keys.filter((key) => key !== item().key) : [...keys, item().key ?? ""],
                          )
                        }
                      >
                        <Icon name={open() ? "chevron-down" : "chevron-right"} class="size-3.5 rtl:-scale-x-100" />
                        {fields().every((one) => one.kept)
                          ? props.ctx.t("arrange.inside", { count: String(fields().length) })
                          : props.ctx.t("arrange.fields", {
                              name: name(item()),
                              shown: String(fields().filter((one) => one.shown).length),
                              count: String(fields().length),
                            })}
                      </button>
                      <Show when={open()}>
                        <ol class="mt-1 flex flex-col gap-1 border-s border-xl-stroke ps-3">
                          <For each={fields()} keyed={(one: { key: string }) => one.key}>
                            {(sub, place) => (
                              <li class="flex items-center gap-2">
                                <Show
                                  when={!sub().kept}
                                  fallback={
                                    <span class="min-w-0 flex-1 break-words text-sm text-xl-navy">
                                      {props.ctx.t(sub().label)}
                                    </span>
                                  }
                                >
                                  <label class="flex min-w-0 flex-1 items-center gap-2 text-sm">
                                    <input
                                      type="checkbox"
                                      class="size-4 shrink-0 accent-xl-blue"
                                      checked={sub().shown}
                                      onChange={(event) =>
                                        change(item().key, {
                                          fields: fields().map((one) =>
                                            one.key === sub().key ? { ...one, shown: event.currentTarget.checked } : one,
                                          ),
                                        })
                                      }
                                    />
                                    <span class={`min-w-0 break-words ${sub().shown ? "text-xl-navy" : "text-xl-faint"}`}>
                                      {props.ctx.t(sub().label)}
                                    </span>
                                  </label>
                                </Show>
                                <button
                                  type="button"
                                  class={`${iconButton} size-7`}
                                  aria-label={props.ctx.t("arrange.move_up", { name: props.ctx.t(sub().label) })}
                                  disabled={place() === 0}
                                  onClick={() => moveField(item(), place(), place() - 1)}
                                >
                                  <Icon name="chevron-up" class="size-3.5" />
                                </button>
                                <button
                                  type="button"
                                  class={`${iconButton} size-7`}
                                  aria-label={props.ctx.t("arrange.move_down", { name: props.ctx.t(sub().label) })}
                                  disabled={place() === fields().length - 1}
                                  onClick={() => moveField(item(), place(), place() + 1)}
                                >
                                  <Icon name="chevron-down" class="size-3.5" />
                                </button>
                              </li>
                            )}
                          </For>
                        </ol>
                      </Show>
                    </div>
                  );
                })()}
              </Show>
            </li>
          )}
        </For>
      </ol>
      <div class="flex flex-wrap items-center gap-2">
        <Show when={p().add}>
          <button type="button" class="xl-button" onClick={add}>
            <Icon name="plus" class="size-4" />
            {props.ctx.t(String(p().addLabel))}
          </button>
        </Show>
        <span class="flex-1" />
        <Show when={changed()}>
          <span class="text-xs text-xl-muted">{props.ctx.t("arrange.unsaved")}</span>
        </Show>
        <Show when={p().reset}>
          <button type="button" class="xl-button" onClick={() => setAsking(true)}>
            {props.ctx.t("arrange.reset")}
          </button>
        </Show>
        <button type="button" class="xl-button xl-button-primary" onClick={keep}>
          {props.ctx.t("action.save")}
        </button>
      </div>
      <Show when={asking()}>
        <Asking
          ctx={props.ctx}
          label="arrange.reset"
          yes={() => {
            setAsking(false);
            reset();
          }}
          onNo={() => setAsking(false)}
        />
      </Show>
    </div>
  );
}

/** How long after the last change a preview is drawn again. */
const PREVIEW_PAUSE_MS = 600;

/**
 * A printed page drawn from what is on the screen and not yet kept (spec
 * 038): the export `action` names, asked with a body that carries the draft
 * fields `draft` names and the record the draft field `about` holds, a moment
 * after the last change, and shown by the browser's own PDF viewer. The page
 * on display stays until the next one has arrived, and a refusal is said
 * under it rather than in its place.
 */
function Preview(props: Props): JSX.Element {
  const p = () => props.component.properties ?? {};
  const [address, setAddress] = createSignal<string | null>(null);
  const [drawing, setDrawing] = createSignal(false);
  const [refused, setRefused] = createSignal<AppError | null>(null);
  // What the page is drawn from, as one string, so a change that changed
  // nothing draws nothing again.
  const asked = createMemo(() => {
    const draft = props.ctx.draft();
    const names = (p().draft as string[] | undefined) ?? [];
    if (names.some((name) => draft[name] === undefined)) return null;
    const about = typeof p().about === "string" ? draft[String(p().about)] : undefined;
    return JSON.stringify({
      draft: Object.fromEntries(names.map((name) => [name, draft[name]])),
      about: typeof about === "string" && about !== "" ? about : undefined,
      language: language(),
    });
  });
  createEffect(
    () => {
      const key = asked();
      return key === null ? null : { key, action: p().action, lang: language() };
    },
    (askedFor) => {
      if (askedFor === null) {
        setDrawing(false);
        return;
      }
      let gone = false;
      const pause = setTimeout(() => {
        const [screen, query = ""] = String(askedFor.action).slice("export:".length).split("?");
        const body = {
          ...(JSON.parse(askedFor.key) as Record<string, unknown>),
          shape: new URLSearchParams(query).get("shape"),
        };
        setDrawing(true);
        void fetch(toServer(`/api/v1/export/${screen}`), {
          method: "POST",
          headers: headers(askedFor.lang),
          body: JSON.stringify(body),
        })
          .then(async (response) => {
            if (gone) return;
            if (!response.ok) {
              const error = (await response.json()) as AppError;
              if (!gone) setRefused(error);
              return;
            }
            const made = URL.createObjectURL(await response.blob());
            if (gone) {
              URL.revokeObjectURL(made);
              return;
            }
            setRefused(null);
            setAddress((before) => {
              if (before) URL.revokeObjectURL(before);
              return made;
            });
          })
          .catch(() => {
            if (!gone) setRefused({ code: "preview.failed" });
          })
          .finally(() => {
            if (!gone) setDrawing(false);
          });
      }, PREVIEW_PAUSE_MS);
      // Solid 2.0's effect lets go of what it started by what it returns.
      return () => {
        gone = true;
        clearTimeout(pause);
      };
    },
  );
  onCleanup(() => {
    const last = untrack(address);
    if (last) URL.revokeObjectURL(last);
  });
  const title = () => props.ctx.t(String(p().label ?? "preview.title"));
  return (
    <div class="flex flex-col gap-2">
      <div class="flex flex-wrap items-center gap-3 text-xs text-xl-muted" aria-live="polite">
        <Show when={drawing()}>
          <span>{props.ctx.t("preview.drawing")}</span>
        </Show>
        <span class="flex-1" />
        <Show when={address()}>
          {(href) => (
            <a class="font-medium text-xl-blue underline" href={href()} target="_blank" rel="noopener">
              {props.ctx.t("preview.open")}
            </a>
          )}
        </Show>
      </div>
      <Show when={refused()}>
        {(err) => (
          <p role="alert" class="rounded-lg bg-xl-danger-tint px-3 py-2 text-sm text-xl-danger">
            {refusalText(err().code, err().params)}
          </p>
        )}
      </Show>
      <Show
        when={address()}
        fallback={
          <div class="grid h-[60vh] place-items-center rounded-xl border border-dashed border-xl-stroke text-sm text-xl-faint">
            {props.ctx.t("preview.drawing")}
          </div>
        }
      >
        {(href) => (
          <iframe
            src={href()}
            title={title()}
            class="h-[75vh] min-h-[28rem] w-full rounded-xl border border-xl-stroke bg-xl-card"
          />
        )}
      </Show>
    </div>
  );
}

/** A value as the workspace writes it: a date in its timezone, an amount in
 *  its currency, a number grouped for the language being read. */
function shown(value: unknown, format: string, currency?: unknown): string {
  if (value === null || value === undefined) return "";
  switch (format) {
    case "date":
      return moment(value, false);
    case "month_day":
      // The day and the month, never a year: a birthday on the first screen.
      return monthDay(value);
    case "datetime":
      return moment(value, true);
    case "money":
      return money(value, typeof currency === "string" ? currency : undefined);
    case "kurus":
      // Whole minor units, drawn as major units at the currency's own places:
      // 1250 is 12.50 lira and 1,250 yen (spec 200).
      return minorUnits(value, typeof currency === "string" ? currency : undefined);
    case "number":
      return count(value);
    case "decimal":
      return decimal(value);
    case "flag":
      // Three answers, not two. `null` never reaches here — the line above
      // returns "" for it — so blank means "nobody said" and "✗" means no. They
      // both used to be blank, which in a list of samples reads as "this one
      // passed" whether it failed or was never tested.
      //
      // And only a real boolean is a flag. `value ? "✓" : ""` ticked every
      // non-empty string, including the string "false"; a column whose value is
      // not a boolean is a column declared wrong, and showing it raw is how
      // somebody finds that out instead of reading a confident tick.
      return typeof value === "boolean" ? (value ? "✓" : "✗") : String(value);
    case "list":
      // Several values in a row: the fields an entry changed.
      return Array.isArray(value) ? value.map(String).join(", ") : String(value);
    default:
      return String(value);
  }
}

/** What a column or a detail row says about the value it shows. */
type Shape = {
  field: string;
  format?: string;
  currency?: string;
  /** The field holding the currency a figure is in, when the row says: an
   *  invoice's own dollars rather than the workspace's lira. */
  currencyField?: string;
  enumPrefix?: string;
  /** How each value of a state is drawn: `{ received = "info" }`. */
  tones?: Record<string, string>;
  /** With `format = "range"`: the field that holds the upper end. */
  until?: string;
  /** The field holding the unit, written after the figure. */
  unitField?: string;
  /** The field whose value picks the tone, where it is not the cell's own: a
   *  due date drawn red when the row says it is overdue. */
  toneField?: string;
  /** With `enum_prefix`: the field holding the code's parameters, so a
   *  notice reads "Sample S-000418 is overdue" rather than a template. */
  paramsField?: string;
};

/**
 * One cell of a row, as text, and the tone it is drawn in when it is a state.
 *
 * A range is two fields shown as one: "6,5 – 9,5", "≤ 50", "≥ 1", and nothing
 * when neither end is set — a specification a person reads as one thing, not
 * two columns of which one is usually empty.
 */
type Drawn = { text: string; tone?: Tone; href?: string; html?: boolean };

function cell(
  shape: Shape,
  row: Record<string, unknown>,
  ctx: RenderContext,
): Drawn {
  const raw = row[shape.field];
  // Rich text is already clean: the server stripped a script, an event and a
  // `javascript:` link before this screen was sent. Draw that HTML, and do
  // not run it through the text formats.
  if (shape.format === "html") {
    const text = raw == null || raw === "" ? "" : String(raw);
    return { text, html: text !== "" };
  }
  let text: string;
  if (shape.format === "range") {
    const low = raw == null || raw === "" ? "" : decimal(raw);
    const upper = shape.until ? row[shape.until] : undefined;
    const high = upper == null || upper === "" ? "" : decimal(upper);
    text = low && high ? `${low} – ${high}` : low ? `≥ ${low}` : high ? `≤ ${high}` : "";
  } else if (raw == null) {
    text = "";
  } else if (shape.format === "list" && Array.isArray(raw)) {
    // Several values in a row, each a word where the column says its values
    // are codes: the fields a chain entry changed, in the reader's language.
    // Each word once: a department and the name read through it change
    // together, and say one thing (spec 009).
    text = [
      ...new Set(
        raw.map((item) => (shape.enumPrefix != null ? ctx.t(`${shape.enumPrefix}${String(item)}`) : String(item))),
      ),
    ].join(", ");
  } else if (shape.enumPrefix != null) {
    // `!= null`, not truthiness: a column whose values are already dictionary
    // codes says `enum_prefix = ""`, and an empty prefix is falsy — so a
    // refusal's own code was printed to the person as `field.required`.
    const params = shape.paramsField ? row[shape.paramsField] : undefined;
    text = ctx.t(
      `${shape.enumPrefix}${String(raw)}`,
      params && typeof params === "object" ? (params as Record<string, string>) : undefined,
    );
  } else {
    // A date in the workspace's timezone and an amount in its own currency,
    // whoever is reading and wherever they are.
    const currency = shape.currencyField ? row[shape.currencyField] : shape.currency;
    text = shown(raw, shape.format ?? "text", currency);
  }
  const unit = shape.unitField ? row[shape.unitField] : undefined;
  if (text !== "" && unit != null && unit !== "") text = `${text} ${String(unit)}`;
  const href =
    shape.format === "tel" || shape.format === "whatsapp"
      ? dial(shape.format, raw)
      : shape.format === "link"
        ? address(raw)
        : undefined;
  if (href) return { text, href };
  const picks = shape.toneField ? row[shape.toneField] : raw;
  if (shape.tones && text !== "" && picks != null && picks !== "") {
    return { text, tone: toneOf(shape.tones, picks) };
  }
  return { text };
}

/**
 * Where a telephone number leads (Yerly's spec 025): a call, or a chat on
 * WhatsApp. Only a number becomes a link — digits with spaces, dashes or
 * brackets, a plus in front, seven to fifteen digits — and WhatsApp only in
 * international form, the one `wa.me` takes. Anything else stays text.
 */
function dial(format: string, value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const written = value.trim();
  if (!/^\+?[\d\s()-]+$/.test(written)) return undefined;
  const digits = written.replace(/\D/g, "");
  if (digits.length < 7 || digits.length > 15) return undefined;
  const international = written.startsWith("+");
  if (format === "whatsapp") return international ? `https://wa.me/${digits}` : undefined;
  return `tel:${international ? "+" : ""}${digits}`;
}

/** What the link beside a value corrected in place says it does. */
function linkWord(format: unknown): string {
  if (format === "whatsapp") return "detail.whatsapp";
  if (format === "link") return "detail.open_link";
  return "detail.call";
}

/**
 * Where a web address leads (Yerly's spec 034): only an `https://` address a
 * browser reads as one. A `javascript:` or `data:` value, a bare word, or an
 * address with a space in it stays text.
 */
function address(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const written = value.trim();
  if (!/^https:\/\/\S+$/i.test(written)) return undefined;
  try {
    const url = new URL(written);
    return url.protocol === "https:" && url.hostname !== "" ? url.href : undefined;
  } catch {
    return undefined;
  }
}

/** A cell's text, its badge, the link a telephone number or an address is, or
 *  rich text the server has already cleaned. */
function Cell(props: { shown: Drawn }): JSX.Element {
  return (
    <Show
      when={props.shown.html}
      fallback={
        <Show
          when={props.shown.href}
          fallback={
            <Show when={props.shown.tone} fallback={props.shown.text}>
              {(tone) => <Badge tone={tone()}>{props.shown.text}</Badge>}
            </Show>
          }
        >
          {(href) => (
            <a
              href={href()}
              target="_blank"
              rel="noopener noreferrer"
              class="text-xl-blue underline-offset-2 hover:underline"
              // A row of a table opens its record; the link opens what it leads to.
              onClick={(event) => event.stopPropagation()}
            >
              {props.shown.text}
            </a>
          )}
        </Show>
      }
    >
      <div class="xl-html" innerHTML={props.shown.text} />
    </Show>
  );
}

export {
  fieldsUnder,
  consentHeld,
  PUBLIC_ADDRESS,
  asksForAPerson,
  linkList,
  LinkedWords,
  passes,
  value,
  labelParams,
  readAt,
  Asking,
  shown,
  cell,
  linkWord,
  Cell,
};
export type { Props, Shape };
