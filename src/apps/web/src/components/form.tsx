// A form, its matrix and variants, the signature from this computer, and a form in steps.
// Moved out of renderer.tsx (spec 213, 1D).

import { listKey } from "../list-answer";
import { createEffect, createMemo, createSignal, createUniqueId, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { atPath, type AppError, type Component } from "../protocol";
import { draftKey, figureIn, refusals, startsItself, typedInto, withDefaults } from "../checks";
import { refusalText } from "../i18n";
import { GRID } from "../drafts";
import { onceFree, typingIn } from "../typing";
import { Icon } from "../icons";
import { serverOrigin } from "../door";
import { token } from "../session";
import { privacyNotice } from "../notice";
import { FormFooter } from "../form_footer";
import { flightGuard } from "../flight";
import {
  type RenderContext,
  fieldsUnder,
  consentHeld,
  PUBLIC_ADDRESS,
  asksForAPerson,
  passes,
  value,
  readAt,
  Asking,
  Render,
} from "../renderer";
import { Field, TYPING_PAUSE_MS } from "./field";

/**
 * Pair with the program on this computer, ask the server for the digest,
 * have the program sign it, and only then send the signature. A failure to
 * reach the program is the screen's own "no card" sentence. The pairing
 * code is not sent.
 */
async function pairOnThisComputer(ctx: RenderContext, component: Component, path: string): Promise<void> {
  const sign = atPath(ctx.model(), path);
  const data = sign !== null && typeof sign === "object" ? (sign as Record<string, unknown>) : {};
  const helper = typeof data.helper === "string" ? data.helper.replace(/\/$/, "") : "";
  const documentName = typeof data.documentName === "string" ? data.documentName : "";
  const digestAction = typeof data.digestAction === "string" ? data.digestAction : "";
  const noCard = typeof data.noCard === "string" && data.noCard !== "" ? data.noCard : "shell.failed";
  const subject = ctx.about();
  const id =
    subject !== null && typeof subject === "object" && "id" in subject
      ? String((subject as Record<string, unknown>).id ?? "")
      : "";
  const code = String(ctx.draft().code ?? "");
  const session = token();
  const current = () => session === token() && ctx.about() === subject;
  const submit = String(component.properties?.submit ?? "");
  const tellCard = () => { if (current()) ctx.tell({ code: noCard }); };
  ctx.setBusy(true);
  try {
    if (helper === "" || digestAction === "" || id === "") {
      tellCard();
      return;
    }
    const taken = await signatureFromCard(helper, code, documentName, digestAction, id, ctx, tellCard, current);
    if (!taken || !current()) return;
    await ctx.send(submit, { id, signature: taken.signature, certificate: taken.certificate });
  } finally {
    if (current()) ctx.setBusy(false);
  }
}

/** The signature the program on this computer made, or nothing when it did
 *  not answer or the server refused the certificate. */
async function signatureFromCard(
  helper: string,
  code: string,
  documentName: string,
  digestAction: string,
  id: string,
  ctx: RenderContext,
  tellCard: () => void,
  current: () => boolean,
): Promise<{ signature: string; certificate: string } | null> {
  try {
    const paired = await fetch(`${helper}/pair`, {
      method: "POST",
      credentials: "omit",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ code }),
    });
    if (!paired.ok) {
      tellCard();
      return null;
    }
    const token = stringField(await paired.json(), "token");
    if (token === "") {
      tellCard();
      return null;
    }
    const certResponse = await fetch(`${helper}/certificate`, {
      credentials: "omit",
      headers: { authorization: `Bearer ${token}` },
    });
    if (!certResponse.ok) {
      tellCard();
      return null;
    }
    const certificate = stringField(await certResponse.json(), "certificate");
    if (certificate === "") {
      tellCard();
      return null;
    }
    if (!current()) return null;
    const asked = await ctx.ask(digestAction, { id, certificate });
    if (!current()) return null;
    if (asked.refused) {
      ctx.tell(asked.refused);
      return null;
    }
    const digest = typeof asked.answer?.digest === "string" ? asked.answer.digest : "";
    if (digest === "") {
      tellCard();
      return null;
    }
    const signed = await fetch(`${helper}/sign`, {
      method: "POST",
      credentials: "omit",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify({ document_name: documentName, digest }),
    });
    if (!signed.ok) {
      tellCard();
      return null;
    }
    const signature = stringField(await signed.json(), "signature");
    if (signature === "") {
      tellCard();
      return null;
    }
    return { signature, certificate };
  } catch {
    tellCard();
    return null;
  }
}

