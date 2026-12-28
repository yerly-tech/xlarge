// One record read, its values corrected in place. Moved out of renderer.tsx (spec 213, 1D).
//
// A box corrected in place, from its opening to its closing, is one `Draft`:
//
//   state   | typed in | Enter                    | left                     | Escape | answer: saved                | answer: refused, or none came
//   --------|----------|--------------------------|--------------------------|--------|------------------------------|------------------------------
//   at rest | typed    | closed                   | closed                   | closed | -                            | -
//   typed   | typed    | sending                  | sending, unless this was | closed | -                            | -
//           |          |                          | just answered            |        |                              |
//   sending | sending  | what stands there now is | the same as Enter        | closed | closed when it holds what    | typed, with the reason said;
//           |          | sent next, when it is    |                          |        | was sent; else typed, and    | what was asked for next is
//           |          | not what is being sent   |                          |        | what was asked for next goes | sent all the same
//
// An answer finds its own `Draft` or nothing: a box closed, or closed and
// opened again, is not the one that was sent.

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

/** One opening of a box. `value` and `version` are what the person changes:
 *  the record's when it opened, for the screen is read again under it, and
 *  after a save of its own what that save made. `shown` is how the page writes
 *  that value. */
type Draft = {
  value: unknown;
  shown: unknown;
  version: unknown;
  /** The version the page showed until this box's own last save. */
  before?: { version: unknown };
  /** What is on its way. The box is sending while there is one. */
  sent?: Record<string, unknown>;
  /** What stood there when it was asked to save again meanwhile. */
  next?: Record<string, unknown>;
  /** What was last sent and not saved. */
  tried?: { value: unknown; version: unknown };
};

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
 * stays open and goes on from what was saved. The states are at the top of this
 * file.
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
  // The open box. Kept beside the signals and read by the event handlers: a box
  // taken out of the page gives up its focus on the way out, and that is not
  // the person leaving it.
  let draft: Draft | null = null;
  let area: HTMLDivElement | undefined;
  // Drawn again from other controls, the box goes: that is no leaving either.
  onCleanup(() => {
    draft = null;
  });

  const box = (): Component => ({
    id: `${props.row.field}.edit`,
    componentType: "Field",
    properties: { ...edit(), field: name(), label: props.row.label, bare: true },
  });
  // The files of this row's own draft (`files.ts`), which go with it.
  const files = props.ctx.files.apart({
    draft: held,
    setDraft: (field, value) => setHeld({ ...held(), [field]: value }),
    mark: (_, refusal) => setRefused(refusal),
  });
  onCleanup(() => files.clear());
  const isFile = () => edit().input === "file";
  // The box is off while its file goes up, and a box that is switched off drops
  // the focus with nobody having left it. The row holds it meanwhile; somebody
  // who did leave has their file saved when it arrives.
  const takeFile: typeof files.take = async (...chosen) => {
    area?.focus();
    const became = await files.take(...chosen);
    if (became === "dropped") return became;
    // A file that did not arrive changes nothing: the record keeps its value.
    if (became === "refused") setHeld({ [name()]: current() });
    if (area?.contains(document.activeElement)) enter();
    else if (became === "held") void save();
    return became;
  };
  // A form's box with a draft and a refusal of its own: what is typed here is
  // nobody else's, and a refusal is this value's.
  const local: RenderContext = {
    ...props.ctx,
    draft: held,
    setDraft: (field, typed) => {
      props.ctx.began();
      setHeld(typedInto(held(), field, typed));
    },
    errors: () => {
      const said = refused();
      return said ? { [name()]: said } : {};
    },
    refuse: (errors) => setRefused(Object.values(errors)[0] ?? null),
    files: { ...files, take: takeFile },
  };
  const current = () => props.record[name()];
  const same = (one: unknown, other: unknown) => String(one ?? "") === String(other ?? "");

  function begin(): void {
    const component = box();
    draft = { value: current(), shown: current(), version: props.record.version };
    props.ctx.began();
    setHeld({ [draftKey(component)]: draft.value });
    setRefused(null);
    setSaving(false);
    setOpen(true);
    // The box has the cursor at once, as a dialog's first box has.
    queueMicrotask(enter);
  }

  function enter(): void {
    area?.querySelector<HTMLElement>(
      "input:not([type=hidden]), select, textarea, [contenteditable]",
    )?.focus();
  }

  function close(): void {
    // The keyboard goes back to the value, unless it already went elsewhere.
    const place = area?.contains(document.activeElement) ? area.parentElement : null;
    draft = null;
    files.clear();
    setOpen(false);
    setRefused(null);
    queueMicrotask(() => place?.querySelector<HTMLElement>("button, [role=button]")?.focus());
  }

  /** Save what `text` holds, which is what the box held when it was asked. */
  async function save(text = held(), leaving = false): Promise<void> {
    const mine = draft;
    if (!mine || files.waiting()) return;
    const fields = [box()];
    const key = draftKey(fields[0]!);
    if (mine.sent) {
      mine.next = same(text[key], mine.sent[key]) ? undefined : text;
      return;
    }
    // Closed only on what was asked about: what was typed since stays.
    const done = () => {
      if (same(held()[key], text[key])) close();
    };
    // Nothing typed, or typed back to what it was.
    if (!mine.before && same(text[key], mine.value)) return done();
    // The box's own checks first, on the box, the way a form's are.
    const checked = Object.values(refusals(fields, text))[0];
    if (checked) {
      setRefused(checked);
      return;
    }
    const typed = withDefaults(fields, text)[name()];
    // A page not read again since this box's own save shows what was there
    // before it: typing that again is a change.
    const fresh = !mine.before || props.record.version !== mine.before.version;
    if ((mine.before && same(typed, mine.value)) || (fresh && same(typed, current()))) return done();
    // The same value still: another field of the record may have moved on,
    // often by this person's own last correction, and that is no conflict.
    const version = fresh && same(current(), mine.shown) ? props.record.version : props.ctx.since(props.record.id, mine.version);
    // Enter asks again, whatever came of it before. Leaving says it once.
    if (leaving && mine.tried && same(typed, mine.tried.value) && mine.tried.version === version) return;
    mine.sent = text;
    setSaving(true);
    const saved = await props.ctx
      .correct(props.update, {
        id: props.record.id,
        version,
        // An emptied box clears the value (contract rule 17).
        [name()]: typed === "" || typed === undefined ? null : typed,
      })
      .catch((): Awaited<ReturnType<RenderContext["correct"]>> => ({ error: { code: "db.unreachable" } }));
    if (draft !== mine) return;
    const next = mine.next;
    mine.sent = mine.next = undefined;
    setSaving(false);
    setRefused(saved.error ?? null);
    if (saved.error) {
      mine.tried = { value: typed, version };
    } else {
      const now = props.record.version;
      const read = saved.version === undefined ? now !== version : now === saved.version;
      mine.value = typed;
      mine.shown = read ? current() : typed;
      mine.version = saved.version ?? now;
      mine.before = { version };
      mine.tried = undefined;
    }
    if (next) return save(next);
    if (!saved.error) done();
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
        tabindex={isFile() ? -1 : undefined}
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
          // The browser's own window of files takes the focus from the page,
          // and the box keeps it in the page.
          if (isFile() && area?.contains(document.activeElement)) return;
          // Nor is a dialog that opened by itself and took the cursor: it
          // gives it back, and half a number is not saved meanwhile.
          const dialog = next instanceof Element ? next.closest("[role=dialog]") : null;
          if (dialog && !dialog.contains(area ?? null)) return;
          void save(held(), true);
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
