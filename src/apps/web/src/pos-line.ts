// Sales taken off the counter that the device has not stored yet (spec 178).
//
// Each page has one line, in the order its sales were queued. A sale that
// cannot be stored holds only the sales behind it on that page.
//
// Until a sale is stored it is also written down in a second place, one entry
// of the browser's own storage, which is written at once and outlives a
// reload. Every tab reads those entries, so each can help, and a
// tab opened later stores what one before it could not. The store keeps a key
// once and so does the door, so a sale handed over by two tabs is one sale.
// Where the browser refuses the second place, the page asks before it is left.

import { newKey, type NewSale, type QueueStore } from "./pos-queue.ts";

/** A sale off the counter. Its key was made when it was begun. */
export type Taken = NewSale & { key: string };
/** The same with its place in the line. */
type Placed = { page?: string; place: number; sale: Taken };

const ENTRY = "offline-sale:";
const CHANNEL = "pos-offline";

const page = newKey();
let place = 0;
/** Only sales without a backup belong to this page alone. */
const own = new Map<string, Placed>();
/** Stored from here, with an entry the browser would not remove. It is not
 *  stored again: two tills would hand it to each other without end. */
const handed = new Set<string>();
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
        const { page, place, sale } = JSON.parse(storage.getItem(name) ?? "null") as Placed;
        if (Number.isSafeInteger(place) && isTaken(sale) && name === ENTRY + sale.key) found.set(sale.key, { page, place, sale });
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
    .sort((one, other) => one.place - other.place);
}

/** The sales not stored yet, first in line first. */
export const notStored = (): Taken[] => inOrder().map(({ sale }) => sale);

/** The first of them was refused by the device and waits for another try. */
export const isHeld = (): boolean => refused !== "" && notStored()[0]?.key === refused;

/** How many of them would be gone if this page were left now. */
export const onlyHere = (): number => own.size;

const listeners = new Set<(remote: boolean) => void>();
let channel: BroadcastChannel | null | undefined;

function askFirst(event: BeforeUnloadEvent): void {
  if (onlyHere() > 0) event.preventDefault();
}

function heard(remote = false): void {
  // Only while something would be lost: a page that always asks is kept out of
  // the browser's back and forward cache.
  if (onlyHere() > 0) window.addEventListener("beforeunload", askFirst);
  else window.removeEventListener("beforeunload", askFirst);
  for (const listener of listeners) listener(remote);
}

/** Tell the other tills only when the shared queue actually changes. */
export function queueChanged(): void {
  try {
    if (channel) channel.postMessage(true);
    else window.localStorage.setItem(CHANNEL, newKey());
  } catch {
    // The other tills can still retry on their own.
  }
  heard();
}

/** Hear the other tabs, from the first till this page draws. */
function listen(): void {
  if (channel !== undefined) return;
  channel = typeof BroadcastChannel === "undefined" ? null : new BroadcastChannel(CHANNEL);
  const changed = () => heard(true);
  window.addEventListener("storage", changed);
  channel?.addEventListener("message", changed);
}

/** Hear of every such change until the returned function is called. */
export function onQueueChange(listener: (remote: boolean) => void): () => void {
  listen();
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** Put a sale at the end of the line. The same sale again is already there. */
export function joinLine(sale: Taken): void {
  if (own.has(sale.key) || writtenDown().has(sale.key)) return;
  own.set(sale.key, { page, place: ++place, sale: { soldAt: new Date(Date.now()).toISOString(), ...sale } });
  backUp();
}

function backUp(): void {
  try {
    // Never expose a later sale while its predecessor is still private.
    for (const [key, entry] of own) {
      window.localStorage.setItem(ENTRY + key, JSON.stringify(entry));
      own.delete(key);
    }
  } catch {
    // No second place for it: `onlyHere` counts it, and the page asks.
  }
  heard();
}

/** A failed handover holds only later sales from the same page. */
export async function storeLine(store: QueueStore): Promise<void> {
  const blocked = new Set<string | undefined>();
  refused = "";
  for (const { page, sale } of inOrder()) {
    if (blocked.has(page)) continue;
    const name = ENTRY + sale.key;
    try {
      const pending = () => own.has(sale.key) || window.localStorage.getItem(name) !== null;
      if (!handed.has(sale.key) && !await store.append(sale, pending)) continue;
      if (!own.delete(sale.key)) {
        handed.add(sale.key);
        window.localStorage.removeItem(name);
        handed.delete(sale.key);
      }
      queueChanged();
    } catch {
      refused ||= sale.key;
      blocked.add(page);
    }
  }
  if (refused !== "") backUp();
}
