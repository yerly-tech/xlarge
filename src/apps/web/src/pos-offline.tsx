// The till's own queue, drawn when a screen carries it (spec 178).
//
// The screen names the flush and the words. While the door is unreachable
// the clerk rings a sale here. It waits in IndexedDB with its idempotency
// key. When the line is back the queue is sent in order, and the badge says
// how many are still waiting, and how many of those wait for an approval.
//
// One sale is one `Counter`, with one key, from the moment it is begun. The
// counter is always the next sale's. The ones taken off it and not stored yet
// are one line, in order (`pos-line.ts`), and what the counter does never
// waits for the line:
//
//   the counter | a line, a price typed | Queue, or Enter
//   ------------|-----------------------|---------------------------------------------
//   empty       | begun                 | nothing; a line that is held is tried again
//   begun       | goes on               | whole: to the end of the line, and the counter
//               |                       | is empty; not whole: stays, and what is typed
//               |                       | and not added is said; a held line as above
//
//   a sale in the line | Queue again, line up,  | stored             | not stored
//                      | or a till opened       |                    |
//   -------------------|------------------------|--------------------|--------------
//   first, storing     | nothing                | gone, counted, and | held, and said
//                      |                        | the next is first  |
//   first, held        | storing, under its key | -                  | -
//   behind another     | waits its turn         | -                  | -
//
// Each tab counts shared sales and its own unbacked sales. A page that is
// reloaded finds the line where it was; where the browser keeps no second copy
// of it, that is said, and the page asks before it is left.
//
// The store keeps a key once, so a sale is stored under its own however often
// it is tried.

