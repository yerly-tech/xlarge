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
// A file on its way is one more thing it waits for, and nothing is sent
// meanwhile:
//
//   state   | left             | Escape           | the file arrived      | the file was refused, or lost
//   --------|------------------|------------------|-----------------------|---------------------------------
//   waiting | waiting, left    | closed; the file | typed                 | at rest, with the reason said
//           |                  | is forgotten     |                       |
//   waiting, left              |                  | sending               | the same
//
// The `Draft` is the surface's and not the box's (`corrections`). The page is
// read again under it, by a save beside it or by a colleague's, and may be drawn
// from other controls: its row then takes it up where it was. When another
// screen is opened, one that waits for its file or its answer goes on, and
// every other is dropped. What is refused with no box left to say it at is said
// on the page, by the name of its row.
//
// An answer, and a file, finds its own `Draft` or nothing: a box closed, or
// closed and opened again, is not the one that was sent.

import { createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { type AppError, type Component } from "../protocol";
import { draftKey, fieldFigure, refusals, typedInto, withDefaults } from "../checks";
import { asBefore } from "../drafts";
import type { FileShelf } from "../files";
import { Icon } from "../icons";
import { token } from "../session";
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

/** What is written in a box, or sent from it, by the name of its field. */
type Values = Record<string, unknown>;

/** One opening of a box. `value` and `version` are what the person changes:
 *  the record's when it opened, for the screen is read again under it, and
 *  after a save of its own what that save made. `shown` is how the page writes
 *  that value. */
export type Draft = {
  /** The box, and the action that saves what is in it. */
  box: Component;
  update: string;
  /** The session it was opened in: nothing of it is saved in another's. */
  by: string | null;
  /** The record as the page last showed it. */
  record: Values;
  /** The opening choice stays together even when the page or a save moves on. */
  readonly choice?: { value: unknown; label: string };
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
  /** What stands in the box, and what it was refused for. */
  held: () => Values;
  setHeld: (values: Values) => void;
  refused: () => AppError | null;
  setRefused: (refusal: AppError | null) => void;
  saving: () => boolean;
  setSaving: (saving: boolean) => void;
  /** The file in it, on its way or arrived. */
  files: FileShelf;
  /** Where the page draws it. Nowhere, once the page has no such row. */
  at?: HTMLElement;
  /** The person is in it. */
  here: boolean;
  /** Closed: `over` for what comes later, `open` for the page. */
  over: boolean;
  open: () => boolean;
  shut: () => void;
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
  const rows = createMemo<Row[]>((before) => {
    // The rows are the screen's, or — for the fields of the workspace's own
    // (spec 134) — read with the record, at a path into what the screen read.
    const listed = value(p().rows, props.ctx);
    // Read again and still the same row, it is not drawn again.
    const all = asBefore(before ?? [], Array.isArray(listed) ? (listed as Row[]) : [], (row) => row.field);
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
                    <Correctable of={props.component.id} row={row} update={update() ?? ""} record={record()} ctx={props.ctx} />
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
  /** The detail it is a row of. */
  of: string;
  row: Row;
  update: string;
  record: Values;
  ctx: RenderContext;
}): JSX.Element {
  const ctx = untrack(() => props.ctx);
  const edit = () => props.row.edit ?? { input: "text" };
  // What the action calls the value, and so what the box holds.
  const name = () => String(edit().field ?? props.row.field);
  const box = (): Component => ({
    id: `${props.row.field}.edit`,
    componentType: "Field",
    properties: { ...edit(), field: name(), label: props.row.label, bare: true },
  });
  const fieldOf = (mine: Draft) => String(mine.box.properties?.field);
  const isFile = () => edit().input === "file";
  /** What a record holds in a box: of a record chosen from a list, the part
   *  the box sends. */
  const storedIn = (record: Values, asked: Draft["box"]): unknown => {
    const stored = record[String(asked.properties?.field)];
    if (asked.properties?.input === "record" && stored && typeof stored === "object") {
      return (stored as Record<string, unknown>)[String(asked.properties.value)];
    }
    return stored;
  };
  const same = (one: unknown, other: unknown) => String(one ?? "") === String(other ?? "");

  // This row's own, on this screen and about this record.
  const place = () => JSON.stringify([ctx.surface(), props.of, props.row.field, props.record.id]);
  const [draft, setDraft] = createSignal<Draft | null>(untrack(() => ctx.corrections.get(place()) ?? null));
  const drawn = () => {
    const mine = draft();
    return mine?.open() ? mine : null;
  };
  // What the page shows now, for as long as it is this record's page.
  createEffect(
    () => [draft(), props.record, place()] as const,
    ([mine, record, at]) => {
      if (mine && ctx.corrections.get(at) === mine) mine.record = record;
    },
  );

  function begin(): void {
    const component = box();
    const record = props.record;
    const value = storedIn(record, component);
    const displayed = record[props.row.field];
    const label = displayed && typeof displayed === "object"
      ? (displayed as Values)[String(component.properties?.show)]
      : displayed;
    const [held, setHeld] = createSignal<Values>({ [draftKey(component)]: value });
    const [refused, setRefused] = createSignal<AppError | null>(null);
    const [saving, setSaving] = createSignal(false);
    const [open, setOpen] = createSignal(true);
    const mine: Draft = {
      box: component,
      update: props.update,
      by: token(),
      record,
      choice: component.properties?.input === "record" ? { value, label: String(label ?? "") } : undefined,
      value,
      shown: value,
      version: record.version,
      held,
      setHeld,
      refused,
      setRefused,
      saving,
      setSaving,
      files: ctx.files.apart({
        draft: held,
        setDraft: (field, value) => setHeld((current) => ({ ...current, [field]: value })),
        mark: (_, refusal) => (refusal ? refuse(mine, refusal) : setRefused(null)),
      }),
      here: true,
      over: false,
      open,
      shut: () => setOpen(false),
    };
    const at = place();
    ctx.corrections.set(at, mine);
    ctx.began();
    setDraft(mine);
  }

  function enter(mine: Draft): void {
    const found = mine.at?.querySelector<HTMLElement>(
      "input:not([type=hidden]), select, textarea, [contenteditable]",
    );
    found?.focus();
    // A box that is off takes no focus, and its row holds it.
    if (!mine.at?.contains(document.activeElement)) mine.at?.focus();
  }

  /** No longer anybody's: what is on its way for it is forgotten. */
  function drop(mine: Draft): void {
    mine.over = true;
    for (const [at, each] of ctx.corrections) if (each === mine) ctx.corrections.delete(at);
    mine.shut();
  }

  function close(mine: Draft): void {
    // The keyboard goes back to the value, unless it already went elsewhere.
    const place = mine.at?.contains(document.activeElement) ? mine.at.parentElement : null;
    drop(mine);
    queueMicrotask(() => place?.querySelector<HTMLElement>("button, [role=button]")?.focus());
  }

  /** A refusal that came after the asking: at the box, or, with no box left on
   *  the page, on the page itself. */
  function refuse(mine: Draft, refusal: AppError): void {
    mine.setRefused({ ...refusal, late: true });
    if (mine.at || mine.over) return;
    drop(mine);
    // Never to somebody else who signed in here since.
    if (token() === null || token() === mine.by) ctx.notSaved(String(mine.box.properties?.label), refusal);
  }

  // The box is off while its file goes up, and a box that is switched off drops
  // the focus with nobody having left it. The row holds it meanwhile; somebody
  // who did leave has their file saved when it arrives.
  const takeFile = (mine: Draft): FileShelf["take"] => async (...chosen) => {
    ctx.began();
    mine.at?.focus();
    const became = await mine.files.take(...chosen);
    if (became === "dropped" || mine.over) return became;
    // A file that did not arrive changes nothing: the record keeps its value.
    if (became === "refused") mine.setHeld({ [fieldOf(mine)]: storedIn(mine.record, mine.box) });
    if (mine.at?.contains(document.activeElement)) enter(mine);
    else if (became === "held") void save(mine);
    return became;
  };

  // A form's box with a draft and a refusal of its own: what is typed here is
  // nobody else's, and a refusal is this value's.
  const local = (mine: Draft): RenderContext => ({
    ...ctx,
    draft: mine.held,
    setDraft: (field, typed) => {
      ctx.began();
      mine.setHeld(typedInto(mine.held(), field, typed));
    },
    // The saved record may have left the list of new choices. Keep its
    // label only while this box still holds that record.
    draftNames: () =>
      mine.choice && same(mine.held()[fieldOf(mine)], mine.choice.value)
        ? { [fieldOf(mine)]: mine.choice.label }
        : {},
    errors: () => {
      const said = mine.refused();
      return said ? { [fieldOf(mine)]: said } : {};
    },
    refuse: (errors) => mine.setRefused(Object.values(errors)[0] ?? null),
    files: { ...mine.files, take: takeFile(mine) },
  });

  /** Save what `text` holds, which is what the box held when it was asked. */
  async function save(mine: Draft, text = mine.held(), leaving = false): Promise<void> {
    if (mine.over || mine.files.waiting()) return;
    // Its file arrived after the session it was chosen in.
    if (mine.by !== token()) return refuse(mine, { code: "shell.failed" });
    const fields = [mine.box];
    const key = draftKey(mine.box);
    const field = fieldOf(mine);
    if (mine.sent) {
      mine.next = same(text[key], mine.sent[key]) ? undefined : text;
      return;
    }
    // Closed only on what was asked about: what was typed since stays.
    const done = () => {
      if (same(mine.held()[key], text[key])) close(mine);
    };
    // Retyping the stored digits may still need a choice of decimal mark.
    if (!mine.before && same(text[key], mine.value) && typeof fieldFigure(mine.box, text) !== "object") return done();
    // The box's own checks first, on the box, the way a form's are.
    const checked = Object.values(refusals(fields, text))[0];
    if (checked) {
      if (mine.at) mine.setRefused(checked);
      else refuse(mine, checked);
      return;
    }
    const typed = withDefaults(fields, text)[field];
    // A page not read again since this box's own save shows what was there
    // before it: typing that again is a change.
    const fresh = () => !mine.before || mine.record.version !== mine.before.version;
    if ((mine.before && same(typed, mine.value)) || (fresh() && same(typed, storedIn(mine.record, mine.box)))) return done();
    // The same value still: another field of the record may have moved on,
    // often by this person's own last correction, and that is no conflict.
    const over = () =>
      ctx.since(mine.record.id, fresh() && same(storedIn(mine.record, mine.box), mine.shown) ? mine.record.version : mine.version);
    let version = over();
    // Enter asks again, whatever came of it before. Leaving says it once.
    if (leaving && mine.tried && same(typed, mine.tried.value) && mine.tried.version === version) return;
    mine.sent = text;
    mine.setSaving(true);
    const saved = await ctx
      .correct(mine.update, mine.record.id, () => {
        version = over();
        return {
          id: mine.record.id,
          version,
          // An emptied box clears the value (contract rule 17).
          [field]: typed === "" || typed === undefined ? null : typed,
        };
      })
      .catch((): Awaited<ReturnType<RenderContext["correct"]>> => ({ error: { code: "db.unreachable" } }));
    if (mine.over) return;
    const next = mine.next;
    mine.sent = mine.next = undefined;
    mine.setSaving(false);
    if (saved.error) {
      mine.tried = { value: typed, version };
      if (next) mine.setRefused({ ...saved.error, late: true });
      else refuse(mine, saved.error);
    } else {
      mine.setRefused(null);
      const now = mine.record.version;
      const read = saved.version === undefined ? now !== version : now === saved.version;
      mine.value = typed;
      mine.shown = read ? storedIn(mine.record, mine.box) : typed;
      mine.version = saved.version ?? now;
      mine.before = { version };
      mine.tried = undefined;
    }
    if (next) return save(mine, next);
    if (!saved.error) done();
  }

  /** The box on the page: this drawing of it, which may not be the last. */
  function Box(own: { mine: Draft }): JSX.Element {
    const mine = untrack(() => own.mine);
    let area: HTMLDivElement | undefined;
    untrack(() => {
      mine.box = box();
    });
    // The box has the cursor at once, as a dialog's first box has. Drawn again
    // from other controls, it goes and comes back with the person in it. A box taken out of the page gives up its focus on the way
    // out, and that is not the person leaving it.
    if (mine.here) queueMicrotask(() => mine.here && mine.at === area && enter(mine));
    onCleanup(() => {
      if (mine.at === area) mine.at = undefined;
    });
    return (
      <div
        ref={(element) => {
          area = element;
          mine.at = element;
        }}
        tabindex={isFile() ? -1 : undefined}
        class="flex flex-col gap-2 py-0.5"
        aria-busy={mine.saving() ? "true" : undefined}
        onFocusIn={() => {
          mine.here = true;
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            close(mine);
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
            void save(mine);
          }
        }}
        onFocusOut={(event) => {
          if (mine.at !== area) return;
          // Leaving the box, not moving inside it: a picker's list and the
          // search beside it are one box.
          const next = event.relatedTarget;
          if (next instanceof Node && area?.contains(next)) return;
          // The browser's own window of files takes the focus from the page,
          // and the box keeps it in the page.
          if (isFile() && area?.contains(document.activeElement)) return;
          mine.here = false;
          // Nor is a dialog that opened by itself and took the cursor: it
          // gives it back, and half a number is not saved meanwhile.
          const dialog = next instanceof Element ? next.closest("[role=dialog]") : null;
          if (dialog && !dialog.contains(area ?? null)) return;
          void save(mine, mine.held(), true);
        }}
      >
        <Field component={mine.box} ctx={local(mine)} />
        <Show when={mine.refused()?.field === "version"}>
          <button type="button" class="xl-button self-start" onClick={() => ctx.again()}>
            {ctx.t("detail.read_again")}
          </button>
        </Show>
      </div>
    );
  }

  return (
    <Show
      when={drawn()}
      keyed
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
      {(mine) => <Box mine={mine} />}
    </Show>
  );
}

export { Detail };
