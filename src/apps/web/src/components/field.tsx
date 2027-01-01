// A field and the boxes it draws. Moved out of renderer.tsx (spec 213, 1D).

import { createEffect, createMemo, createSignal, onCleanup, untrack } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { atPath, AUTOFILL, MORE, type AppError, type Component } from "../protocol";
import { defaultOf, draftKey } from "../checks";
import { elsewhere, typingIn } from "../typing";
import { Icon } from "../icons";
import { FieldMark } from "../mark";
import { closeCamera, hasCamera, openCamera, readFrom } from "../camera";
import { refusalText, language } from "../i18n";
import { type RenderContext, linkList, LinkedWords, value, labelParams } from "../renderer";

/** The input kinds a field may ask for. Anything else is plain text, because a
 *  screen that asks for something the client does not know must still draw. */
/**
 * The HTML input a catalog `input` is drawn with.
 *
 * A number is deliberately **not** `type="number"`: the browser hands one back
 * as a JavaScript number, which is a float, and rule 13 says an amount is never
 * one. It is a text box with a numeric keyboard instead, and what the person
 * typed reaches the server as the string they typed.
 */
function inputType(asked: unknown): "text" | "email" | "password" | "date" | "datetime-local" {
  switch (asked) {
    case "email":
    case "password":
    case "date":
      return asked;
    // A day and a time with no zone in it (`2026-10-09T14:30`), which the
    // server reads where the workspace is (spec 034).
    case "datetime":
      return "datetime-local";
    default:
      return "text";
  }
}

/** The rows a record picker may offer, from where the server put them. */
function pickable(
  p: Record<string, unknown>,
  ctx: RenderContext,
): Record<string, unknown>[] {
  // The whole action is the key, which is the rule the server fills by.
  //
  // It used to be the module — `uom.list` fills `/uom` — and two pickers on one
  // screen over two lists of the same module then asked for the same place: the
  // server filled it once and both dropdowns showed the first one's rows under
  // the second one's label.
  const from = String(p.from ?? "");
  if (!from) return [];
  return (value(`/${from}`, ctx) as Record<string, unknown>[]) ?? [];
}

/** The keyboard a phone offers, where it can help. A code to be filled is
 *  digits, whatever box it stands in. */
function inputMode(asked: unknown, autofill?: Autofill): "decimal" | "numeric" | undefined {
  if (asked === "decimal" || asked === "money") return "decimal";
  if (asked === "number" || autofill === "one-time-code") return "numeric";
  return undefined;
}

type Autofill = (typeof AUTOFILL)[number];

/**
 * What a password manager may put in the box, as the catalog names it, which
 * is HTML's own `autocomplete` word. A box that names none says nothing, and
 * the browser does what it always did.
 */
function autofillOf(asked: unknown): Autofill | undefined {
  return AUTOFILL.find((known) => known === asked);
}

/**
 * The example a box shows before anything is typed, in the reader's language.
 *
 * Words are a dictionary code (`appointment.example.reason`), as every other
 * word on a screen is; a code, a date or a number is shown as written, because
 * `BAL-01` and `2026-01-15` read the same in every language. About twenty
 * examples were English sentences shown in a Turkish form until spec 007.
 */
function exampleText(example: unknown, ctx: RenderContext): string | undefined {
  if (example === undefined || example === null || example === "") return undefined;
  const text = String(example);
  return /^[a-z][a-z0-9_]*(\.[a-z0-9_]+)+$/.test(text) ? ctx.t(text) : text;
}

/** What the rich-text box holds. An emptied box is nothing, not a leftover `<br>`. */
function htmlOf(box: HTMLElement): string {
  const text = box.textContent ?? "";
  return text.trim() === "" ? "" : box.innerHTML;
}

/**
 * Rich text (spec 178). Bold, italic and a link are the browser's own editing
 * commands. What is stored is cleaned on the server before it is kept and
 * again before it is drawn; this box only edits.
 */
