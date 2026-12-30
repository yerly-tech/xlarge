// Everything the product can do, by typing its name.
//
// The list is not written here. It is what the server said this person may
// open: the screens in the menu, and every form whose work they may do. Being
// offered something and then refused it is worse than not being offered it.
//
// Only screens. A palette that sent an action by its name sent it with nothing
// filled in, so a write that needs a name was refused with no field to fill,
// and one that needs nothing ran without a question or a result. Work is done
// on the screen made for it.
//
// And records, under the screens (spec 008): a sample's number or a customer's
// name typed here asks every list in the person's menu that has a search box,
// on the server and as them, and offers what they find. A record opens its own
// screen, or its list narrowed to what was typed.

import { createMemo, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { refusalText, foldKey, t } from "./i18n";
import { workspace } from "./workspace";
import { Icon } from "./icons";
import { favourites } from "./menu";
import { headers } from "./session";
import { TYPING_PAUSE_MS } from "./renderer";
import { toServer } from "./door";
import { request, throughEmpty } from "./request";
import { errorOf, type AppError } from "./protocol";

type Entry = {
  key: string;
  label: string;
  hint: string;
  icon: string;
  starred?: boolean;
  prompt?: boolean;
  /** A record found on a list: the screen it opens and what that screen is
   *  about, where a screen of the menu is its own key and about nothing. */
  record?: { screen: string; about?: Record<string, unknown> };
};

/** One row the server found, as `shell.search` answers it. */
type Found = {
  screen: string;
  about?: Record<string, unknown>;
  title: string;
  detail?: string | null;
  list: string;
  icon: string;
};

type Answer =
  | { kind: "none" | "clarify" }
  | { kind: "missing"; span: [number, number] }
  | { kind: "write"; screen: string }
  | { kind: "open"; screen: string; title: string; record?: string; about: Record<string, unknown> }
  | {
      kind: "choose";
      screen: string;
      choices: Pick<Found, "title" | "detail" | "about">[];
      more: number;
    };

// A sentence can offer navigation only. The server returns no executable action.
function answers(answer: Answer, text: string): Entry[] {
  const prompt = (label: string): Entry[] => [
    { key: "ask", icon: "search", label, hint: "", prompt: true },
  ];
  if (answer.kind === "missing") {
    // The server points into this request without echoing the person's words.
    const bytes = new TextEncoder().encode(text);
    const words = new TextDecoder().decode(bytes.slice(...answer.span));
    return prompt(t("shell.ask_missing") + " “" + words + "”");
  }
  if (answer.kind === "clarify") return prompt(t("shell.ask_clarify"));
  if (!("screen" in answer) || !answer.screen.startsWith("screen:")) return [];
  const screen = answer.screen;
  if (answer.kind === "choose") {
    const more = answer.more > 0 ? t("shell.ask_more", { count: String(answer.more) }) : "";
    return answer.choices.map((row, index) => ({
      key: "ask-" + index,
      label: row.title,
      hint: [row.detail, index === 0 && more].filter(Boolean).join(" · "),
      icon: "search",
      record: { screen, about: row.about },
    }));
  }
  if (answer.kind === "write") {
    return [{ key: screen, label: t("shell.ask_write"), hint: "", icon: "plus", record: { screen } }];
  }
  return [{
    key: screen,
    label: answer.record ?? t(answer.title),
    hint: answer.record ? t(answer.title) : "",
    icon: "search",
    record: { screen, about: answer.about },
  }];
}

export function createPalette(go: (name: string, about?: Record<string, unknown>) => void) {
  const [open, setOpen] = createSignal(false);
  const [typed, setTyped] = createSignal("");
  const [at, setAt] = createSignal(0);
  const [answer, setAnswer] = createSignal<Entry[]>([]);
  const [records, setRecords] = createSignal<Entry[]>([]);
  /** The record search failed. Screens stay; "nothing found" would be a lie. */
  const [next, setNext] = createSignal<string | null>(null);
  const [looking, setLooking] = createSignal(false);
  const [failed, setFailed] = createSignal<AppError | null>(null);
  let field: HTMLInputElement | undefined;
  let pause: ReturnType<typeof setTimeout> | undefined;
  // The newest question asked, so an answer overtaken by a later one is
  // dropped rather than drawn over it.
  let asked = 0;
  onCleanup(() => {
    asked++;
    clearTimeout(pause);
  });

  /** Ask the lists for records once typing pauses; two letters at least,
   *  since one finds everything. */
  async function findRecords(needle: string, mine: number, cursor?: string): Promise<void> {
    const current = () => mine === asked && open();
    setLooking(true);
    setNext(null);
    setFailed(null);
    try {
      const result = await throughEmpty<{ nextCursor?: string }>(async (after) => {
        const response = await request(toServer("/api/v1/action"), {
          method: "POST",
          headers: headers(),
          body: JSON.stringify({ surfaceId: "", action: "shell.search", context: { query: needle, cursor: after } }),
        });
        if (!response.ok) return { error: errorOf(await response.json().catch(() => null)) };
        const body = await response.json();
        if (!current()) return null;
        // This cursor belongs to the lists still searching. Publish each
        // answer now so a later failure cannot hide completed lists.
        const found: Found[] = Array.isArray(body.rows) ? body.rows : [];
        setRecords((before) => [...before, ...found.map((row, n) => ({
          key: `${row.screen}#${before.length + n}`,
          label: row.detail ? `${row.title} · ${row.detail}` : row.title,
          hint: t(row.list),
          icon: row.icon,
          record: { screen: row.screen, about: row.about },
        }))]);
        return { page: { nextCursor: body.nextCursor } };
      }, current, cursor);
      if (!result || !current()) return;
      if ("error" in result) {
        setFailed(result.error);
        return;
      }
      setNext(result.page.nextCursor ?? null);
    } catch {
      if (current()) setFailed({ code: "list.could_not_ask" });
    } finally {
      if (current()) setLooking(false);
    }
  }

  function lookFor(text: string): void {
    clearTimeout(pause);
    const needle = text.trim();
    // Counted as the keystroke, not as the request leaving: an answer already
    // on its way must not cover what was typed next, and the next keystroke
    // is what tries again.
    const mine = (asked += 1);
    setAnswer([]);
    setRecords([]);
    setNext(null);
    setLooking(needle.length >= 2 && !needle.startsWith("screen:"));
    if (needle.length < 2 || needle.startsWith("screen:")) {
      setFailed(null);
      return;
    }
    pause = setTimeout(() => {
      if (mine !== asked) return;
      setFailed(null);
      void request(toServer("/api/v1/action"), {
        method: "POST",
        headers: headers(),
        body: JSON.stringify({ surfaceId: "", action: "shell.ask", context: { text } }),
      })
        .then(async (response) => {
          if (!response.ok) return;
          const result = (await response.json()) as Answer;
          if (mine !== asked || !open()) return;
          const rows = answers(result, text);
          if (rows.length) {
            setAnswer(rows);
            setAt(0);
          }
        })
        .catch(() => {
          // Ordinary screen and record search remain available.
        });
      void findRecords(needle, mine);
    }, TYPING_PAUSE_MS);
  }

  const everything = createMemo<Entry[]>(() => {
    const here = workspace();
    if (!here) return [];
    // The starred screens first, in the order they were starred: what a
    // person pinned is what they reach for (spec 007).
    const pinned = favourites();
    const screens = here.nav
      .map((entry) => ({
        key: entry.screen,
        label: t(entry.label),
        hint: t(`shell.group.${entry.group}`),
        icon: entry.icon,
        starred: pinned.includes(entry.screen),
      }))
      .sort((a, b) => rank(a.key) - rank(b.key));
    function rank(screen: string): number {
      const at = pinned.indexOf(screen);
      return at < 0 ? pinned.length : at;
    }
    const inMenu = new Set(screens.map((entry) => entry.key));
    const forms = here.palette
      .filter((entry) => !inMenu.has(entry.screen))
      .map((entry) => ({ key: entry.screen, label: t(entry.label), hint: "", icon: "plus" }));
    return [...screens, ...forms];
  });

  const matching = createMemo(() => {
    const needle = foldKey(typed().trim());
    const all = everything();
    if (needle === "") return all.slice(0, 12);
    const found = all
      .filter(
        (entry) => foldKey(entry.label).includes(needle) || foldKey(entry.key).includes(needle),
      )
      .slice(0, 12);
    // A name typed in full is offered even when it is in nothing this person
    // has: a bookmark, a link from a colleague, a screen somebody remembers.
    // What happens next is the server's answer, which may well be no, and being
    // told no is better than a name that does nothing.
    if (found.length === 0 && needle.startsWith("screen:")) {
      return [{ key: typed().trim(), label: typed().trim(), hint: "", icon: "circle" }];
    }
    return found;
  });

  /** A recognised sentence precedes the usual screens and records. */
  const offered = createMemo(() => [...answer(), ...matching(), ...records()]);

  function show(): void {
    asked++;
    clearTimeout(pause);
    setLooking(false);
    setNext(null);
    setTyped("");
    setAnswer([]);
    setRecords([]);
    setFailed(null);
    setAt(0);
    setOpen(true);
    // After the dialog is drawn. `autofocus` on an element added to a page that
    // is already open is a suggestion a browser may ignore.
    queueMicrotask(() => field?.focus());
  }

  function hide(): void {
    asked += 1;
    clearTimeout(pause);
    setNext(null);
    setLooking(false);
    setOpen(false);
    setTyped("");
    setAnswer([]);
    setRecords([]);
  }

  function choose(entry: Entry): void {
    if (entry.prompt) {
      field?.focus();
      return;
    }
    hide();
    if (entry.record) go(entry.record.screen, entry.record.about);
    else go(entry.key);
  }

  // The shortcut belongs to the window rather than to an element: a person
  // pressing it has not necessarily clicked on anything first, and a handler on
  // a div only hears keys when something inside it has focus. The browser test
  // presses the keys rather than calling the function, which is how that was
  // found.
  window.addEventListener("keydown", keys);
  onCleanup(() => window.removeEventListener("keydown", keys));

  /** The one keyboard shortcut this product has. */
  function keys(event: KeyboardEvent): void {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      if (open()) hide();
      else show();
      return;
    }
    if (!open()) return;
    // A key typed before the field had focus still belongs in it. Somebody who
    // presses the shortcut and starts typing at once lost their first letter,
    // and "creen:" finds nothing; a browser test typing at machine speed is how
    // that was found.
    const printable = event.key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey;
    if (printable && document.activeElement !== field) {
      event.preventDefault();
      // Kept here: a signal just written still answers with what it held
      // before, and the search went out without the letter just typed.
      const text = typed() + event.key;
      setTyped(text);
      lookFor(text);
      setAt(0);
      field?.focus();
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      hide();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      setAt(Math.max(0, Math.min(at() + 1, offered().length - 1)));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setAt(Math.max(at() - 1, 0));
    } else if (event.key === "Enter") {
      // An IME confirming Enter is not a choice; Safari reports 229.
      if (event.isComposing || event.keyCode === 229) return;
      const chosen = offered()[at()];
      if (chosen) {
        event.preventDefault();
        choose(chosen);
      }
    }
  }

  const view = (): JSX.Element => (
    <Show when={open()}>
      <div
        class="fixed inset-0 z-50 flex items-start justify-center bg-xl-veil p-4 pt-[12vh]"
        onClick={hide}
      >
        <div
          role="dialog"
          aria-label={t("shell.palette")}
          class="xl-card w-full max-w-xl overflow-hidden"
          onClick={(event) => event.stopPropagation()}
        >
          <div class="flex items-center gap-3 border-b border-xl-stroke px-4">
            <Icon name="search" class="size-4 text-xl-faint" />
            <input
              ref={(element) => (field = element)}
              autocomplete="off"
              autofocus
              role="combobox"
              aria-label={t("shell.palette")}
              aria-expanded={open() ? "true" : "false"}
              aria-controls="xl-palette-results"
              aria-autocomplete="list"
              aria-activedescendant={
                offered()[at()] ? `xl-palette-option-${at()}` : undefined
              }
              class="w-full bg-transparent py-3.5 text-sm text-xl-navy outline-none placeholder:text-xl-faint"
              placeholder={t("shell.palette")}
              value={typed()}
              onInput={(event) => {
                setTyped(event.currentTarget.value);
                lookFor(event.currentTarget.value);
                setAt(0);
              }}
            />
          </div>
          <ul
            id="xl-palette-results"
            role="listbox"
            aria-label={t("shell.palette")}
            class="max-h-96 overflow-y-auto p-1.5"
          >
            <For each={offered()}>
              {(entry, index) => (
                <>
                  <Show when={index() === answer().length + matching().length}>
                    <li
                      role="presentation"
                      class="px-3 pt-3 pb-1 text-xs font-semibold tracking-wide text-xl-faint uppercase"
                    >
                      {t("shell.palette_records")}
                    </li>
                  </Show>
                  <li
                    role="option"
                    id={`xl-palette-option-${index()}`}
                    aria-disabled={entry.prompt ? "true" : undefined}
                    aria-selected={index() === at() ? "true" : "false"}
                    class={`flex cursor-pointer items-center gap-3 rounded-lg px-3 py-2 text-start text-sm text-xl-navy ${
                      index() === at() ? "bg-xl-blue-tint" : ""
                    }`}
                    onMouseEnter={() => setAt(index())}
                    onClick={() => choose(entry)}
                  >
                    <Icon
                      name={entry.icon}
                      class={`size-4 shrink-0 ${index() === at() ? "text-xl-blue" : "text-xl-muted"}`}
                    />
                    <span class={index() < answer().length ? "min-w-0 flex-1 wrap-anywhere" : "flex-1 truncate"}>
                      {entry.label}
                    </span>
                    <Show when={entry.starred}>
                      <Icon name="star" class="size-3.5 shrink-0 fill-current text-xl-warning" />
                    </Show>
                    <span class="ms-2 shrink-0 text-xs text-xl-faint">{entry.hint}</span>
                  </li>
                </>
              )}
            </For>
            <Show when={failed()}>
              {(failure) => (
                <li
                  role="alert"
                  class="mx-1.5 my-1 rounded-lg border border-xl-danger/20 bg-xl-danger-tint px-3 py-2 text-center text-sm text-xl-danger"
                >
                  {failure().code === "list.could_not_ask"
                    ? t("list.could_not_ask")
                    : refusalText(failure().code, failure().params)}
                </li>
              )}
            </Show>
            <Show when={looking()}>
              <li role="status" class="p-3 text-sm text-xl-muted">{t("list.looking")}</li>
            </Show>
            <Show when={next()}>
              {(cursor) => (
                <li class="p-3">
                  <button type="button" class="xl-button" onClick={() => void findRecords(typed().trim(), asked, cursor())}>
                    {t("list.more")}
                  </button>
                </li>
              )}
            </Show>
            <Show when={offered().length === 0 && !failed() && !looking() && !next()}>
              <li class="px-4 py-6 text-center text-sm text-xl-muted">{t("list.empty")}</li>
            </Show>
          </ul>
        </div>
      </div>
    </Show>
  );

  return { view, show, hide, keys, open };
}
