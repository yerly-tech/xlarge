// The till's own queue, drawn when a screen carries it (spec 178).
//
// The screen names the flush and the words. While the door is unreachable
// the clerk rings a sale here. It waits in IndexedDB with its idempotency
// key. When the line is back the queue is sent in order, and the badge says
// how many are still waiting, and how many of those wait for an approval.

import { createEffect, createSignal, onCleanup } from "solid-js";
import { For, Show, type JSX } from "@solidjs/web";
import { t } from "./i18n";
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
  const [qty, setQty] = createSignal("1");
  const [cash, setCash] = createSignal("");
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
    const amount = qty().trim();
    if (!sku || !amount) return;
    setLines([...lines(), { product: sku, qty: amount }]);
    setProduct("");
    setQty("1");
  }

  async function queueSale(): Promise<void> {
    const id = till().trim();
    const taken = cash().trim();
    const queued = lines();
    if (!id || queued.length === 0 || !taken) return;
    rememberTill(id);
    try {
      await enqueue(bag(), { till: id, lines: queued, cash: taken });
    } catch {
      return;
    }
    setLines([]);
    setCash("");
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
                    onInput={(event) => setProduct(event.currentTarget.value)}
                  />
                </label>
                <label class="flex flex-col gap-1 text-sm">
                  {t(named().qty)}
                  <input
                    class="xl-input"
                    value={qty()}
                    onInput={(event) => setQty(event.currentTarget.value)}
                  />
                </label>
                <button type="button" class="xl-button" onClick={addLine}>
                  {t(named().add)}
                </button>
              </div>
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
                value={cash()}
                onInput={(event) => setCash(event.currentTarget.value)}
              />
            </label>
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
