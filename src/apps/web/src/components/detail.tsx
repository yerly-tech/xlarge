// One record read, its values corrected in place. Moved out of renderer.tsx (spec 213, 1D).

import { createMemo, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { type AppError, type Component } from "../protocol";
import { draftKey, refusals, typedInto, withDefaults } from "../checks";
import { Icon } from "../icons";
import { type RenderContext, value, type Shape, cell, linkWord, Cell } from "../renderer";
import { Field } from "./field";

/**
 * How a detail row's value is corrected in place (spec 009): the box a form
 * field of that kind would be, with the same checks and the same picker.
 * `field` is what the action calls the value where that is not the row's own
 * field — a department shown by its name is sent by its code — and the box
 * starts from the record's value under that name.
 */
type Edit = Record<string, unknown> & { input: string; field?: string };

type Row = Shape & { label: string; edit?: Edit };

/** The formats a row of dates is written in. */
const DATES = new Set(["date", "datetime", "month_day"]);
/** The fields a record's owner is named by across the surfaces. */
const OWNER = /^(owner|assignee|responsible|manager)(_?name)?$/i;
/** At most this many facts in the strip; the rest stay in the list. */
const FACTS = 4;

/** One record, read. Labelled values down the page rather than across it,
 *  because a person looking at one thing is not comparing it to others.
 *  `skip_empty` leaves out a row with nothing in it: a sample has twenty
 *  things that may be said about it and most say nothing.
 *
 *  Where the screen names `update`, a value with a box is corrected by
 *  clicking it (spec 009): the previous panel's "no Edit button; click the
 *  value to correct it". The server leaves `update` off for somebody who may
 *  not save through it, and then nothing here is a thing to click. */
function Detail(props: { component: Component; ctx: RenderContext }): JSX.Element {
  const p = () => props.component.properties ?? {};
  const record = createMemo(() => (value(p().record, props.ctx) as Record<string, unknown>) ?? {});
  const update = () => (typeof p().update === "string" ? String(p().update) : null);
  const correctable = (row: Row) => update() !== null && row.edit !== undefined;
  const rows = createMemo(() => {
    // The rows are the screen's, or — for the fields of the workspace's own
    // (spec 134) — read with the record, at a path into what the screen read.
    const listed = value(p().rows, props.ctx);
    const all = (Array.isArray(listed) ? (listed as Row[]) : null) ?? [];
    if (!p().skipEmpty) return all;
    // A value that may be filled in is shown empty: left out, there would be
    // nowhere to click to fill it.
    return all.filter((row) => correctable(row) || cell(row, record(), props.ctx).text !== "");
  });

  // The key facts (spec 213, 2C): the record's state, its dates and its
  // owner, as the surface already describes them — a row with `tones`, a
  // row in a date format, a row naming the owner — first among what it sends.
  // A value corrected in place stays in the list, where it is clicked; an
  // empty one stays there too, as its dash. Nothing is read that the screen
  // did not send, and no tone is decided here.
  const isFact = (row: Row) =>
    !correctable(row) &&
    (row.tones !== undefined || DATES.has(row.format ?? "") || OWNER.test(row.field)) &&
    cell(row, record(), props.ctx).text !== "";
  const facts = createMemo(() => rows().filter(isFact).slice(0, FACTS));
  const rest = createMemo(() => rows().filter((row) => !facts().includes(row)));

  return (
    <div class="xl-detail" data-xl-detail="">
      <Show when={facts().length > 0}>
        <dl class="xl-facts" data-xl-facts="">
          <For each={facts()}>
            {(row) => (
              <div class="xl-fact">
                <dt class="xl-fact-label">{props.ctx.t(row.label)}</dt>
                <dd class="xl-fact-value">
                  <Said row={row} record={record()} ctx={props.ctx} />
                </dd>
              </div>
            )}
          </For>
        </dl>
      </Show>
      {/* The value's column may shrink below its longest word, and a long word
          (an address, a name with no space) breaks rather than running past the
          card and widening a phone's page (Yerly, 2026-10-06). The label's
          column is as wide as its longest label up to under half the card, and a
          longer label wraps: one long label left the values a column a few
          letters wide on a phone (spec 076). Two pairs a line where the card is
          wide enough from 1024 px: styles/state.css. */}
      <Show when={rest().length > 0}>
        <dl class="xl-detail-list">
          <For each={rest()}>
            {(row) => (
              <>
                <dt class="xl-detail-label">{props.ctx.t(row.label)}</dt>
                <dd class="xl-detail-value">
                  <Show when={correctable(row)} fallback={<Said row={row} record={record()} ctx={props.ctx} />}>
                    <Correctable row={row} update={update() ?? ""} record={record()} ctx={props.ctx} />
                  </Show>
                </dd>
              </>
            )}
          </For>
        </dl>
      </Show>
    </div>
  );
}

/** A detail row's value as it reads. Nothing said is a dash, not a gap: a gap
 *  reads as a row that failed to load. */
function Said(props: {
  row: Row;
  record: Record<string, unknown>;
  ctx: RenderContext;
  /** Inside the button that corrects it: a link may not sit in a button. */
  plain?: boolean;
}): JSX.Element {
  const shown = () => {
    const said = cell(props.row, props.record, props.ctx);
    return props.plain ? { text: said.text, tone: said.tone } : said;
  };
  return (
    <span class="block py-0.5">
      <Show when={shown().text !== ""} fallback={<span class="text-xl-faint">—</span>}>
        <Cell shown={shown()} />
      </Show>
    </span>
  );
}

/**
 * A value that is corrected by clicking it (spec 009).
 *
 * The click opens the box a form would have for it, holding the value as it
 * is. Enter, or leaving the box, saves that one field; Escape puts it back.
 * Nothing typed is nothing sent and nothing asked, so a look inside the box
 * writes no version and no line of history, whatever a colleague saved
 * meanwhile. Something typed over a value that changed since the box opened is
 * sent at the version it opened at, which the server refuses. A refusal is
 * said under the box, which stays open with what was typed; a value somebody
 * else changed first says so in the module's words, with a way to open the
 * record again as it is now. Typed on in while its save is on its way, the box
 * stays open and goes on from what was saved.
 */
function Correctable(props: {
  row: Row;
  update: string;
  record: Record<string, unknown>;
  ctx: RenderContext;
}): JSX.Element {
  const edit = () => props.row.edit ?? { input: "text" };
  // What the action calls the value, and so what the box holds.
  const name = () => String(edit().field ?? props.row.field);
  const [open, setOpen] = createSignal(false);
  const [held, setHeld] = createSignal<Record<string, unknown>>({});
  const [refused, setRefused] = createSignal<AppError | null>(null);
  const [saving, setSaving] = createSignal(false);
  // The value and the version as they were when the box opened. The screen is
  // read again under an open box, and what the person changes is what they saw.
  // After a save of this box's own it goes on from that: `value` is what was
  // sent, `shown` how the page writes it, and `before` the version the page
  // showed until then.
  let opened: { value: unknown; shown: unknown; version: unknown; before?: { version: unknown } } = {
    value: undefined,
    shown: undefined,
    version: undefined,
  };
  // One number for each time the box was opened: a save answered after Escape
  // is not about the box opened since.
  let turn = 0;
  // What was last sent and refused: leaving the box again says it once.
  let tried: { value: unknown; version: unknown } | null = null;
  // Plain flags rather than signals, read by the event handlers: a box taken
  // out of the page gives up its focus on the way out, and that is not the
  // person leaving it. Escape closed the box, the browser said the focus had
  // gone, and what Escape was meant to throw away was saved.
  let closing = false;
  let sending = false;
  // Enter, or leaving, while a save is on its way: said again after it.
  let asked = false;
  let area: HTMLDivElement | undefined;
  // Drawn again from other controls, the box goes: that is no leaving either.
  onCleanup(() => {
    closing = true;
  });

  const box = (): Component => ({
    id: `${props.row.field}.edit`,
    componentType: "Field",
    properties: { ...edit(), field: name(), label: props.row.label, bare: true },
  });
  // A form's box with a draft and a refusal of its own: what is typed here is
  // nobody else's, and a refusal is this value's.
  const local: RenderContext = {
    ...props.ctx,
    draft: held,
    setDraft: (field, typed) => setHeld(typedInto(held(), field, typed)),
    errors: () => {
      const said = refused();
      return said ? { [name()]: said } : {};
    },
    refuse: (errors) => setRefused(Object.values(errors)[0] ?? null),
  };
  const current = () => props.record[name()];
  const same = (one: unknown, other: unknown) => String(one ?? "") === String(other ?? "");

  function begin(): void {
    const component = box();
    opened = { value: current(), shown: current(), version: props.record.version };
    turn += 1;
    asked = false;
    setHeld({ [draftKey(component)]: opened.value });
    setRefused(null);
    tried = null;
    closing = false;
    setOpen(true);
    // The box has the cursor at once, as a dialog's first box has.
    queueMicrotask(() => {
      area?.querySelector<HTMLElement>(
        "input:not([type=hidden]), select, textarea, [contenteditable]",
      )?.focus();
    });
  }

  function close(): void {
    // The keyboard goes back to the value, unless it already went elsewhere.
    const place = area?.contains(document.activeElement) ? area.parentElement : null;
    closing = true;
    setOpen(false);
    setRefused(null);
    queueMicrotask(() => place?.querySelector<HTMLElement>("button, [role=button]")?.focus());
  }

  async function save(): Promise<void> {
    if (closing) return;
    if (sending) {
      asked = true;
      return;
    }
    const fields = [box()];
    // Nothing typed, or typed back to what it was.
    if (!opened.before && same(held()[draftKey(fields[0]!)], opened.value)) {
      close();
      return;
    }
    // The box's own checks first, on the box, the way a form's are.
    const checked = Object.values(refusals(fields, held()))[0];
    if (checked) {
      setRefused(checked);
      return;
    }
    const typed = withDefaults(fields, held())[name()];
    // A page not read again since this box's own save shows what was there
    // before it: typing that again is a change.
    const fresh = !opened.before || props.record.version !== opened.before.version;
    if ((opened.before && same(typed, opened.value)) || (fresh && same(typed, current()))) {
      close();
      return;
    }
    // The same value still: another field of the record may have moved on,
    // often by this person's own last correction, and that is no conflict.
    const version = fresh && same(current(), opened.shown) ? props.record.version : opened.version;
    if (tried && same(typed, tried.value) && tried.version === version) return;
    sending = true;
    asked = false;
    setSaving(true);
    const mine = turn;
    let saved: Awaited<ReturnType<RenderContext["correct"]>>;
    try {
      saved = await props.ctx.correct(props.update, {
        id: props.record.id,
        version,
        // An emptied box clears the value (contract rule 17).
        [name()]: typed === "" || typed === undefined ? null : typed,
      });
    } catch {
      saved = { error: { code: "db.unreachable" } };
    } finally {
      sending = false;
      setSaving(false);
    }
    if (closing || mine !== turn) return;
    if (saved.error) {
      tried = { value: typed, version };
      setRefused(saved.error);
      return;
    }
    const now = props.record.version;
    const read = saved.version === undefined ? now !== version : now === saved.version;
    opened = {
      value: typed,
      shown: read ? current() : typed,
      version: saved.version ?? now,
      before: { version },
    };
    tried = null;
    // The reread preserves live editors. Close only the draft we sent.
    const settled = Object.keys(refusals(fields, held())).length === 0;
    if (settled && same(typed, withDefaults(fields, held())[name()])) close();
    else if (asked) void save();
  }

  return (
    <Show
      when={open()}
      fallback={
        <Show
          when={props.row.format === "html"}
          fallback={
            <Show
              when={cell(props.row, props.record, props.ctx).href}
              fallback={
                <button
                  type="button"
                  class="-mx-1.5 block w-[calc(100%+0.75rem)] cursor-text rounded-md px-1.5 text-start hover:bg-xl-field focus-visible:bg-xl-field"
                  title={props.ctx.t("detail.correct", { field: props.ctx.t(props.row.label) })}
                  onClick={() => begin()}
                >
                  <Said row={props.row} record={props.record} ctx={props.ctx} plain />
                </button>
              }
            >
          {/* A telephone number is also a call, or a chat, and an address a
              page, beside the box that corrects it (Yerly's specs 025 and
              034): a link may not sit inside the button. */}
          {(href) => (
            <div class="-ms-1.5 flex items-center gap-1">
              <button
                type="button"
                class="min-w-0 flex-1 cursor-text rounded-md px-1.5 text-start hover:bg-xl-field focus-visible:bg-xl-field"
                title={props.ctx.t("detail.correct", { field: props.ctx.t(props.row.label) })}
                onClick={() => begin()}
              >
                <Said row={props.row} record={props.record} ctx={props.ctx} plain />
              </button>
              <a
                href={href()}
                target="_blank"
                rel="noopener noreferrer"
                class="xl-icon-button size-8 shrink-0"
                aria-label={props.ctx.t(linkWord(props.row.format))}
                title={props.ctx.t(linkWord(props.row.format))}
              >
                <Icon name={props.row.format === "whatsapp" ? "message-circle" : "link"} class="size-4" />
              </a>
            </div>
          )}
            </Show>
          }
        >
          {/* Not a button: the cleaned HTML may hold a link, and a link may
              not sit in a button. A press on the words opens the editor; a
              press on a link follows the link. */}
          <div
            role="button"
            tabindex={0}
            class="-mx-1.5 block w-[calc(100%+0.75rem)] cursor-text rounded-md px-1.5 text-start hover:bg-xl-field focus-visible:bg-xl-field"
            title={props.ctx.t("detail.correct", { field: props.ctx.t(props.row.label) })}
            onClick={(event) => {
              const target = event.target;
              if (target instanceof Element && target.closest("a")) return;
              begin();
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                begin();
              }
            }}
          >
            <Said row={props.row} record={props.record} ctx={props.ctx} />
          </div>
        </Show>
      }
    >
      <div
        ref={(element) => (area = element)}
        class="flex flex-col gap-2 py-0.5"
        aria-busy={saving() ? "true" : undefined}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            close();
            return;
          }
          // Several lines, and rich text, take Enter as a new line; Ctrl or
          // Cmd with it saves.
          const target = event.target;
          const lines =
            target instanceof HTMLTextAreaElement ||
            (target instanceof HTMLElement && target.isContentEditable);
          if (event.key === "Enter" && (!lines || event.ctrlKey || event.metaKey)) {
            event.preventDefault();
            // An IME confirming Enter is not a save; Safari reports 229.
            if (event.isComposing || event.keyCode === 229) return;
            void save();
          }
        }}
        onFocusOut={(event) => {
          // Leaving the box, not moving inside it: a picker's list and the
          // search beside it are one box.
          const next = event.relatedTarget;
          if (next instanceof Node && area?.contains(next)) return;
          // Nor is a dialog that opened by itself and took the cursor: it
          // gives it back, and half a number is not saved meanwhile.
          const dialog = next instanceof Element ? next.closest("[role=dialog]") : null;
          if (dialog && !dialog.contains(area ?? null)) return;
          void save();
        }}
      >
        <Field component={box()} ctx={local} />
        <Show when={refused()?.field === "version"}>
          <button type="button" class="xl-button self-start" onClick={() => props.ctx.again()}>
            {props.ctx.t("detail.read_again")}
          </button>
        </Show>
      </div>
    </Show>
  );
}

export { Detail };
