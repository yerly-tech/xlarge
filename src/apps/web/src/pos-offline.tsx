// The till's own queue, drawn when a screen carries it (spec 178).
//
// The screen names the flush and the words. While the door is unreachable
// the clerk rings a sale here. It waits in IndexedDB with its idempotency
// key. When the line is back the queue is sent in order, and the badge says
// how many are still waiting, and how many of those wait for an approval.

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
  type QueueStore,
  type QueuedLine,
} from "./pos-queue";

const TILL_KEY = "offline-till";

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
  const [product, setProduct] = createSignal("");
  // The two boxes that hold a number, with the language each was typed in.
  const [figures, setFigures] = createSignal<Record<string, unknown>>({ qty: "1", cash: "" });
  // A refusal is its box's own, and stays until that box changes.
  const [unsure, setUnsure] = createSignal<{ qty?: Record<string, string>; cash?: Record<string, string> }>({});
  // The sale was asked for with something typed and not added to it.
  const [notAdded, setNotAdded] = createSignal(false);
  const refusedId = `xl-till-${++nextTillId}`;
  const typeIn = (box: "qty" | "cash", text: string) => {
    setUnsure({ ...unsure(), [box]: undefined });
    if (box === "qty") setNotAdded(false);
    setFigures(typedInto(figures(), box, text));
  };
  /** The number in a box, or nothing when it is empty or could be two: the
   *  person is asked here, since the sale is sent when they are long gone. */
  const figureOf = (box: "qty" | "cash"): string => {
    const figure = figureIn(figures(), box) ?? String(figures()[box] ?? "").trim();
    if (typeof figure === "string") return figure;
    setUnsure({ ...unsure(), [box]: figure });
    return "";
  };
  const [lines, setLines] = createSignal<QueuedLine[]>([]);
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
    void flush();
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
    const sku = product().trim();
    const amount = figureOf("qty");
    if (!sku || !amount) return;
    setLines([...lines(), { product: sku, qty: amount }]);
    setProduct("");
    setFigures({ ...figures(), qty: "1" });
    setNotAdded(false);
  }

  async function queueSale(): Promise<void> {
    const id = till().trim();
    const taken = figureOf("cash");
    const queued = lines();
    // One is what the quantity starts at, and nobody typed it.
    const left = product().trim() !== "" || !["", "1"].includes(String(figures().qty).trim());
    setNotAdded(left);
    if (left || !id || queued.length === 0 || !taken) return;
    rememberTill(id);
    try {
      await enqueue(bag(), { till: id, lines: queued, cash: taken });
    } catch {
      return;
    }
    setLines([]);
    setFigures({ ...figures(), cash: "" });
    await refresh();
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
          <Show when={!online()}>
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
                    value={product()}
                    aria-invalid={notAdded() ? "true" : undefined}
                    aria-describedby={notAdded() ? `${refusedId}-line` : undefined}
                    onInput={(event) => {
                      setNotAdded(false);
                      setProduct(event.currentTarget.value);
                    }}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm">
                  {t(named().qty)}
                  <input
                    class="xl-input"
                    value={String(figures().qty)}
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
              <Show when={lines().length > 0}>
                <ul class="text-sm text-xl-navy">
                  <For each={lines()}>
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
                value={String(figures().cash)}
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