import { createEffect, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { figureIn, typedInto } from "./checks";
import { refusalText, t } from "./i18n";
import { toServer } from "./door";
import { PROTOCOL_VERSION, type AppError, type Component } from "./protocol";
import { request } from "./request";
import { headers, token } from "./session";
import type { Outcome } from "./write-key";
import { isHeld, joinLine, notStored, onQueueChange, onlyHere, queueChanged, storeLine, type Taken } from "./pos-line";
import {
  OFFLINE_QUEUE,
  badgeText,
  browserStore,
  offlineSpec,
  replay,
  sendBatch,
  standing,
  newKey,
  type QueueStore,
  type QueuedLine,
} from "./pos-queue";

const TILL_KEY = "offline-till";

/** The sale being rung up. Its key is made with it and not when it is queued. */
type Counter = { key: string; lines: QueuedLine[]; cash: Record<string, unknown> };
const nextSale = (): Counter => ({ key: newKey(), lines: [], cash: { cash: "" } });
/** The sales before it that are not stored yet, as the page says them. */
const lineNow = () => ({ sales: notStored(), held: isHeld(), onlyHere: onlyHere() });
/** The line being typed. The quantity starts at one, which nobody typed. */
const nextLine = (): Record<string, unknown> => ({ product: "", qty: "1" });

/** One id per drawn till, for the refusal a box names. */
let nextTillId = 0;

function lineIsUp(): boolean {
  return typeof navigator === "undefined" || navigator.onLine;
}

function rememberedTill(): string {
  try {
    return window.localStorage.getItem(TILL_KEY) ?? "";
  } catch {
    return "";
  }
}

function rememberTill(till: string): void {
  try {
    window.localStorage.setItem(TILL_KEY, till);
  } catch {
    // A browser that refuses storage still queues the sale for this sitting.
  }
}

/** The till id the open sale already names, when the screen has one. */
function tillOf(model: unknown): string {
  if (!model || typeof model !== "object") return "";
  const sale = (model as { sale?: { till?: unknown } }).sale;
  return typeof sale?.till === "string" ? sale.till : "";
}

export function PosOffline(props: {
  screen: () => string | null;
  model: () => unknown;
  components: () => Component[];
}): JSX.Element {
  const spec = () => offlineSpec(props.components());
  const [count, setCount] = createSignal(0);
  const [held, setHeld] = createSignal(standing([]));
  const [online, setOnline] = createSignal(lineIsUp());
  const [till, setTill] = createSignal(rememberedTill());
  // What each holds keeps the language it was typed in.
  const [sale, setSale] = createSignal(nextSale());
  const [line, setLine] = createSignal(nextLine());
  // A refusal is its box's own, and stays until that box changes.
  const [unsure, setUnsure] = createSignal<{ qty?: AppError; cash?: AppError }>({});
  // The sale was asked for with something typed and not added to it.
  const [notAdded, setNotAdded] = createSignal(false);
  const refusedId = `xl-till-${++nextTillId}`;
  const typeIn = (box: "product" | "qty" | "cash", text: string) => {
    setUnsure({ ...unsure(), [box]: undefined });
    if (box === "cash") {
      setSale({ ...sale(), cash: typedInto(sale().cash, box, text) });
      return;
    }
    setNotAdded(false);
    setLine(typedInto(line(), box, text));
  };
  /** The number in a box, or nothing when it is empty or could be two: the
   *  person is asked here, since the sale is sent when they are long gone. */
  const figureOf = (box: "qty" | "cash"): string => {
    const held = box === "cash" ? sale().cash : line();
    const figure = figureIn(held, box, box === "cash" ? "money" : "decimal") ?? String(held[box] ?? "").trim();
    if (typeof figure === "string") return figure;
    setUnsure({ ...unsure(), [box]: figure });
    return "";
  };
  const [behind, setBehind] = createSignal(lineNow());
  // Two presses may come before a drawing, and find the same sale there.
  let lastTaken = "";
  let store: QueueStore | null = null;

  function bag(): QueueStore {
    store ??= browserStore();
    return store;
  }

  let reading = 0;
  let gone = false;
  async function refresh(): Promise<void> {
    const turn = ++reading;
    try {
      const rows = await bag().list();
      if (turn !== reading) return;
      const pending = new Set(notStored().map(sale => sale.key));
      setCount(rows.filter(row => !pending.has(row.key)).length);
      setHeld(standing(rows));
    } catch {
      if (turn !== reading) return;
      setCount(0);
      setHeld(standing([]));
    }
  }

  async function send(action: string, surfaceId: string, body: { till: string; sales: unknown[] }, key: string): Promise<Outcome> {
    const payload = {
      version: PROTOCOL_VERSION,
      action: {
        name: action,
        surfaceId,
        sourceComponentId: OFFLINE_QUEUE,
        timestamp: new Date().toISOString(),
        context: body,
      },
    };
    const said = JSON.stringify(payload);
    return sendBatch(key, headers(), (with_) =>
      request(toServer("/api/v1/action"), { method: "POST", headers: with_, body: said }),
    );
  }

  // One flush after another: a sale stored while a batch is on its way goes in
  // the next one, and not in a second batch beside the first.
  let flushing: Promise<void> = Promise.resolve();
  let queued = false;
  // Another tab was sending. It may have read the store before this sale, and
  // say nothing when it is done, so this tab asks again soon. It never waits in
  // line for the lock: a tab the browser stopped would be given it and keep it.
  let again: number | undefined;
  function askAgainSoon(): void {
    again ??= window.setTimeout(() => {
      again = undefined;
      if (lineIsUp()) void settle();
    }, 1_000);
  }
  function settle(): Promise<void> {
    if (gone || queued) return flushing;
    const named = spec();
    if (!named) return flushing;
    const session = token();
    const surfaceId = props.screen() ?? "";
    const flush = () => flushOnce(named.action, session, surfaceId);
    queued = true;
    flushing = flushing.then(flush, flush);
    return flushing;
  }

  async function flushOnce(action: string, session: string | null, surfaceId: string): Promise<void> {
    queued = false;
    const current = () => !!session && session === token();
    try {
      await storeLine(bag());
      if (!current() || !lineIsUp()) return;
      // Leave replay to the current sender. Waiting for a suspended tab
      // here would also block this tab's next storeLine.
      const flush = () => replay(bag(), (body, key) => {
        // Leaving the till keeps the same seller. Signing out ends the flush.
        if (!current()) return Promise.resolve(false);
        return send(action, surfaceId, body, key);
      });
      const sent = await (navigator.locks
        ? navigator.locks.request("pos-offline", { ifAvailable: true }, (lock) => {
          if (!current()) return 0;
          if (lock) return flush();
          if (!gone) askAgainSoon();
          return 0;
        })
        : flush());
      if (sent) queueChanged();
      else if (!gone && current()) await refresh();
    } catch {
      // A store or a door that fails leaves the sales where they are.
    }
  }

  createEffect(
    () => tillOf(props.model()),
    (named) => {
      // Seed an empty till when a sale arrives. Clearing the input is an edit.
      if (named) setTill((current) => current || named);
    },
  );

  onCleanup(
    onQueueChange((remote) => {
      setBehind(lineNow());
      void refresh();
      if (remote && lineIsUp()) void settle();
    }),
  );
  // The shell can mount before the till names its action.
  createEffect(() => spec()?.action, (action) => {
    if (action) void refresh().then(settle);
  });
  const up = () => {
    setOnline(true);
    void settle();
  };
  const down = () => setOnline(false);
  const shown = () => !document.hidden && lineIsUp() && settle();
  // Whatever this page last read: a till that closed may have left a sale in
  // the store without a word to the others.
  const retry = window.setInterval(() => {
    if (lineIsUp()) void settle();
  }, 30_000);
  document.addEventListener("visibilitychange", shown);
  window.addEventListener("online", up);
  window.addEventListener("offline", down);
  onCleanup(() => {
    gone = true;
    reading++;
    clearInterval(retry);
    clearTimeout(again);
    document.removeEventListener("visibilitychange", shown);
    window.removeEventListener("online", up);
    window.removeEventListener("offline", down);
  });

  function addLine(event: Event): void {
    event.preventDefault();
    const sku = String(line().product).trim();
    const amount = figureOf("qty");
    if (!sku || !amount) return;
    setSale({ ...sale(), lines: [...sale().lines, { product: sku, qty: amount }] });
    setLine(nextLine());
    setNotAdded(false);
  }

  /** The sale on the counter when it is whole, and the next one in its place. */
  function offTheCounter(): Taken | null {
    const id = till().trim();
    const cash = figureOf("cash");
    const { key, lines } = sale();
    const typed = figureIn(line(), "qty", "decimal");
    const left = String(line().product).trim() !== "" || (typed !== undefined && typed !== "");
    setNotAdded(left);
    if (left || !id || lines.length === 0 || !cash || key === lastTaken) return null;
    lastTaken = key;
    rememberTill(id);
    setSale(nextSale());
    return { key, till: id, lines, cash };
  }

  function queueSale(): void {
    const next = offTheCounter();
    if (next) joinLine(next);
    if (next || isHeld()) void settle();
  }

  const waiting = () => {
    const named = spec();
    if (!named?.waiting) return null;
    return badgeText(count(), (n) => t(named.waiting, { n }));
  };

  return (
    <Show when={spec()}>
      {(named) => (
        <div class="offline-queue">
          <Show when={waiting() !== null || behind().sales.length > 0}>
            <p
              role="status"
              data-pos-waiting={String(count())}
              class="bg-xl-warning-tint px-4 py-2 text-sm font-medium text-xl-warning"
            >
              {waiting()}
              <Show when={held().waiting > 0}>
                {" "}{t("shell.write_till_waiting", { n: String(held().waiting) })}
              </Show>
              <Show when={held().refused > 0}>
                {" "}{t("shell.write_till_refused", { n: String(held().refused) })}
              </Show>
              <Show when={behind().sales.length > 0}>
                {" "}{t("shell.write_till_not_stored", { n: String(behind().sales.length) })}
              </Show>
              <Show when={behind().onlyHere > 0}>
                {" "}{t("shell.write_till_only_here")}
              </Show>
            </p>
          </Show>
          <Show when={!online() || behind().held}>
            <form
              class="flex flex-col gap-2 border-b border-xl-stroke px-4 py-3"
              onSubmit={(event) => {
                event.preventDefault();
                queueSale();
              }}
            >
              <Show when={!online()}>
                <p class="text-sm text-xl-navy">{t(named().away)}</p>
              </Show>
              <label class="flex flex-col gap-1 text-sm">
                {t(named().till)}
                <input
                  class="xl-input"
                  value={till()}
                  onInput={(event) => setTill(event.currentTarget.value)}
                />
              </label>
              <div class="flex flex-wrap items-end gap-2">
                <label class="flex flex-col gap-1 text-sm">
                  {t(named().product)}
                  <input
                    class="xl-input"
                    value={String(line().product)}
                    aria-invalid={notAdded() ? "true" : undefined}
                    aria-describedby={notAdded() ? `${refusedId}-line` : undefined}
                    onInput={(event) => typeIn("product", event.currentTarget.value)}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm">
                  {t(named().qty)}
                  <input
                    class="xl-input"
                    value={String(line().qty)}
                    aria-invalid={unsure().qty ? "true" : undefined}
                    aria-describedby={unsure().qty ? `${refusedId}-qty` : undefined}
                    onInput={(event) => typeIn("qty", event.currentTarget.value)}
                  />
                </label>
                <button type="button" class="xl-button" onClick={addLine}>
                  {t(named().add)}
                </button>
              </div>
              <Show when={unsure().qty}>
                {(figure) => (
                  <p id={`${refusedId}-qty`} role="alert" class="xl-field-error">
                    {refusalText(figure().code, figure().params)}
                  </p>
                )}
              </Show>
              <Show when={notAdded()}>
                <p id={`${refusedId}-line`} role="alert" class="xl-field-error">
                  {t("shell.write_till_not_added")}
                </p>
              </Show>
              <Show when={sale().lines.length > 0}>
                <ul class="text-sm text-xl-navy">
                  <For each={sale().lines}>
                    {(line) => (
                      <li>
                        {line.product} × {line.qty}
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            <label class="flex flex-col gap-1 text-sm">
              {t(named().cash)}
              <input
                class="xl-input"
                value={String(sale().cash.cash)}
                aria-invalid={unsure().cash ? "true" : undefined}
                aria-describedby={unsure().cash ? `${refusedId}-cash` : undefined}
                onInput={(event) => typeIn("cash", event.currentTarget.value)}
              />
            </label>
            <Show when={unsure().cash}>
              {(figure) => (
                <p id={`${refusedId}-cash`} role="alert" class="xl-field-error">
                  {refusalText(figure().code, figure().params)}
                </p>
              )}
            </Show>
            <Show when={behind().held ? behind().sales[0] : null}>
              {(first) => (
                <p role="alert" class="xl-field-error">
                  {t("shell.write_till_not_kept", {
                    sale: first().lines.map((each) => `${each.product} × ${each.qty}`).join(", "),
                  })}
                </p>
              )}
            </Show>
            <button type="submit" class="xl-button xl-button-primary w-fit">
              {t(named().queue)}
            </button>
          </form>
        </Show>
      </div>
      )}
    </Show>
  );
}