function HtmlBox(props: {
  id: string;
  value: string;
  describedBy?: string;
  required: boolean;
  invalid: boolean;
  ctx: RenderContext;
  onInput: (html: string) => void;
}): JSX.Element {
  let box: HTMLDivElement | undefined;
  // Write the value in only while the person is not typing in it, so the
  // caret stays where they left it. Solid 2 reads the value, then applies it.
  createEffect(
    () => props.value,
    (next) => {
      if (!box || document.activeElement === box) return;
      if (box.innerHTML !== next) box.innerHTML = next;
    },
  );
  const mark = (command: string, argument?: string) => {
    box?.focus();
    document.execCommand(command, false, argument);
    if (box) props.onInput(htmlOf(box));
  };
  return (
    <div class="flex flex-col gap-1.5">
      <div class="flex gap-1">
        <button
          type="button"
          class="xl-button"
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => mark("bold")}
        >
          {props.ctx.t("fields.html.bold")}
        </button>
        <button
          type="button"
          class="xl-button"
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => mark("italic")}
        >
          {props.ctx.t("fields.html.italic")}
        </button>
        <button
          type="button"
          class="xl-button"
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => {
            const href = window.prompt(props.ctx.t("fields.html.link"));
            if (href) mark("createLink", href);
          }}
        >
          {props.ctx.t("fields.html.link")}
        </button>
      </div>
      <div
        ref={(element) => {
          box = element;
        }}
        id={props.id}
        class="xl-input min-h-24 whitespace-pre-wrap"
        contenteditable="true"
        role="textbox"
        aria-multiline="true"
        aria-invalid={props.invalid ? "true" : undefined}
        aria-describedby={props.describedBy}
        aria-required={props.required ? "true" : undefined}
        // A held form holds what the browser knows as boxes; this is a `div`.
        onBeforeInput={(event) => {
          if (box?.closest("fieldset:disabled")) event.preventDefault();
        }}
        onInput={() => {
          if (box) props.onInput(htmlOf(box));
        }}
      />
    </div>
  );
}

/**
 * The catalog inputs this file draws with something other than a plain box.
 *
 * Named once so the plain-box branch is written as "none of these" rather than
 * as "whatever is left", which is how two of them were silently drawn as text.
 */
const SHAPES_OF_THEIR_OWN = ["choice", "record", "records", "flag", "note", "file", "html"] as const;

/** How many rows a picker offers before it offers a box to type into as well.
 *  Three units of measure need no search; a list that goes on does. */
const SEARCH_FROM = 8;

/** How long a person may pause between letters before the list is asked. */
export const TYPING_PAUSE_MS = 250;

/**
 * How much of a two-column form a field takes (spec 213, 2B): one column for
 * a box of one line, a number, a date, a choice, one record or a switch; both
 * for several lines, rich text, several records and a sentence to agree to.
 * Read from the field's own input, which the server already says.
 */
function spanOf(p: Record<string, unknown>): "xl-field-short" | "xl-field-long" {
  const input = p.input;
  if (input === "note" || input === "html" || input === "records") return "xl-field-long";
  if (input === "flag" && linkList(p.links).length > 0) return "xl-field-long";
  return "xl-field-short";
}

/** The mark in front of a refusal, so it is not told by its colour alone.
 *  Lucide's circle-alert, drawn like every other icon here; the words beside
 *  it say what it means. */
function ErrorMark(): JSX.Element {
  return (
    <svg
      class="mt-px size-3.5 shrink-0"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="10" />
      <path d="M12 8v4" />
      <path d="M12 16h.01" />
    </svg>
  );
}

/**
 * A box that takes a file.
 *
 * The bytes go up the moment one is chosen, and what the form sends is the
 * attachment's id. Not at submit: a file that fails to arrive should say so
 * beside the box that asked for it, while the person is still looking at it,
 * rather than as a refusal of the whole form after everything else was filled
 * in. What it holds is kept beside the draft it writes into (`files.ts`), so a
 * box drawn again, on a wizard's step gone back to, still says which file it
 * has, and one whose draft sends something else says none.
 */
function FileBox(props: {
  component: Component;
  ctx: RenderContext;
  id: string;
  describedBy?: string;
  invalid: boolean;
}): JSX.Element {
  const p = () => props.component.properties ?? {};
  const name = () => String(p().field);
  const held = () => props.ctx.files.held()[name()];
  const sending = () => held()?.id === null;
  const file = createMemo(() => held()?.file);
  // The file that arrived, which is what the form would send.
  const carried = () => (sending() ? null : (file()?.name ?? null));
  const fileId = untrack(() => `${props.id}-file`);
  let box: HTMLInputElement | undefined;
  createEffect(
    () => file(),
    (file) => {
      if (!box) return;
      if (!file) {
        // The box shows the name of what was chosen, and it is not attached.
        box.value = "";
        return;
      }
      // A browser fires no change when the file from the same place is chosen
      // again, so a corrected one would never go up. The box is given a copy
      // that came from no place: it still says the name, to the eye and to a
      // screen reader, and any choice is a new one.
      const copy = new DataTransfer();
      copy.items.add(new File([file], file.name, { type: file.type }));
      box.files = copy.files;
    },
  );
  return (
    <div class="flex min-w-0 flex-col">
      <input
        ref={(element) => {
          box = element;
        }}
        id={props.id}
        type="file"
        name={name()}
        class="max-w-full text-sm text-xl-navy file:me-3 file:cursor-pointer file:rounded-lg file:border-0 file:bg-xl-blue-tint file:px-3 file:py-1.5 file:text-sm file:font-semibold file:text-xl-blue"
        accept={p().accept ? String(p().accept) : undefined}
        aria-invalid={props.invalid ? "true" : undefined}
        aria-describedby={[props.describedBy, carried() ? fileId : undefined].filter(Boolean).join(" ") || undefined}
        disabled={sending()}
        onChange={(event) =>
          void props.ctx.files.take(name(), event.currentTarget.files?.[0], String(p().retention))
        }
      />
      {/* Drawn while it is empty too: a screen reader says what changes in
          a status that was already there, not one that appears. */}
      <div role="status" class="min-w-0 text-xs text-xl-muted [overflow-wrap:anywhere]">
        <Show when={sending()}>
          <p class="mt-1.5">{props.ctx.t("file.on_its_way")}</p>
        </Show>
        <Show when={carried()}>
          {(kept) => (
            <p id={fileId} class="mt-1.5">
              {kept()}
            </p>
          )}
        </Show>
      </div>
    </div>
  );
}

