// Sales taken off the counter that the device has not stored yet (spec 178).
//
// They are one line, in the order they were queued, each with its key. The
// first is stored, then the next. One that is not stored holds the line: it
// stays first, and nothing behind it goes before it.
//
// Until a sale is stored it is also written down in a second place, one entry
// of the browser's own storage, which is written at once and outlives a
// reload. Every tab reads those entries, so each says the true number, and a
// tab opened later stores what one before it could not. The store keeps a key
// once and so does the door, so a sale handed over by two tabs is one sale.
// Where the browser refuses the second place, the page asks before it is left.

import type { NewSale, QueueStore } from "./pos-queue.ts";

/** A sale off the counter. Its key was made when it was begun. */
export type Taken = NewSale & { key: string };
/** The same with its place in the line. */
type Placed = { place: number; sale: Taken };

const ENTRY = "offline-sale:";
const CHANNEL = "pos-offline";

/** A backed sale belongs to its entry. Only sales without one belong to
 *  this page alone. A lock makes their count visible until handover or exit. */
const own = new Map<string, Placed & { release: () => Promise<void> }>();
let storing = false;
/** The sale the device did not take when it was last tried. */
let refused = "";

function isTaken(sale: unknown): sale is Taken {
  const { key, till, lines } = (sale ?? {}) as Partial<Taken>;
  return (
    typeof key === "string" &&
    /^[0-9a-f]{32}$/.test(key) &&
    typeof till === "string" &&
    Array.isArray(lines) &&
    lines.length > 0 &&
    lines.every((line) => typeof line?.product === "string" && typeof line.qty === "string")
  );
}

/** What stands in the second place, this page's and every other tab's. */
function writtenDown(): Map<string, Placed> {
  const found = new Map<string, Placed>();
  try {
    const storage = window.localStorage;
    for (let at = 0; at < storage.length; at += 1) {
      const name = storage.key(at);
      if (!name?.startsWith(ENTRY)) continue;
      try {
        const { place, sale } = JSON.parse(storage.getItem(name) ?? "null") as Placed;
        if (Number.isSafeInteger(place) && isTaken(sale) && name === ENTRY + sale.key) found.set(sale.key, { place, sale });
      } catch {
        // Not an entry this client wrote.
      }
    }
  } catch {
    // The browser gives no storage: only this page's own are known.
  }
  return found;
}

function inOrder(): Placed[] {
  return [...writtenDown().values(), ...own.values()]
    .sort((one, other) => one.place - other.place || one.sale.key.localeCompare(other.sale.key));
}

/** The sales not stored yet, first in line first. */
export const notStored = (): Taken[] => inOrder().map(({ sale }) => sale);

/** The first of them was refused by the device and waits for another try. */
export const isHeld = (): boolean => !storing && refused !== "" && notStored()[0]?.key === refused;

/** How many of them would be gone if this page were left now. */
export const onlyHere = (): number => own.size;

/** Another tab cannot store a page-only sale. It can still count it and
 *  wait to send later sales. The browser releases locks even on tab loss. */
export async function elsewhere(): Promise<{ count: number; first: number }> {
  const snapshot = await navigator.locks?.query().catch(() => undefined);
  let count = 0;
  let first = Infinity;
  for (const { name } of snapshot?.held ?? []) {
    if (!name?.startsWith(ENTRY)) continue;
    const [key, place] = name.slice(ENTRY.length).split(":");
    if (!key || own.has(key) || !Number.isSafeInteger(Number(place))) continue;
    count += 1;
    first = Math.min(first, Number(place));
  }
  return { count, first };
}

/** A later sale may reach the store first. It must not be sent first. */
export async function firstPending(): Promise<number> {
  const remote = await elsewhere();
  return Math.min(inOrder()[0]?.place ?? Infinity, remote.first);
}

const listeners = new Set<(stored: boolean) => void>();
let channel: BroadcastChannel | null = null;

function askFirst(event: BeforeUnloadEvent): void {
  if (onlyHere() > 0) event.preventDefault();
}

function heard(stored = false): void {
  // Only while something would be lost: a page that always asks is kept out of
  // the browser's back and forward cache.
  if (onlyHere() > 0) window.addEventListener("beforeunload", askFirst);
  else window.removeEventListener("beforeunload", askFirst);
  for (const listener of listeners) listener(stored);
}

/** A stored sale also wakes an online till that can send it. */
export function queueChanged(stored = false): void {
  channel?.postMessage(stored);
  heard();
}

/** Hear the other tabs, from the first till this page draws. */
function listen(): void {
  if (channel || typeof BroadcastChannel === "undefined") return;
  channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = ({ data }: MessageEvent<unknown>) => {
    heard(data === true);
  };
  // Their entries reach this tab in their own time, often after the message.
  window.addEventListener("storage", ({ key }) => {
    if (key === null || key.startsWith(ENTRY)) heard();
  });
}

/** Hear of every such change until the returned function is called. */
export function onQueueChange(listener: (stored: boolean) => void): () => void {
  listen();
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** Put a sale at the end of the line. The same sale again is already there. */
export function joinLine(sale: Taken): void {
  const line = inOrder();
  if (line.some((one) => one.sale.key === sale.key)) return;
  // Comparable across tabs, even when neither has room for a backup.
  const place = Math.max(Math.round((performance.timeOrigin + performance.now()) * 1000), (line.at(-1)?.place ?? 0) + 1);
  const placed = { place, sale };
  try {
    window.localStorage.setItem(ENTRY + sale.key, JSON.stringify(placed));
  } catch {
    let release!: () => void;
    const untilStored = new Promise<void>((done) => { release = done; });
    const released = navigator.locks?.request(`${ENTRY}${sale.key}:${place}`, () => {
      queueChanged();
      return untilStored;
    }).catch(() => {});
    own.set(sale.key, {
      ...placed,
      async release() {
        release();
        await released;
      },
    });
  }
  queueChanged();
}

/** Store the line, first to last, those that join meanwhile too. Whoever
 *  calls while it is being stored has nothing to do: it is all one line. */
export async function storeLine(store: QueueStore): Promise<void> {
  if (storing) return;
  storing = true;
  refused = "";
  while (true) {
    const first = inOrder()[0];
    if (!first) break;
    const { sale, place } = first;
    // Recheck *inside* the transaction. Another tab may have stored and
    // booked it while we waited to open the database.
    const pending = () => own.has(sale.key) || window.localStorage.getItem(ENTRY + sale.key) !== null;
    try {
      await store.append(sale, { place, pending });
    } catch {
      refused = sale.key;
      break;
    }
    // Publish the new count only once the old place is no longer visible.
    await own.get(sale.key)?.release();
    if (!own.delete(sale.key)) {
      try {
        window.localStorage.removeItem(ENTRY + sale.key);
      } catch {
        // Storage became unavailable. Do not try the same entry in a loop.
        break;
      }
    }
    queueChanged(true);
  }
  storing = false;
  if (refused !== "") queueChanged();
}
