// The till's own queue, drawn when a screen carries it (spec 178).
//
// The screen names the flush and the words. While the door is unreachable
// the clerk rings a sale here. It waits in IndexedDB with its idempotency
// key. When the line is back the queue is sent in order, and the badge says
// how many are still waiting, and how many of those wait for an approval.
//
// One sale is one `Counter`, with one key, from the moment it is begun:
//
//   state   | a line, a price typed | Queue, or Enter              | stored            | not stored
//   --------|-----------------------|------------------------------|-------------------|-----------
//   at rest | typed                 | nothing                      | -                 | -
//   typed   | typed                 | storing; or says what is     | -                 | -
//           |                       | typed and not added          |                   |
//   storing | the next sale's       | nothing                      | gone, and counted | held, and said
//   held    | the next sale's       | storing, under the same key  | -                 | -
//
// Pressing Queue takes the sale off the counter and the next one begins there
// empty, so what is typed meanwhile is the next sale's and nothing is cleared
// afterwards. The store keeps a key once.

import { createEffect, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { figureIn, typedInto } from "./checks";
import { refusalText, t } from "./i18n";
import { toServer } from "./door";
import { PROTOCOL_VERSION, type Component } from "./protocol";
import { request } from "./request";
import { headers } from "./session";
import type { Outcome } from "./write-key";
import {
  OFFLINE_QUEUE,
  badgeText,
  browserStore,
  enqueue,
  offlineSpec,
  replay,
  sendBatch,
  standing,
  newKey,
  type NewSale,
  type QueueStore,
  type QueuedLine,
} from "./pos-queue";

const TILL_KEY = "offline-till";

/** The sale being rung up. Its key is made with it and not when it is queued. */
type Counter = { key: string; lines: QueuedLine[]; cash: Record<string, unknown> };
const nextSale = (): Counter => ({ key: newKey(), lines: [], cash: { cash: "" } });
/** The one before it, on its way to the store or held because it is not there. */
type Taken = { sale: NewSale; held: boolean } | null;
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
  const [unsure, setUnsure] = createSignal<{ qty?: Record<string, string>; cash?: Record<string, string> }>({});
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
    const figure = figureIn(held, box) ?? String(held[box] ?? "").trim();
    if (typeof figure === "string") return figure;
    setUnsure({ ...unsure(), [box]: figure });
    return "";
  };
  // The sale taken off the counter: being stored, or held because it was not.
  // The handlers read this one, since two presses may come before a drawing.
  let taken: Taken = null;
  const [leaving, setLeaving] = createSignal<Taken>(null);
  const take = (next: Taken): void => {
    taken = next;
    setLeaving(next);
  };
  let store: QueueStore | null = null;

  function bag(): QueueStore {
    store ??= browserStore();
    return store;
  }

  async function refresh(): Promise<void> {
    try {
      const rows = await bag().list();
      setCount(rows.length);
      setHeld(standing(rows));
    } catch {
      // No IndexedDB: the till still draws, and nothing is waiting here.
      setCount(0);
      setHeld(standing([]));
    }
  }

  async function send(action: string, body: { till: string; sales: unknown[] }, key: string): Promise<Outcome> {
    const payload = {
      version: PROTOCOL_VERSION,
      action: {
        name: action,
        surfaceId: props.screen() ?? "",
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

  async function flush(): Promise<void> {
    const named = spec();
    if (!named || !lineIsUp()) return;
    try {
      await replay(bag(), (body, key) => send(named.action, body, key));
    } catch {
      // A store or a door that fails leaves the sales where they are.
    }
    await refresh();
  }

  createEffect(
    () => tillOf(props.model()),
    (named) => {
      // Seed an empty till when a sale arrives. Clearing the input is an edit.
      if (named) setTill((current) => current || named);
    },
  );

  void refresh().then(() => {
    if (lineIsUp()) void flush();
  });
  const up = () => {
    setOnline(true);
    // One that is held is tried again, and goes with the others.
    void (taken?.held ? queueSale() : flush());
  };
  const down = () => setOnline(false);
  window.addEventListener("online", up);
  window.addEventListener("offline", down);
  onCleanup(() => {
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
  function offTheCounter(): NewSale | null {
    const id = till().trim();
    const cash = figureOf("cash");
    const { key, lines } = sale();
    const typed = figureIn(line(), "qty");
    const left = String(line().product).trim() !== "" || (typed !== undefined && typed !== "");
    setNotAdded(left);
    if (left || !id || lines.length === 0 || !cash) return null;
    rememberTill(id);
    setSale(nextSale());
    return { key, till: id, lines, cash };
  }

  async function queueSale(): Promise<void> {
    if (taken && !taken.held) return;
    const next = taken?.sale ?? offTheCounter();
    if (!next) return;
    take({ sale: next, held: false });
    try {
      await enqueue(bag(), next);
    } catch {
      take({ sale: next, held: true });
      return;
    }
    take(null);
    await refresh();
    // The line may have come back while it was being stored.
    void flush();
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
          <Show when={waiting()}>
            {(said) => (
              <p
                role="status"
                data-pos-waiting={String(count())}
                class="bg-xl-warning-tint px-4 py-2 text-sm font-medium text-xl-warning"
              >
                {said()}
                <Show when={held().waiting > 0}>
                  {" "}{t("shell.write_till_waiting", { n: String(held().waiting) })}
                </Show>
                <Show when={held().refused > 0}>
                  {" "}{t("shell.write_till_refused", { n: String(held().refused) })}
                </Show>
              </p>
            )}
          </Show>
          <Show when={!online() || leaving()?.held}>
            <form
              class="flex flex-col gap-2 border-b border-xl-stroke px-4 py-3"
              onSubmit={(event) => {
                event.preventDefault();
                void queueSale();
              }}
            >
              <p class="text-sm text-xl-navy">{t(named().away)}</p>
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
                    {refusalText("field.ambiguous_number", figure())}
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
                  {refusalText("field.ambiguous_number", figure())}
                </p>
              )}
            </Show>
            <Show when={leaving()?.held ? leaving() : null}>
              {(kept) => (
                <p role="alert" class="xl-field-error">
                  {t("shell.write_till_not_kept", {
                    sale: kept().sale.lines.map((each) => `${each.product} × ${each.qty}`).join(", "),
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