/** One id per box on the page. A field's id in its surface is not unique once
 *  two surfaces are open, and the label has to name this box and no other. */
let nextFieldId = 0;

function Field(props: { component: Component; ctx: RenderContext }): JSX.Element {
  const p = () => props.component.properties ?? {};
  // What the box starts at: its default, or what the screen holds where the
  // default points (spec 038).
  const fallback = () => defaultOf(p(), props.ctx.model(), props.ctx.draft());
  const name = () => String(p().field);
  const error = () => props.ctx.errors()[name()];
  const required = () => ((p().checks as string[] | undefined) ?? []).includes("required");
  // Where a picker's rows sit, which is also the name the screen gave their
  // next page: the whole action (`products.list`), the same key `pickable`
  // reads them from. A screen's own list is keyed by its module instead; that
  // difference is the server's and this only follows it.
  const from = () => String(p().from ?? "");
  const hasMore = createMemo(() => atPath(props.ctx.model(), `/${MORE}/${from()}`) != null);
  // What was typed into a picker's search box, and the row that was chosen.
  const [typed, setTyped] = createSignal("");
  const [chosen, setChosen] = createSignal<Record<string, unknown> | null>(null);
  // Places a typed address may be (spec 192): a text box names an action, and
  // stops to ask it after a pause. Nothing is asked before three letters, and
  // no tile or map is loaded — the list is the browser's own.
  const suggest = () => String(p().suggest ?? "");
  const [places, setPlaces] = createSignal<string[]>([]);
  let pause: ReturnType<typeof setTimeout> | undefined;
  let suggesting: ReturnType<typeof setTimeout> | undefined;
  let addressTurn = 0;
  onCleanup(() => {
    addressTurn++;
    clearTimeout(pause);
    clearTimeout(suggesting);
  });
  const typedAddress = (value: string) => {
    const turn = ++addressTurn;
    props.ctx.setDraft(name(), value);
    clearTimeout(suggesting);
    if (!suggest() || value.trim().length < 3) {
      setPlaces([]);
      return;
    }
    suggesting = setTimeout(() => {
      void props.ctx.ask(suggest(), { query: value.trim(), limit: 5 }).then(({ answer }) => {
        if (turn !== addressTurn) return;
        const items = Array.isArray(answer?.items)
          ? (answer.items as Record<string, unknown>[])
          : [];
        setPlaces(
          items
            .map((item) => String(item.displayName ?? ""))
            .filter((place) => place !== ""),
        );
      });
    }, TYPING_PAUSE_MS);
  };
  // A picker whose rows are dictionary codes shows their translation, which
  // the server cannot search; it is a short fixed list and gets no box.
  const searchable = () =>
    p().optionPrefix === undefined &&
    (typed() !== "" || hasMore() || pickable(p(), props.ctx).length > SEARCH_FROM);
  // What the dropdown offers: the rows the list holds now, with the one
  // already chosen kept first. A search replaces the rows, and a chosen row
  // the new ones left out showed "—" while the form still sent it.
  const offered = createMemo(() => {
    const rows = pickable(p(), props.ctx);
    const stored = String(p().value);
    const current = props.ctx.draft()[name()];
    const label = props.ctx.draftNames()[name()];
    // A filled open names a record the first page may not hold. The row is
    // this field's own value and show, so the dropdown can say the name.
    const withNamed =
      p().input === "record" &&
      current != null &&
      String(current) !== "" &&
      label &&
      !rows.some((row) => String(row[stored]) === String(current))
        ? [{ [String(p().show)]: label, [stored]: String(current) }, ...rows]
        : rows;
    const kept = chosen();
    if (!kept || current == null || String(kept[stored]) !== String(current)) return withNamed;
    return [kept, ...withNamed.filter((row) => String(row[stored]) !== String(current))];
  });
  const selectedRecord = () => String(props.ctx.draft()[name()] ?? fallback() ?? "");
  const selectedRecords = () => {
    const held = props.ctx.draft()[name()] ?? fallback();
    return Array.isArray(held) ? held.map(String) : [];
  };

  // The (i) is a button. Put inside the label, it becomes the control the
  // label names, and the box has no name a person can ask for (spec 153).
  // The words name the box; the mark sits beside them.
  const fieldId = `xl-field-${++nextFieldId}`;
  const listId = `${fieldId}-places`;
  const labelId = `${fieldId}-label`;
  const errorId = `${fieldId}-error`;
  const requiredId = `${fieldId}-required`;
  // A refused box says why in words a screen reader reads with it (the
  // accessibility audit), and a required one says so in words: the asterisk
  // is for the eye and is not read (spec 213, 2B). The words are the ones a
  // blank box is refused with; while a refusal shows, it is what is read.
  // The person is taken to it unless they are already typing somewhere else:
  // then it is said under its own box and waits there. So does one that comes
  // late, wherever they went.
  createEffect(error, (refused) => {
    if (!refused) return;
    requestAnimationFrame(() => {
      const field = document.getElementById(fieldId);
      if (error() !== refused || !field?.getClientRects().length) return;
      const typing = typingIn();
      if (typing && typing !== field) return;
      if (refused.late && elsewhere(field)) return;
      if (Object.keys(props.ctx.errors())[0] !== name()) return;
      field.focus({ preventScroll: true });
      field.scrollIntoView({ block: "center" });
    });
  });
  const [filter, setFilter] = createSignal("");
  const options = () => (value(p().optionsAt, props.ctx) as unknown[] | undefined) ?? [];
  function optionLabel(option: unknown): string {
    const prefix = String(p().optionPrefix ?? "");
    if (prefix !== "identity.permission.") return prefix ? props.ctx.t(prefix + String(option)) : String(option);
    const [module, verb] = String(option).split(".");
    const title = (key: string, fallback: string) => {
      const label = props.ctx.t(key);
      return label === key ? fallback.replaceAll("_", " ") : label;
    };
    return title(module + ".module_name", module ?? "") + " — " + title(prefix + verb, verb ?? "");
  }
  const describedBy = () => (error() ? errorId : required() ? requiredId : undefined);
  // A2UI 1.0: a control's accessible name is the visible label, plumbed onto
  // the control (inferred default semantics). A native <select>'s name is
  // otherwise the chosen option, so getByLabel of the field's words misses it.
  const said = () => props.ctx.t(String(p().label), labelParams(p(), props.ctx));
  const linked = () => linkList(p().links);
  const box = (
    <div class={`flex min-w-0 flex-col gap-1.5 ${untrack(() => spanOf(p()))}`}>
      {/* A box opened in place on a detail row (spec 009) has its label
          beside it already; it keeps the name for whoever reads by ear.
          A flag whose label holds links draws that label beside the box,
          and this one stays off so the box is not named twice. */}
      <Show when={!(p().input === "flag" && linked().length > 0)}>
        <span class={`flex items-center gap-1 ${p().bare === true ? "sr-only" : ""}`}>
          {/* A label may take values, as a button's does (spec 129: a survey's
              question is the label of its answer's box). */}
          <label
            id={labelId}
            for={fieldId}
            class={p().bare === true ? "" : "text-sm font-medium text-xl-navy"}
          >
            {said()}
          </label>
          {/* Beside the label, not in it: the label's words stay the box's
              name, and the word below says "required" to whoever reads by ear. */}
          <Show when={required() && p().bare !== true}>
            <span class="xl-required" aria-hidden="true">
              *
            </span>
          </Show>
          <Show when={typeof p().article === "string" && String(p().article) !== ""}>
            <FieldMark article={String(p().article)} />
          </Show>
        </span>
      </Show>
      <Show when={required() && !error()}>
        <span id={requiredId} class="sr-only">
          {props.ctx.t("field.required")}
        </span>
      </Show>
      {/* One branch per shape, side by side rather than nested.
          The nested version had a `fallback` that drew a plain box for
          everything the two inner branches did not claim — so `flag` and
          `note`, both named in the catalog, both fell into it. A `flag` came
          out as a checkbox bound by `value` instead of `checked`, which draws
          unticked whatever its default says and cannot be unticked at all; a
          `note` came out as a one-line box. A shape nobody wrote a branch for
          should look missing, not look like text. */}
      <Show when={SHAPES_OF_THEIR_OWN.every((shape) => p().input !== shape)}>
        <input
          id={fieldId}
          class="xl-input"
          type={inputType(p().input)}
          name={name()}
          autocomplete={autofillOf(p().autofill)}
          inputmode={inputMode(p().input, autofillOf(p().autofill))}
          placeholder={exampleText(p().example, props.ctx)}
          value={String(props.ctx.draft()[name()] ?? fallback() ?? "")}
          list={suggest() ? listId : undefined}
          aria-invalid={error() ? "true" : undefined}
          aria-describedby={describedBy()}
          aria-required={required() ? "true" : undefined}
          onInput={(event) =>
            suggest()
              ? typedAddress(event.currentTarget.value)
              : props.ctx.setDraft(name(), event.currentTarget.value)
          }
        />
        <Show when={suggest()}>
          <datalist id={listId}>
            <For each={places()}>{(place) => <option value={place} />}</For>
          </datalist>
        </Show>
      </Show>
      <Show when={p().input === "note"}>
        {/* Several lines, which is the whole difference between `note` and
            `text` and the reason the catalog has both. */}
        <textarea
          id={fieldId}
          class="xl-input"
          name={name()}
          rows={4}
          placeholder={exampleText(p().example, props.ctx)}
          value={String(props.ctx.draft()[name()] ?? fallback() ?? "")}
          aria-invalid={error() ? "true" : undefined}
          aria-describedby={describedBy()}
          aria-required={required() ? "true" : undefined}
          onInput={(event) => props.ctx.setDraft(name(), event.currentTarget.value)}
        />
      </Show>
      <Show when={p().input === "html"}>
        <HtmlBox
          id={fieldId}
          value={String(props.ctx.draft()[name()] ?? fallback() ?? "")}
          describedBy={describedBy()}
          required={required()}
          invalid={Boolean(error())}
          ctx={props.ctx}
          onInput={(html) => props.ctx.setDraft(name(), html)}
        />
      </Show>
      <Show when={p().input === "flag" && linked().length > 0}>
        <label for={fieldId} class="flex items-start gap-3 text-sm text-xl-navy">
          <input
            id={fieldId}
            class="mt-0.5 size-4 shrink-0 accent-xl-blue"
            type="checkbox"
            name={name()}
            checked={Boolean(props.ctx.draft()[draftKey(props.component)] ?? fallback() ?? false)}
            aria-invalid={error() ? "true" : undefined}
          aria-describedby={describedBy()}
            aria-required={required() ? "true" : undefined}
            onChange={(event) =>
              props.ctx.setDraft(draftKey(props.component), event.currentTarget.checked)
            }
          />
          <span class="min-w-0 break-words">
            <LinkedWords text={props.ctx.t(String(p().label))} links={linked()} t={props.ctx.t} />
          </span>
        </label>
      </Show>
      <Show when={p().input === "flag" && linked().length === 0}>
        {/* `checked`, not `value`, and a boolean in the draft rather than the
            string "true". On a checkbox `value` is what a form submission
            would carry, not whether it is ticked: bound that way the box
            ignored its own default and every click wrote the same string, so a
            flag could be turned on and never off. */}
        <input
          id={fieldId}
          class="size-4 self-start accent-xl-blue"
          type="checkbox"
          name={name()}
          checked={Boolean(props.ctx.draft()[draftKey(props.component)] ?? fallback() ?? false)}
          aria-invalid={error() ? "true" : undefined}
          aria-describedby={describedBy()}
          aria-required={required() ? "true" : undefined}
          onChange={(event) =>
            props.ctx.setDraft(draftKey(props.component), event.currentTarget.checked)
          }
        />
      </Show>
      <Show when={p().input === "choice"}>
        <Show when={p().optionPrefix === "identity.permission."}>
          <input type="search" class="xl-input" aria-label={props.ctx.t("list.search")}
            placeholder={props.ctx.t("list.search")} value={filter()}
            onInput={(event) => {
              setFilter(event.currentTarget.value);
              props.ctx.setDraft(name(), "");
            }} />
        </Show>
        <select
          id={fieldId}
          class="xl-input"
          name={name()}
          aria-labelledby={labelId}
          aria-label={said()}
          aria-invalid={error() ? "true" : undefined}
          aria-describedby={describedBy()}
          aria-required={required() ? "true" : undefined}
          value={String(props.ctx.draft()[name()] ?? fallback() ?? "")}
          onChange={(event) => props.ctx.setDraft(name(), event.currentTarget.value)}
        >
          {/* Options a screen read, rather than ones it names (spec 129: a
              survey's choices), are the record's own words and shown as they
              are, after an empty one: nothing is picked until somebody picks. */}
          <Show
            when={typeof p().optionsAt === "string"}
            fallback={
              <For each={(p().options as string[]) ?? []}>
                {(option) => (
                  <option value={option}>{props.ctx.t(`${String(p().optionPrefix ?? "")}${option}`)}</option>
                )}
              </For>
            }
          >
            <option value="">—</option>
            <For each={options().filter(option => !filter() || optionLabel(option).toLocaleLowerCase(language()).includes(filter().toLocaleLowerCase(language())))}>
              {(option) => {
                if (option != null && typeof option === "object" && !Array.isArray(option)) {
                  const row = option as Record<string, unknown>;
                  const stored = row[String(p().value)];
                  const label = row[String(p().show)];
                  return <option value={String(stored ?? "")}>{String(label ?? "")}</option>;
                }
                return <option value={String(option)}>{optionLabel(option)}</option>;
              }}
            </For>
          </Show>
        </select>
      </Show>
      <Show when={p().input === "record" || p().input === "records"}>
        {/* A row of another module's table, or several rows for `records`. The
            rows are in the data model before this screen arrives, put there by the server from the action
            `from` names, because a dropdown filled afterwards is a dropdown
            that is empty when somebody opens it. What is stored is the field
            `value` names and what is read is the field `show` names — neither
            has a default, because a picker that sent the wrong one of those
            looks exactly like a picker that worked. */}
        {/* The label's `for` names the dropdown — what the form sends. The
            box beside it has a name of its own, and so does "more". */}
        {/* Only a single picker binds value. Even assigning undefined to
            a multiple select clears the marks its options just set. */}
        <div class="flex gap-2">
          <select
            id={fieldId}
            class="xl-input min-w-0 flex-1"
            name={name()}
            aria-labelledby={labelId}
            aria-label={said()}
            multiple={p().input === "records" ? true : undefined}
            size={p().input === "records" ? 6 : undefined}
            {...(p().input === "record"
              ? { value: selectedRecord() }
              : {})}
            aria-invalid={error() ? "true" : undefined}
            aria-describedby={describedBy()}
            onChange={(event) => {
              if (p().input === "records") {
                props.ctx.setDraft(
                  name(),
                  Array.from(event.currentTarget.selectedOptions).map((option) => option.value),
                );
                return;
              }
              const picked = event.currentTarget.value;
              props.ctx.setDraft(name(), picked);
              setChosen(offered().find((row) => String(row[String(p().value)]) === picked) ?? null);
            }}
          >
            <Show when={p().input === "record"}><option value="">—</option></Show>
            <For each={offered()} keyed={(row) => String(row.id ?? row[String(p().value)])}>
              {(row) => {
                // Read in the markup: a For callback is an owner, not a tracking
                // scope, and the catalog names `value` / `show` on the field.
                const stored = () => row()[String(p().value)];
                const label = () => row()[String(p().show)];
                const missing = () => stored() === undefined || label() === undefined;
                const prefix = () => p().optionPrefix;
                return (
                  <option
                    value={missing() ? "" : String(stored())}
                    disabled={missing()}
                    selected={p().input === "records"
                      ? selectedRecords().includes(String(stored()))
                      : selectedRecord() === String(stored())}
                  >
                    {missing()
                      ? props.ctx.t("field.row_is_missing_what_the_picker_names")
                      : prefix() === undefined
                        ? // Who asked may be the machine, which is a word's code.
                          props.ctx.t(String(label()))
                        : props.ctx.t(`${String(prefix())}${String(label())}`)}
                  </option>
                );
              }}
            </For>
          </select>
          {/* Typing asks the list's own action, not the rows already here:
              those are one page, and the row somebody is looking for is as
              likely to be on the page after. */}
          <Show when={searchable()}>
            <input
              type="search"
              class="xl-input w-44"
              placeholder={props.ctx.t("picker.search")}
              aria-label={props.ctx.t("picker.search")}
              value={typed()}
              onInput={(event) => {
                const text = event.currentTarget.value;
                setTyped(text);
                clearTimeout(pause);
                pause = setTimeout(
                  () =>
                    props.ctx.search(from(), text, p().searchInput as Record<string, unknown> | undefined),
                  TYPING_PAUSE_MS,
                );
              }}
            />
          </Show>
        </div>
        {/* A page is not all there is. The server fills a picker with the
            largest page there is and says where it stopped, exactly as it does
            for a table; without this the dropdown ended at that page and said
            nothing, so in a workspace with twenty thousand products the
            two-hundred-and-first could not be chosen on this screen, ever, and
            the list looked whole. Pressed until it goes, the picker holds
            everything — a hundred presses for those twenty thousand, which is
            why the box beside it asks the server what somebody typed. */}
        <Show when={props.ctx.looking(from())}>
          <span role="status">{props.ctx.t("list.looking")}</span>
        </Show>
        <Show when={hasMore() && !props.ctx.looking(from())}>
          <button type="button" class="xl-button self-start" onClick={() => props.ctx.more(from())}>
            {props.ctx.t("list.more")}
          </button>
        </Show>
      </Show>
      <Show when={p().input === "file"}>
        <FileBox
          component={props.component}
          ctx={props.ctx}
          id={fieldId}
          describedBy={describedBy()}
          invalid={error() !== undefined}
        />
      </Show>
      <Show when={error()}>
        {(err) => (
          <span id={errorId} role="alert" class="xl-field-error">
            <ErrorMark />
            <span>{refusalText(err().code, err().params)}</span>
          </span>
        )}
      </Show>
    </div>
  );
  // The draft's button and the ready texts beside the box rather than in its
  // label, whose words are the box's name to whoever reads by ear. So is the
  // camera (spec 131), where the box takes a code and the browser has one.
  // Whether this browser has a camera does not change while the box is drawn.
  const scans = untrack(() => hasCamera());
  return (
    <Show
      when={p().draft === true || readyOf(p().ready) !== null || (p().scan === true && scans)}
      fallback={box}
    >
      <div class={`flex min-w-0 flex-col gap-1.5 ${untrack(() => spanOf(p()))}`}>
        {box}
        <Show when={p().draft === true}>
          <Drafting component={props.component} ctx={props.ctx} />
        </Show>
        <Show when={readyOf(p().ready)}>
          {(offer) => <ReadyTexts component={props.component} ctx={props.ctx} offer={offer()} />}
        </Show>
        <Show when={p().scan === true && scans}>
          <Scanning name={name()} ctx={props.ctx} />
        </Show>
      </div>
    </Show>
  );
}