type MatrixValue = { id: string; label: string };
type MatrixAxis = { name: string; values: MatrixValue[] };
type MatrixGrid = { rows: MatrixAxis; columns: MatrixAxis };
/** `figure` is the quantity read in the language it was typed in. */
type MatrixCell = { values: string[]; qty: string; figure: ReturnType<typeof figureIn> };

/** The two axes a matrix read answered with, or nothing it cannot draw. */
function matrixOf(answer: Record<string, unknown> | undefined): MatrixGrid | null {
  if (!answer) return null;
  const axis = (raw: unknown): MatrixAxis | null => {
    if (typeof raw !== "object" || raw === null) return null;
    const body = raw as { name?: unknown; values?: unknown };
    if (typeof body.name !== "string" || !Array.isArray(body.values)) return null;
    const values: MatrixValue[] = [];
    for (const entry of body.values) {
      if (typeof entry !== "object" || entry === null) continue;
      const value = entry as { id?: unknown; label?: unknown };
      if (typeof value.id === "string" && value.id !== "" && typeof value.label === "string") {
        values.push({ id: value.id, label: value.label });
      }
    }
    return values.length > 0 ? { name: body.name, values } : null;
  };
  const rows = axis(answer.rows);
  const columns = axis(answer.columns);
  return rows && columns ? { rows, columns } : null;
}

/** The quantities a grid is holding, empty cells left out. */
function cellsOf(grid: MatrixGrid, qty: Record<string, unknown>): MatrixCell[] {
  const cells: MatrixCell[] = [];
  for (const row of grid.rows.values) {
    for (const column of grid.columns.values) {
      const key = `${row.id}|${column.id}`;
      const amount = String(qty[key] ?? "").trim();
      if (amount === "" || amount === "0") continue;
      cells.push({ values: [row.id, column.id], qty: amount, figure: figureIn(qty, key, "decimal") });
    }
  }
  return cells;
}

/** The server reads decimals and checks their range. Its index counts
 *  only cells that were sent, including zeroes it may subsequently skip. */
