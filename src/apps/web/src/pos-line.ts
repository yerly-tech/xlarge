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

import { enqueue, type NewSale, type QueueStore } from "./pos-queue.ts";

/** A sale off the counter. Its key was made when it was begun. */
export type Taken = NewSale & { key: string };
/** The same with its place in the line. */
type Placed = { place: number; sale: Taken };

const ENTRY = "offline-sale:";
const CHANNEL = "pos-offline";

/** The sales this page took off its own counter. */
const own = new Map<string, Placed>();
/** The keys of the line that are in the store by now, whichever tab did it. */
const stored = new Set<string>();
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
        if (typeof place === "number" && isTaken(sale) && name === ENTRY + sale.key) found.set(sale.key, { place, sale });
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
  return [...new Map([...writtenDown(), ...own]).values()]
    .filter(({ sale }) => !stored.has(sale.key))
    .sort((one, other) => one.place - other.place);
}

/** The sales not stored yet, first in line first. */
export const notStored = (): Taken[] => inOrder().map(({ sale }) => sale);

/** The first of them was refused by the device and waits for another try. */
export const isHeld = (): boolean => !storing && refused !== "" && notStored()[0]?.key === refused;

/** How many of them would be gone if this page were left now. */
export function onlyHere(): number {
  const kept = writtenDown();
  return [...own.keys()].filter((key) => !kept.has(key)).length;
}

const listeners = new Set<() => void>();
let channel: BroadcastChannel | null = null;

function askFirst(event: BeforeUnloadEvent): void {
  if (onlyHere() > 0) event.preventDefault();
}

function heard(): void {
  // Only while something would be lost: a page that always asks is kept out of
  // the browser's back and forward cache.
  if (onlyHere() > 0) window.addEventListener("beforeunload", askFirst);
  else window.removeEventListener("beforeunload", askFirst);
  for (const listener of listeners) listener();
}

/** Tell every till, in this tab and the others, that the queue or the line is
 *  another one now, and which sale was stored when it was one of the line. */
export function queueChanged(key?: string): void {
  channel?.postMessage(key);
  heard();
}

function isStored(key: string): void {
  stored.add(key);
  own.delete(key);
}

/** Hear the other tabs, from the first till this page draws. */
function listen(): void {
  if (channel || typeof BroadcastChannel === "undefined") return;
  channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = ({ data }: MessageEvent<unknown>) => {
    if (typeof data === "string") isStored(data);
    heard();
  };
  // Their entries reach this tab in their own time, often after the message.
  window.addEventListener("storage", ({ key }) => {
    if (key === null || key.startsWith(ENTRY)) heard();
  });
}

/** Hear of every such change until the returned function is called. */
export function onQueueChange(listener: () => void): () => void {
  listen();
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** Put a sale at the end of the line. The same sale again is already there. */
export function joinLine(sale: Taken): void {
  const line = inOrder();
  if (stored.has(sale.key) || line.some((one) => one.sale.key === sale.key)) return;
  const placed = { place: (line.at(-1)?.place ?? 0) + 1, sale };
  own.set(sale.key, placed);
  try {
    window.localStorage.setItem(ENTRY + sale.key, JSON.stringify(placed));
  } catch {
    // No second place for it: `onlyHere` counts it, and the page asks.
  }
  queueChanged();
}

/** Store the line, first to last, those that join meanwhile too. Whoever
 *  calls while it is being stored has nothing to do: it is all one line. */
export async function storeLine(store: QueueStore): Promise<void> {
  if (storing) return;
  storing = true;
  refused = "";
  for (let sale = notStored()[0]; sale && refused === ""; sale = notStored()[0]) {
    try {
      await enqueue(store, sale);
    } catch {
      refused = sale.key;
      continue;
    }
    isStored(sale.key);
    try {
      window.localStorage.removeItem(ENTRY + sale.key);
    } catch {
      // It was never written there.
    }
    queueChanged(sale.key);
  }
  storing = false;
  if (refused !== "") queueChanged();
}