/**
 * The camera under a box that takes a code (spec 131): opened by a press, it
 * reads frames until a code is found, puts it in the box as if it had been
 * typed, and closes; it submits nothing. Typing stays as it was.
 */
function Scanning(props: { name: string; ctx: RenderContext }): JSX.Element {
  const [open, setOpen] = createSignal(false);
  const [refused, setRefused] = createSignal(false);
  let stream: MediaStream | null = null;
  let scan = 0;
  const release = () => {
    scan++;
    closeCamera(stream);
    stream = null;
  };
  // Disposal only releases the camera. A signal write during Solid cleanup
  // throws when navigating away from a form with a scan button.
  onCleanup(release);
  const stop = () => {
    release();
    setOpen(false);
  };
  const start = async (video: HTMLVideoElement) => {
    const turn = ++scan;
    const stopped = () => scan !== turn;
    try {
      const camera = await openCamera();
      if (stopped()) {
        closeCamera(camera);
        return;
      }
      stream = camera;
      video.srcObject = camera;
      await video.play();
      if (stopped()) return;
      const code = await readFrom(video, stopped);
      if (!stopped() && code !== null) props.ctx.setDraft(props.name, code);
    } catch {
      if (!stopped()) setRefused(true);
    } finally {
      if (!stopped()) stop();
    }
  };
  return (
    <div class="flex flex-col gap-2">
      <Show
        when={open()}
        fallback={
          <button
            type="button"
            class="xl-button self-start"
            onClick={() => {
              setRefused(false);
              setOpen(true);
            }}
          >
            <Icon name="search" class="size-4" />
            {props.ctx.t("shell.action.scan")}
          </button>
        }
      >
        <div class="flex flex-col gap-2 rounded-lg border border-xl-stroke p-2">
          <p class="text-sm text-xl-navy">{props.ctx.t("shell.text.scan")}</p>
          <video
            class="aspect-video w-full max-w-sm rounded bg-xl-navy object-cover"
            aria-label={props.ctx.t("shell.action.scan")}
            muted
            playsinline
            ref={(video) => void start(video)}
          />
          <button type="button" class="xl-button self-start" onClick={stop}>
            {props.ctx.t("action.cancel")}
          </button>
        </div>
      </Show>
      <Show when={refused()}>
        <span class="text-xs font-medium text-xl-danger">{props.ctx.t("shell.text.no_camera")}</span>
      </Show>
    </div>
  );
}