function refusedCell(cells: MatrixCell[], error: AppError): string | undefined {
  const named = /^cells[.[](\d+)/.exec(error.field ?? "")?.[1];
  const at = named === undefined ? (cells.length === 1 ? cells[0] : undefined) : cells[Number(named)];
  return at?.values.join("|");
}

let nextGridId = 0;

/**
 * A product's two attributes, quantities typed at once (spec 187). The form
 * names the read and the product box. Choosing a product asks that read; each
 * cell is one combination, and empty cells are not sent.
 */
function MatrixEntry(props: {
  ctx: RenderContext;
  action: string;
  field: string;
  onCells: (cells: MatrixCell[]) => void;
}): JSX.Element {
  // An effect callback has no owner. The words are fixed for this form.
  const asked = untrack(() => ({
    action: props.action,
    field: props.field,
    report: props.onCells,
  }));
  // The product alone. The draft is one signal, and an effect runs again
  // whenever that signal is written, even when this value is the same one.
  // Choosing the buying VAT was wiping the quantities just typed.
  const sku = createMemo(() => String(props.ctx.draft()[asked.field] ?? "").trim());
  const [grid, setGrid] = createSignal<MatrixGrid | null>(null);
  const [qty, setQty] = createSignal<Record<string, unknown>>({});
  // The refusal of what was sent, and its cell. Typing in the grid ends it.
  const [refused, setRefused] = createSignal<{ error: AppError; cell?: string } | null>(null);
  const refusedId = `xl-grid-${++nextGridId}`;
  const cellName = (cell: string | undefined) => {
    const [row, column] = cell?.split("|") ?? [];
    const named = (axis: MatrixAxis | undefined, id: string | undefined) => axis?.values.find((one) => one.id === id)?.label;
    return cell === undefined ? "" : `${named(grid()?.rows, row)} ${named(grid()?.columns, column)}: `;
  };
  createEffect(
    () => props.ctx.errors()[GRID],
    (error) => {
      // What was sent, as it stands now: only the refusal is followed.
      const cell = untrack(() => {
        const shown = grid();
        return error && shown ? refusedCell(cellsOf(shown, qty()), error) : undefined;
      });
      setRefused(error ? { error, cell } : null);
      if (cell === undefined) return;
      requestAnimationFrame(() => {
        if (!typingIn()) document.getElementById(`${refusedId}-${cell}`)?.focus();
      });
    },
  );
  createEffect(
    () => sku(),
    (product) => {
      setGrid(null);
      setQty({});
      asked.report([]);
      if (product === "") return;
      let gone = false;
      const timer = setTimeout(() => {
        void props.ctx.ask(asked.action, { product }).then(({ answer, refused }) => {
          if (gone) return;
          if (refused) {
            props.ctx.tell(refused);
            return;
          }
          setGrid(matrixOf(answer));
        });
      }, TYPING_PAUSE_MS);
      return () => {
        gone = true;
        clearTimeout(timer);
      };
    },
  );
  return (
    <>
    <Show when={grid()}>
      {(shown) => (
        <div class="overflow-x-auto">
          <table class="w-full border-collapse text-sm">
            <caption class="sr-only">
              {shown().rows.name} / {shown().columns.name}
            </caption>
            <thead>
              <tr>
                <th class="p-2 text-start text-xl-muted">{shown().rows.name}</th>
                <For each={shown().columns.values}>
                  {(column) => <th class="p-2 text-start text-xl-muted">{column.label}</th>}
                </For>
              </tr>
            </thead>
            <tbody>
              <For each={shown().rows.values}>
                {(row) => (
                  <tr>
                    <th class="p-2 text-start font-medium">{row.label}</th>
                    <For each={shown().columns.values}>
                      {(column) => {
                        const key = `${row.id}|${column.id}`;
                        return (
                          <td class="p-2">
                            <input
                              id={`${refusedId}-${key}`}
                              type="text"
                              inputmode="decimal"
                              class="xl-input w-20"
                              aria-invalid={refused()?.cell === key ? "true" : undefined}
                              aria-describedby={refused()?.cell === key ? refusedId : undefined}
                              aria-label={`${row.label} ${column.label}`}
                              value={String(qty()[key] ?? "")}
                              onInput={(event) => {
                                const next = typedInto(qty(), key, event.currentTarget.value);
                                setQty(next);
                                setRefused(null);
                                const current = grid();
                                if (current) asked.report(cellsOf(current, next));
                              }}
                            />
                          </td>
                        );
                      }}
                    </For>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      )}
    </Show>
    <Show when={refused()}>
      {(said) => (
        <p id={refusedId} role="alert" class="xl-field-error">
          {cellName(said().cell)}
          {refusalText(said().error.code, said().error.params)}
        </p>
      )}
    </Show>
    </>
  );
}

/** Why the form does not go yet, in words beside the button that is off. */
function waitsFor(ctx: RenderContext): string {
  return ctx.files.waiting() ? ctx.t("file.wait_for_it") : "";
}

function stringField(body: unknown, key: string): string {
  if (body === null || typeof body !== "object") return "";
  const value = (body as Record<string, unknown>)[key];
  return typeof value === "string" ? value : "";
}

type VariantRow = { code: string; label: string };

/** Rows a variant read, or the refusal that carries them, named. */
function variantRows(value: unknown): VariantRow[] {
  if (!Array.isArray(value)) return [];
  const rows: VariantRow[] = [];
  for (const row of value) {
    if (typeof row !== "object" || row === null) continue;
    const code = (row as { code?: unknown }).code;
    const label = (row as { label?: unknown }).label;
    if (typeof code === "string" && code !== "" && typeof label === "string") {
      rows.push({ code, label });
    }
  }
  return rows;
}

/**
 * A form's variant picker (spec 187). A surface field cannot list one
 * product's variants, because they depend on the code just typed. The form
 * names the read, the box, and the words; this asks that read and the person
 * chooses before the line is added. A code that is already one variant
 * leaves the picker shut.
 */
function TillVariants(props: {
  ctx: RenderContext;
  action: string;
  field: string;
  label: string;
  prompt: string;
  error: string;
  onPick: (code: string) => void;
}): JSX.Element {
  // The caller's expressions compile to a fresh memo on every read. An effect
  // callback has no owner, so reading them there throws
  // PRIMITIVE_IN_EFFECT_CALLBACK and the sale screen fails to draw. The words
  // are fixed for this form; take them once, in this component.
  const asked = untrack(() => ({
    action: props.action,
    field: props.field,
    label: props.label,
    prompt: props.prompt,
    error: props.error,
  }));
  const code = () => String(props.ctx.draft()[asked.field] ?? "").trim();
  const [rows, setRows] = createSignal<VariantRow[]>([]);
  const [chosen, setChosen] = createSignal("");
  createEffect(
    () => code(),
    (typed) => {
      setChosen("");
      props.onPick("");
      if (typed === "") {
        setRows([]);
        return;
      }
      let gone = false;
      const timer = setTimeout(() => {
        void props.ctx.ask(asked.action, { code: typed }).then(({ answer }) => {
          if (gone) return;
          if (answer?.direct === true) {
            setRows([]);
            return;
          }
          setRows(variantRows(answer?.variants));
        });
      }, 250);
      return () => {
        gone = true;
        clearTimeout(timer);
      };
    },
  );
  createEffect(
    () => props.ctx.errors()[asked.field],
    (fault) => {
      if (asked.error === "" || fault?.code !== asked.error) return;
      let parsed: unknown = fault.params?.choices;
      if (typeof parsed === "string") {
        try {
          parsed = JSON.parse(parsed);
        } catch {
          parsed = [];
        }
      }
      const offered = variantRows(parsed);
      if (offered.length > 0) setRows(offered);
    },
  );
  return (
    <Show when={rows().length > 0}>
      <label class="flex flex-col gap-1 text-sm">
        <span class="text-xl-muted">{props.ctx.t(asked.label)}</span>
        <select
          class="xl-input"
          aria-label={props.ctx.t(asked.label)}
          value={chosen()}
          onChange={(event) => {
            const value = event.currentTarget.value;
            setChosen(value);
            props.onPick(value);
          }}
        >
          <option value="">{props.ctx.t(asked.prompt)}</option>
          <For each={rows()}>{(row) => <option value={row.code}>{row.label}</option>}</For>
        </select>
      </label>
    </Show>
  );
}

/** The boxes a form takes from what its screen read: each row of the read is
 *  one `Field`, drawn under the form and sent under the row `name`. A row
 *  without a name is not a box and is left out; a name that repeats is drawn
 *  once, so a read cannot send one value twice. */
function boxesOf(component: Component, ctx: RenderContext): Component[] {
  const path = component.properties?.boxes;
  if (typeof path !== "string" || !path.startsWith("/")) return [];
  const rows = value(path, ctx);
  if (!Array.isArray(rows)) return [];
  const fields: Component[] = [];
  const seen = new Set<string>();
  rows.forEach((raw, at) => {
    if (raw === null || typeof raw !== "object") return;
    const row = raw as Record<string, unknown>;
    const name = typeof row.name === "string" ? row.name : "";
    if (name === "" || seen.has(name)) return;
    seen.add(name);
    const properties: Record<string, unknown> = {
      field: name,
      label: typeof row.label === "string" ? row.label : name,
      input: typeof row.input === "string" ? row.input : "text",
    };
    if (typeof row.example === "string") properties.example = row.example;
    if (Array.isArray(row.checks)) {
      properties.checks = row.checks.filter((check) => typeof check === "string");
    }
    fields.push({ id: component.id + "__box_" + String(at), componentType: "Field", properties });
  });
  return fields;
}

/**
 * A form on its way: its boxes hold still until the answer. What was typed
 * into them after the press was in nobody's save, and the next screen threw it
 * away. A held box loses the cursor, so it is given back afterwards, unless a
 * refusal or the next screen has put it somewhere already.
 */
function untilAnswered<T>(hold: (held: boolean) => void, work: () => Promise<T>, from = document.activeElement): Promise<T> {
  hold(true);
  return work().finally(() => {
    hold(false);
    requestAnimationFrame(() => {
      if (document.activeElement === document.body && from instanceof HTMLElement) from.focus();
    });
  });
}

/** The boxes that are held, and the word for it to whoever reads by ear. The
 *  word is outside them: what is busy or disabled is not read out. */
function Held(props: { while: boolean; t: RenderContext["t"]; children: JSX.Element }): JSX.Element {
  return (
    <>
      <fieldset class="xl-form-boxes" disabled={props.while}>
        {props.children}
      </fieldset>
      <span class="sr-only" aria-live="polite">
        {props.while ? props.t("file.on_its_way") : ""}
      </span>
    </>
  );
}

/**
 * A form. In a dialog it has a cancel beside its save, and closes itself once
 * the save went through — unless the answer is part of what it shows, like a
 * portal link that is shown once and must not vanish with the dialog.
 */
function Form(props: {
  component: Component;
  ctx: RenderContext;
  onDone?: () => void;
  onCancel?: () => void;
}): JSX.Element {
  const p = () => props.component.properties ?? {};
  const kids = () => props.ctx.childrenOf(props.component.id);
  // The boxes a read lists for this form, beside the children the surface
  // wrote. Both are checked and sent: a read box is a Field like any other.
  const boxes = createMemo(() => boxesOf(props.component, props.ctx));
  const allFields = () => [...fieldsUnder(props.component.id, props.ctx), ...boxes()];
  // An action that asks to be confirmed — throwing a sample away, taking
  // an authorisation back — is asked about here before it is sent. The
  // registry has always said which ones; the web sent them on one press
  // (the phase-3 audit).
  const [asking, setAsking] = createSignal(false);
  // A second submit while the first write is in flight is ignored.
  const [sending, setSending] = createSignal(false);
  const once = flightGuard();
  // A repeat submit answers a count warning only for unchanged goods.
  let warned: string | undefined;
  // Where the person was when they sent it, before the question it may ask.
  let from: Element | null = null;
  // The variant chosen on a till line. The product box still holds the code
  // that was typed or scanned; this replaces it only as the line is sent.
  const [pickedVariant, setPickedVariant] = createSignal("");
  // Quantities typed on a product's grid. Empty cells are already left out.
  const [matrixCells, setMatrixCells] = createSignal<MatrixCell[]>([]);
  // The version the record had when somebody began to type here. The screen
  // is read again under a form as well, and what was typed over an older
  // record is sent as that, so a colleague's change is said and not undone.
  const typing = createMemo(() => allFields().some((field) => props.ctx.draft()[draftKey(field)] !== undefined));
  let readThen: Record<string, unknown> | null = null;
  createEffect(
    () => (typing() ? untrack(() => readAt(p(), props.ctx)) : null),
    (at) => {
      readThen = at;
    },
  );
  /** The version after this person's own writes since: no conflict of theirs. */
  const ownWrites = (at: Record<string, unknown>) =>
    "version" in at ? { version: props.ctx.since((props.ctx.about() as { id?: unknown } | null)?.id, at.version) } : {};
  // One memo. Read in the button's markup, the same question was compiled
  // into a new memo on every pass and the footer was drawn again.
  const noticeShown = createMemo(
    () =>
      PUBLIC_ADDRESS.includes(String(p().submit)) &&
      asksForAPerson(allFields()) &&
      privacyNotice() !== "",
  );
  return (
    <form
      class="flex flex-col gap-4"
      // The field's own checks answer instead of the browser's, in the
      // reader's language and on the box (`checks.ts`).
      novalidate
      onSubmit={(event) => {
        event.preventDefault();
        // The button is off while a file is on its way, and a button is not
        // the only way a form is told to go: a question asked before the file
        // was chosen is still answered with a press of its own.
        if (props.ctx.busy()) return;
        if (!asking()) from = document.activeElement;
        const fields = allFields();
        if (!passes(fields, props.ctx)) return;
        if (p().confirm && !asking()) {
          setAsking(true);
          return;
        }
        setAsking(false);
        // A form that pairs with a program on this computer (the local
        // signer) does that before it sends. The path names the screen data
        // that says where the program is. The pairing code stays here.
        // One read: a second call of `p()` is a new value and stays unknown.
        const pairPath = p().pair;
        if (typeof pairPath === "string") {
          void once(() =>
            untilAnswered(setSending, () => pairOnThisComputer(props.ctx, props.component, pairPath), from),
          );
          return;
        }
        // A form that filters a list on this screen asks the list again with
        // what it holds, rather than sending anything anywhere (spec 008).
        const filters = p().filters;
        if (typeof filters === "string") {
          const table = props.ctx.find(filters);
          const tp = table?.properties ?? {};
          if (typeof tp.searchAction === "string") {
            const held = withDefaults(fields, props.ctx.draft(), props.ctx.model());
            const asked: Record<string, unknown> = { ...((tp.searchInput as Record<string, unknown>) ?? {}) };
            for (const [name, given] of Object.entries(held)) {
              if (given !== undefined && given !== null && given !== "") asked[name] = given;
            }
            // An emptied start is the server's again, and shows its day.
            for (const field of fields) {
              const key = draftKey(field);
              if (startsItself(field) && props.ctx.draft()[key] === "") props.ctx.setDraft(key, undefined);
            }
            props.ctx.narrow(listKey(String(tp.rows ?? "")), tp.searchAction, asked);
          }
          return;
        }
        // What the boxes show is what is sent, defaults included
        // (`checks.ts`). Where a save leads is written in the screen, not
        // here.
        // What the boxes show, and what this screen is about. A form on
        // a screen opened about one record — "where has this sample gone
        // now" — acts on that record without asking the person to name it
        // a second time; what was typed wins, so a box called `id` is
        // still the person's answer.
        const subject = props.ctx.about();
        const explicit = p().context;
        const given =
          explicit != null && typeof explicit === "object" && !Array.isArray(explicit)
            ? Object.fromEntries(
                Object.entries(explicit).map(([key, raw]) => [key, value(raw, props.ctx)]),
              )
            : {};
        const answers = withDefaults(fields, props.ctx.draft(), props.ctx.model());
        // Some actions take one value per row, in read order. Pack the
        // checked, localised values, keeping a place even for an empty box.
        const boxesField = p().boxesField;
        if (typeof boxesField === "string" && boxesField !== "") {
          answers[boxesField] = boxes().map((box) => {
            const key = String(box.properties?.field);
            const answer = answers[key] ?? null;
            delete answers[key];
            return answer;
          });
        }
        const held: Record<string, unknown> = {
          ...given,
          ...(typeof subject === "object" && subject !== null ? subject : {}),
          ...(readThen ? { ...readThen, ...ownWrites(readThen) } : readAt(p(), props.ctx)),
          ...answers,
        };
        // A chosen variant is sold by its own code. The box keeps what was
        // typed, so a second look still shows the product (spec 187).
        const variantFieldRaw = p().variantField;
        const variantField = typeof variantFieldRaw === "string" ? variantFieldRaw : "";
        if (typeof p().variantChoices === "string" && variantField !== "" && pickedVariant() !== "") {
          held[variantField] = pickedVariant();
        }
        if (typeof p().matrix === "string" && p().matrix !== "") {
          const cells = [];
          for (const { values, qty, figure } of matrixCells()) {
            if (figure !== undefined && typeof figure !== "string") {
              props.ctx.refuse({ [GRID]: { ...figure, field: `cells.${cells.length}.qty` } });
              return;
            }
            cells.push({ values, qty: figure ?? qty });
          }
          held.cells = cells;
        }
        const fingerprint = "movedOn" in held ? JSON.stringify(held) : undefined;
        if (fingerprint && warned === fingerprint && props.ctx.errors().movedOn?.code === "stock.check_count") {
          held.countChecked = true;
        }
        warned = undefined;
        const sent = once(() =>
          untilAnswered(
            setSending,
            () => props.ctx.send(String(p().submit), held, p().after as string | undefined, props.component.id),
            from,
          ),
        );
        const done = p().answer ? undefined : props.onDone;
        if (sent) {
          void sent.then((through) => {
            if (!through) {
              if (props.ctx.errors().movedOn?.code === "stock.check_count") warned = fingerprint;
              return;
            }
            // Saved: what is typed next is typed over that.
            readThen = null;
            done?.();
          });
        }
      }}
    >
      {/* Boxes side by side on a wide screen when the form says so: a
          period and its two days (spec 038). Otherwise two columns from
          1024 px, a short field in one and a long one across both, in the
          surface's order (spec 213, 2B; `styles/form.css`). */}
      <Held while={sending()} t={props.ctx.t}>
        <div class={p().row === true ? "grid gap-4 sm:grid-cols-3" : "xl-form-grid"}>
          <For each={kids()}>{(child) => <Render component={child} ctx={props.ctx} />}</For>
          <For each={boxes()}>{(field) => <Field component={field} ctx={props.ctx} />}</For>
        </div>
        <Show when={typeof p().variantChoices === "string" && p().variantChoices !== ""}>
          <TillVariants
            ctx={props.ctx}
            action={String(p().variantChoices)}
            field={typeof p().variantField === "string" && p().variantField !== "" ? String(p().variantField) : "product"}
            label={typeof p().variantLabel === "string" ? String(p().variantLabel) : ""}
            prompt={typeof p().variantPrompt === "string" ? String(p().variantPrompt) : ""}
            error={typeof p().variantError === "string" ? String(p().variantError) : ""}
            onPick={setPickedVariant}
          />
        </Show>
        <Show when={typeof p().matrix === "string" && p().matrix !== ""}>
          <MatrixEntry
            ctx={props.ctx}
            action={String(p().matrix)}
            field={
              typeof p().matrixField === "string" && p().matrixField !== "" ? String(p().matrixField) : "product"
            }
            onCells={setMatrixCells}
          />
        </Show>
      </Held>
      <FormFooter
        label={() => props.ctx.t(String(p().submitLabel ?? "action.save"))}
        // Not while a file is still going up: the box shows the file and
        // the draft does not hold it yet, so a press here refused a box
        // that was visibly filled in — the same lie a shown-but-unsent
        // default used to tell. A required checkbox keeps the button off
        // until it is ticked, and again after it is cleared.
        disabled={() =>
          sending() || props.ctx.busy() || consentHeld(allFields(), props.ctx)
        }
        waits={() => waitsFor(props.ctx)}
        onCancel={props.onCancel}
        cancelLabel={() => props.ctx.t("action.cancel")}
        showNotice={noticeShown}
        notice={privacyNotice}
        noticeLabel={() => props.ctx.t("demo.legal.privacy")}
      />
      <Show when={asking()}>
        <Asking
          ctx={props.ctx}
          label={String(p().submitLabel ?? "action.save")}
          // The form's own submit, now that the person said yes.
          yes="submit"
          onNo={() => setAsking(false)}
        />
      </Show>
      {/* Part of the answer, shown once, where the form says: a portal
          link, whose secret this product keeps only a digest of. A path
          is shown as the whole address a customer would open. */}
      <Show keyed when={p().answer === "oneTimeCode" && props.ctx.answer()?.oneTimeCode}>
        {(code) => {
          const address = () => new URL(String(props.ctx.answer()?.secretLink), serverOrigin()).href;
          const [copied, setCopied] = createSignal(false);
          let output: HTMLOutputElement | undefined;
          return (
            <div class="flex flex-col gap-2" role="status">
              <p>{props.ctx.t("identity.invite_once", { minutes: String(props.ctx.answer()?.minutes) })}</p>
              <output ref={output} class="break-all select-all">{address()} {String(code)}</output>
              <button type="button" class="xl-button" onClick={async () => {
                try {
                  await navigator.clipboard.writeText(address() + "\n" + String(code));
                  setCopied(true);
                } catch {
                  const selection = window.getSelection();
                  if (output) selection?.selectAllChildren(output);
                }
              }}>{props.ctx.t(copied() ? "identity.copied" : "identity.copy_invite")}</button>
            </div>
          );
        }}
      </Show>
      <Show when={p().answer && p().answer !== "oneTimeCode" ? props.ctx.answer()?.[String(p().answer)] : undefined}>
        {(answered) => (
          <div class="flex flex-col gap-1">
            <span class="text-xs text-xl-muted">{props.ctx.t("action.answer_once")}</span>
            <output class="block break-all rounded-lg border border-xl-stroke bg-xl-field p-3 font-mono text-sm">
              {String(answered()).startsWith("/")
                ? new URL(String(answered()), serverOrigin()).href
                : String(answered())}
            </output>
          </div>
        )}
      </Show>
    </form>
  );
}

/** A form in steps. The steps are the children; which one is showing is the
 *  client's business, and the server hears about it only when it is submitted. */
function Wizard(props: { component: Component; ctx: RenderContext }): JSX.Element {
  const p = () => props.component.properties ?? {};
  const steps = createMemo(() => props.ctx.childrenOf(props.component.id));
  const [at, setAt] = createSignal(0);
  const errors = untrack(() => props.ctx.errors);
  const last = () => at() >= steps().length - 1;
  const waitsId = createUniqueId();
  // A second finish while the first write is in flight is ignored.
  const [sending, setSending] = createSignal(false);
  const once = flightGuard();

  /** Which steps hold a box for any of these fields. */
  const holding = (named: string[]) => (step: Component) =>
    fieldsUnder(step.id, props.ctx).some((field) =>
      named.includes(String(field.properties?.field)),
    );

  // The server's refusals walk back to the step that holds the box, exactly as
  // this wizard's own do below: a refusal on a step that is not showing is one
  // nobody reads. The submit button used to look dead — the mark was set on a
  // field that was not in the tree, so `stock.same_place` on `to` drew nothing
  // and pressing again did the same nothing.
  createEffect(
    () => {
      const named = Object.keys(props.ctx.errors());
      if (named.length === 0) return -1;
      // Where the person is when the refusals land, not a subscription: walking
      // again on every step change would pull them back while they read another.
      return untrack(() => {
        const here = steps()[at()];
        if (here && holding(named)(here)) return -1;
        return steps().findIndex(holding(named));
      });
    },
    (step) => {
      // Not from under somebody typing: a refusal waits until they leave.
      if (step < 0) return;
      return onceFree(() => {
        // Whether they still stand, and not a subscription to them.
        if (Object.keys(untrack(errors)).length > 0) setAt(step);
      });
    },
  );

  return (
    <div class="flex flex-col gap-5">
      <ol class="flex flex-wrap items-center gap-2">
        <For each={steps()}>
          {(step, index) => (
            <li class="flex items-center gap-2 text-sm">
              <span
                class={`grid size-7 place-items-center rounded-full text-xs font-semibold ${
                  index() < at()
                    ? "bg-xl-success-tint text-xl-success"
                    : index() === at()
                      ? "bg-xl-blue text-xl-on-blue"
                      : "bg-xl-field text-xl-faint"
                }`}
              >
                <Show when={index() < at()} fallback={index() + 1}>
                  <Icon name="check" class="size-3.5" />
                </Show>
              </span>
              <span class={index() === at() ? "font-semibold text-xl-navy" : "text-xl-muted"}>
                {props.ctx.t(String(step.properties?.title ?? ""))}
              </span>
              <Show when={index() < steps().length - 1}>
                <Icon name="chevron-right" class="size-4 text-xl-faint rtl:-scale-x-100" />
              </Show>
            </li>
          )}
        </For>
      </ol>

      {/* A step is a card in the surface and is drawn without its frame: the
          wizard's own card is the frame. */}
      <Held while={sending()} t={props.ctx.t}>
        <Show when={steps()[at()]} keyed>
          {(step) => (
            <div class="flex flex-col gap-4">
              <For each={props.ctx.childrenOf(step.id)}>
                {(child) => <Render component={child} ctx={props.ctx} />}
              </For>
            </div>
          )}
        </Show>
      </Held>

      <div class="flex gap-2">
        <Show when={at() > 0}>
          <button type="button" class="xl-button" disabled={sending()} onClick={() => setAt(at() - 1)}>
            {props.ctx.t("action.back")}
          </button>
        </Show>
        <Show
          when={last()}
          fallback={
            <button
              type="button"
              class="xl-button xl-button-primary"
              onClick={() => {
                // A step is left only when what it asked for passes its checks.
                // A file on its way is there to its reader, and the finish
                // waits for it; refused, it brings them back to this step.
                const step = steps()[at()];
                const asked = step
                  ? fieldsUnder(step.id, props.ctx).filter(
                      (field) => props.ctx.files.held()[String(field.properties?.field)]?.id !== null,
                    )
                  : [];
                if (!passes(asked, props.ctx)) return;
                setAt(at() + 1);
              }}
            >
              {props.ctx.t("action.next")}
            </button>
          }
        >
          <button
            type="button"
            class="xl-button xl-button-primary"
            disabled={sending() || props.ctx.busy()}
            aria-describedby={waitsFor(props.ctx) ? waitsId : undefined}
            onClick={() => {
              if (props.ctx.busy()) return;
              // Every step's fields, and back to the first step that refuses:
              // a refusal on a step that is not showing is one nobody reads.
              const refused = steps().findIndex(
                (step) => Object.keys(refusals(fieldsUnder(step.id, props.ctx), props.ctx.draft(), props.ctx.model())).length > 0,
              );
              if (refused >= 0) {
                setAt(refused);
                passes(fieldsUnder(steps()[refused]!.id, props.ctx), props.ctx);
                return;
              }
              // Every step's boxes, showing what they show: an untouched
              // control sends its own default (`checks.ts`).
              once(() =>
                untilAnswered(setSending, () =>
                  props.ctx.send(
                    String(p().submit),
                    withDefaults(fieldsUnder(props.component.id, props.ctx), props.ctx.draft(), props.ctx.model()),
                    p().after as string | undefined,
                    props.component.id,
                  ),
                ),
              );
            }}
          >
            {props.ctx.t(String(p().submitLabel ?? "action.save"))}
          </button>
        </Show>
      </div>
      <Show when={last() && waitsFor(props.ctx)}>
        <p id={waitsId} class="text-sm text-xl-muted">
          {waitsFor(props.ctx)}
        </p>
      </Show>
    </div>
  );
}

export { Form, Wizard };