/**
 * The workspace's ready texts of a kind of record under a box that offers
 * them (`ready = { kind, texts, fill }`, spec 122): one chosen is filled from
 * the record the screen is about and added to what the box holds; a
 * placeholder nothing filled is left as it was written, and named.
 */
type ReadyOffer = { kind: string; texts: string; fill: string };

/** What a box's `ready` says: the kind of record, the read that lists its
 *  texts and the one that fills one, all named by the screen. */
function readyOf(value: unknown): ReadyOffer | null {
  if (typeof value !== "object" || value === null) return null;
  const { kind, texts, fill } = value as Record<string, unknown>;
  return typeof kind === "string" && typeof texts === "string" && typeof fill === "string"
    ? { kind, texts, fill }
    : null;
}

function ReadyTexts(props: { component: Component; ctx: RenderContext; offer: ReadyOffer }): JSX.Element {
  const p = () => props.component.properties ?? {};
  const name = () => String(p().field);
  const [texts, setTexts] = createSignal<{ id: string; title: string }[]>([]);
  const [told, setTold] = createSignal<string | null>(null);
  createEffect(
    () => {
      const { texts: action, kind } = props.offer;
      return { action, kind, ask: props.ctx.ask, surface: props.ctx.surface(), lang: language() };
    },
    ({ action, kind, ask, surface, lang }) => {
      let gone = false;
      void ask(action, { kind }, surface, lang).then(({ answer }) => {
        if (gone) return;
        const rows = (answer?.rows as { id: string; title: string }[] | undefined) ?? [];
        setTexts(rows);
      });
      return () => {
        gone = true;
      };
    },
  );
  let left = false;
  onCleanup(() => { left = true; });
  async function insert(id: string): Promise<void> {
    if (id === "") return;
    const about = (props.ctx.about() as { id?: unknown } | null)?.id;
    const { answer, refused } = await props.ctx.ask(props.offer.fill, {
      text: id,
      about: typeof about === "string" ? about : undefined,
    });
    if (left || about !== (props.ctx.about() as { id?: unknown } | null)?.id) return;
    if (refused) {
      setTold(refusalText(refused.code, refused.params));
      return;
    }
    if (typeof answer?.text === "string") {
      const now = String(props.ctx.draft()[name()] ?? "").trim();
      props.ctx.setDraft(name(), now === "" ? answer.text : `${now}\n\n${answer.text}`);
      const missing = (answer.missing as string[] | undefined) ?? [];
      setTold(
        missing.length === 0
          ? props.ctx.t("ready.inserted")
          : props.ctx.t("ready.inserted_missing", { missing: missing.join(", ") }),
      );
    }
  }
  return (
    <Show when={texts().length > 0}>
      <span class="flex flex-wrap items-center gap-2">
        <select
          class="xl-input w-auto text-sm"
          aria-label={props.ctx.t("ready.action.insert")}
          onChange={(event) => {
            const chosen = event.currentTarget.value;
            event.currentTarget.value = "";
            void insert(chosen);
          }}
        >
          <option value="">{props.ctx.t("ready.action.insert")}</option>
          <For each={texts()}>{(text) => <option value={text.id}>{text.title}</option>}</For>
        </select>
        <Show when={told()}>{(said) => <span class="text-xs text-xl-muted" role="status">{said()}</span>}</Show>
      </span>
    </Show>
  );
}

/** The action the form a component sits in sends, however deep it sits. */
function submitOf(component: Component, ctx: RenderContext): string | undefined {
  let at: Component | undefined = component;
  while (at) {
    if (at.componentType === "Form" && typeof at.properties?.submit === "string") return at.properties.submit;
    const parent: unknown = at.properties?.parent;
    at = typeof parent === "string" ? ctx.find(parent) : undefined;
  }
  return undefined;
}

/**
 * "Draft with the assistant" under a box that offers it (`draft = true`,
 * spec 095): what is typed in the box is the ask, and the box is filled with
 * the workspace's model's first version, for the person to read and change.
 * Nothing is saved until the form is; the server answers only whoever may
 * send the form, and says so when there is no model.
 */
function Drafting(props: { component: Component; ctx: RenderContext }): JSX.Element {
  const p = () => props.component.properties ?? {};
  const name = () => String(p().field);
  const [busy, setBusy] = createSignal(false);
  const [told, setTold] = createSignal<string | null>(null);
  let left = false;
  onCleanup(() => { left = true; });
  async function draft(): Promise<void> {
    const field = name();
    const original = props.ctx.draft()[field];
    const ask = String(original ?? "").trim();
    if (ask === "") {
      setTold(props.ctx.t("agents.draft_needs_words"));
      return;
    }
    setBusy(true);
    setTold(null);
    try {
      const { answer, refused } = await props.ctx.ask("agents.draft", {
        ask,
        purpose: props.ctx.t(String(p().label)),
        for: submitOf(props.component, props.ctx) ?? "",
      });
      if (left || props.ctx.draft()[field] !== original) return;
      if (refused) setTold(refusalText(refused.code, refused.params));
      else if (typeof answer?.text === "string") {
        props.ctx.setDraft(field, answer.text);
        setTold(props.ctx.t("agents.drafted"));
      }
    } finally {
      setBusy(false);
    }
  }
  return (
    <span class="flex flex-wrap items-center gap-2">
      <button
        type="button"
        class="xl-button self-start text-sm"
        disabled={busy()}
        aria-busy={busy() ? "true" : undefined}
        onClick={() => void draft()}
      >
        <Icon name="message-circle" />
        {props.ctx.t(busy() ? "agents.drafting" : "agents.action.draft")}
      </button>
      <Show when={told()}>{(said) => <span class="text-xs text-xl-muted" role="status">{said()}</span>}</Show>
    </span>
  );
}

export { Field };
