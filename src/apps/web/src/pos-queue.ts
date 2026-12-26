// Sales the till keeps while the door is unreachable (spec 178).
//
// Each sale carries an idempotency key. Replay sends one till at a time, in
// the order the sales were queued, and drops a sale only after the door
// has made that till's batch. A second replay of an empty queue sends nothing.
// A batch that waits for somebody's approval is not made: it stays here, says
// so, and is asked about again under the same key, which books nothing twice.

import { UNKNOWN, isMade, learnt, withRetryKey, type Became, type Outcome } from "./write-key.ts";

/** One line of a sale the till has not sent yet. Money is a decimal string. */
export interface QueuedLine {
  product: string;
  qty: string;
  name?: string;
  price?: string;
}

/** The component a till screen uses to name its queue. Not a module name. */
export const OFFLINE_QUEUE = "offline_queue";

/** What the screen says the queue is: the flush, and the words to show. */
export interface OfflineSpec {
  action: string;
  waiting: string;
  away: string;
  queue: string;
  till: string;
  product: string;
  qty: string;
  cash: string;
  add: string;
}

function textOf(properties: Record<string, unknown> | undefined, key: string): string {
  const value = properties?.[key];
  return typeof value === "string" ? value : "";
}

/** The queue a screen asked for, or nothing when this screen is not a till. */
export function offlineSpec(
  components: { id: string; properties?: Record<string, unknown> }[],
): OfflineSpec | null {
  const found = components.find((component) => component.id === OFFLINE_QUEUE);
  if (!found) return null;
  const action = textOf(found.properties, "action");
  if (!action) return null;
  return {
    action,
    waiting: textOf(found.properties, "label"),
    away: textOf(found.properties, "away"),
    queue: textOf(found.properties, "queue"),
    till: textOf(found.properties, "till"),
    product: textOf(found.properties, "product"),
    qty: textOf(found.properties, "qty"),
    cash: textOf(found.properties, "cash"),
    add: textOf(found.properties, "add"),
  };
}

/** One sale, as the till's flush reads it. */
export interface QueuedSale {
  key: string;
  localCode: string;
  partner?: string;
  lines: QueuedLine[];
  cash?: string;
  card?: string;
  transfer?: string;
}

/** The same sale, plus the till and the order it was queued in. */
export interface StoredSale extends QueuedSale {
  till: string;
  seq: number;
  /** The batch it was first sent in. That batch keeps its sales, so the door
   *  knows it again; a sale rung up later goes in one of its own. */
  batch?: string;
  /** What became of that batch while it is not made. A refused one is not
   *  sent again: a person said no to it. */
  stands?: "waiting" | "refused";
}

/** What one till sends when the line is back. */
export interface FlushBody {
  till: string;
  sales: QueuedSale[];
}

/** A sale that does not yet have its place in the queue. */
export type NewSale = Omit<StoredSale, "seq" | "key" | "localCode" | "batch" | "stands"> & {
  key?: string;
  localCode?: string;
};

/** A queued sale as another writer may name it: its place, and the key that
 *  says it is still that sale. */
export type Sent = Pick<StoredSale, "seq" | "key">;

/** What a till remembers of a batch it sent. */
export type Mark = { batch: string; stands: NonNullable<StoredSale["stands"]> };

/** The queue. Two tabs of one browser share it, and an answer may come late,
 *  so a sale that was sent is changed only while its place still holds it, and
 *  looked at in the same step. */
export interface QueueStore {
  /** Every waiting sale, earliest first. */
  list(): Promise<StoredSale[]>;
  /** Keep a sale at the next number, in one step. A number is used once. */
  append(sale: NewSale): Promise<StoredSale>;
  /** Mark the sales of a batch, all of them or none. */
  mark(sent: readonly Sent[], mark: Mark): Promise<void>;
  /** Drop the sales of a batch, all of them or none. */
  remove(sent: readonly Sent[]): Promise<void>;
}

const becameOf = (made: boolean): Became => (made ? "done" : "unknown");

const DB_NAME = "pos-offline";
const STORE_NAME = "sales";
/** The last number given out. A database of its own: a tab that still runs an
 *  older client would hold up a new version of the queue's, and would send a
 *  row of another kind as a sale. */
const NUMBERS_DB = "pos-offline-numbers";
const NUMBERS = "numbers";

/** A queue that lives in memory. The walk uses this; the till uses IndexedDB. */
export function memoryStore(): QueueStore {
  let rows: StoredSale[] = [];
  let last = 0;
  const holds = (sent: readonly Sent[], row: StoredSale) =>
    sent.some((each) => each.seq === row.seq && each.key === row.key);
  return {
    async list() {
      return rows.slice();
    },
    async append(sale) {
      last += 1;
      const stored = withSeq(sale, last);
      rows.push(stored);
      return stored;
    },
    async mark(sent, mark) {
      rows = rows.map((row) => (holds(sent, row) ? { ...row, ...mark } : row));
    },
    async remove(sent) {
      rows = rows.filter((row) => !holds(sent, row));
    },
  };
}

function openDb(name: string, make: (db: IDBDatabase) => void): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const factory = globalThis.indexedDB;
    if (!factory) {
      reject(new Error("indexedDB is missing"));
      return;
    }
    const request = factory.open(name, 1);
    request.onupgradeneeded = () => make(request.result);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("indexedDB did not open"));
  });
}

const openSales = () => openDb(DB_NAME, (db) => db.createObjectStore(STORE_NAME, { keyPath: "seq" }));
const openNumbers = () => openDb(NUMBERS_DB, (db) => db.createObjectStore(NUMBERS));

/** One transaction that writes: over when all of it is kept, or none of it. */
function writing(db: IDBDatabase, name: string, work: (store: IDBObjectStore) => void): Promise<void> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(name, "readwrite");
    const failed = () => reject(tx.error ?? new Error("indexedDB did not keep the change"));
    tx.oncomplete = () => resolve();
    tx.onerror = failed;
    tx.onabort = failed;
    work(tx.objectStore(name));
  });
}

/** Set the last number given out from what it was, in one step, and say it. */
async function lastNumber(after: (last: number) => number): Promise<number> {
  const db = await openNumbers();
  try {
    let last = 0;
    await writing(db, NUMBERS, (store) => {
      const request = store.get("last");
      request.onsuccess = () => {
        last = after((request.result as number | undefined) ?? 0);
        store.put(last, "last");
      };
    });
    return last;
  } finally {
    db.close();
  }
}

/** The next number of this browser's till, above `floor` and never one given
 *  out before: it is printed as the sale's code. */
const nextNumber = (floor: number) => lastNumber((last) => Math.max(floor, last) + 1);

/** Do something to each sale that still stands where it was sent from. */
async function toSent(
  sent: readonly Sent[],
  change: (store: IDBObjectStore, row: StoredSale) => void,
): Promise<void> {
  const db = await openSales();
  try {
    await writing(db, STORE_NAME, (store) => {
      for (const { seq, key } of sent) {
        const request = store.get(seq);
        request.onsuccess = () => {
          const row = request.result as StoredSale | undefined;
          if (row?.key === key) change(store, row);
        };
      }
    });
  } finally {
    db.close();
  }
}

function withSeq(sale: NewSale, seq: number): StoredSale {
  const stored: StoredSale = {
    till: sale.till,
    lines: sale.lines,
    seq,
    key: sale.key ?? newKey(),
    localCode: sale.localCode ?? localCode(seq),
  };
  if (sale.partner) stored.partner = sale.partner;
  if (sale.cash) stored.cash = sale.cash;
  if (sale.card) stored.card = sale.card;
  if (sale.transfer) stored.transfer = sale.transfer;
  return stored;
}

/** The till's queue: database `pos-offline`, store `sales`, key `seq`. */
export function browserStore(): QueueStore {
  const list = async () => {
    const db = await openSales();
    try {
      const rows = await new Promise<StoredSale[]>((resolve, reject) => {
        const request = db.transaction(STORE_NAME, "readonly").objectStore(STORE_NAME).getAll();
        request.onsuccess = () => resolve((request.result as StoredSale[]) ?? []);
        request.onerror = () => reject(request.error ?? new Error("indexedDB did not list"));
      });
      return rows.sort((left, right) => left.seq - right.seq);
    } finally {
      db.close();
    }
  };
  return {
    list,
    async append(sale) {
      // The number is above whatever waits, which a tab with an older client
      // may have queued without counting it.
      const seq = await nextNumber((await list()).reduce((max, row) => Math.max(max, row.seq), 0));
      const stored = withSeq(sale, seq);
      const db = await openSales();
      try {
        // `add` refuses a place that is taken, where `put` would replace a sale.
        await writing(db, STORE_NAME, (store) => store.add(stored));
      } finally {
        db.close();
      }
      return stored;
    },
    mark: (sent, mark) => toSent(sent, (store, row) => store.put({ ...row, ...mark })),
    async remove(sent) {
      // A tab with an older client counts no number, and writes by place alone:
      // a place is counted before it is free, or the next sale would take it
      // and that tab's late answer would be about it. Not counted, not freed.
      await lastNumber((last) => sent.reduce((max, { seq }) => Math.max(max, seq), last));
      await toSent(sent, (store, row) => store.delete(row.seq));
    },
  };
}

/** Sixteen random bytes, as hex: an idempotency key the door will accept. */
export function newKey(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The till's own number for a queued sale, short enough for the door. */
export function localCode(seq: number): string {
  return `L-${seq}`;
}

/** The English badge. The screen asks the dictionary for the same shape. */
export function waitingPhrase(count: number): string {
  return `${count} sales waiting`;
}

/** The badge's words, or nothing when the queue is empty. */
export function badgeText(count: number, phrase: (n: string) => string): string | null {
  if (count <= 0) return null;
  return phrase(String(count));
}

/** Keep a sale. The store gives it its number in one step, so two at once, or
 *  two tabs, cannot take the same one. */
export function enqueue(store: QueueStore, sale: NewSale): Promise<StoredSale> {
  return store.append(sale);
}

interface Batch {
  /** The retry key the batch goes under, made of its sales' own keys: the same
   *  sales are the same batch, and one more is another. */
  key: string;
  till: string;
  sent: Sent[];
  sales: QueuedSale[];
}

/** One batch per till, and one for what a till has already sent: in the order
 *  first seen, sales in queue order. A refused one is not among them. */
export function batches(rows: StoredSale[]): Batch[] {
  const groups = new Map<string, StoredSale[]>();
  for (const row of rows) {
    if (row.stands === "refused") continue;
    const slot = JSON.stringify([row.till, row.batch ?? ""]);
    groups.set(slot, [...(groups.get(slot) ?? []), row]);
  }
  return [...groups.values()].map((group) => {
    return {
      key: keyOf(group),
      till: group[0]?.till ?? "",
      sent: group.map(({ seq, key }) => ({ seq, key })),
      sales: group.map(withoutPlace),
    };
  });
}

function keyOf(group: StoredSale[]): string {
  const all = group.reduce((sum, row) => sum ^ BigInt(`0x${row.key}`), 0n);
  return all.toString(16).padStart(32, "0");
}

/** How many sales wait for an approval, and how many were refused one. */
export function standing(rows: StoredSale[]): { waiting: number; refused: number } {
  const of = (stands: StoredSale["stands"]) => rows.filter((row) => row.stands === stands).length;
  return { waiting: of("waiting"), refused: of("refused") };
}

/** One batch sent, and what the door said became of it: an error or an answer
 *  that never came is unknown, and the batch goes again with the next flush. */
export async function sendBatch(
  key: string,
  headers: Record<string, string>,
  post: (headers: Record<string, string>) => Promise<Response>,
): Promise<Outcome> {
  const send = () => post(withRetryKey(headers, key));
  try {
    const response = await send();
    return response.ok ? await learnt(response, send) : UNKNOWN;
  } catch {
    return UNKNOWN;
  }
}

function withoutPlace(row: StoredSale): QueuedSale {
  const sale: QueuedSale = {
    key: row.key,
    localCode: row.localCode,
    lines: row.lines,
  };
  if (row.partner) sale.partner = row.partner;
  if (row.cash) sale.cash = row.cash;
  if (row.card) sale.card = row.card;
  if (row.transfer) sale.transfer = row.transfer;
  return sale;
}

/**
 * Send the queue. `send` answers what became of the batch, or true when it was
 * made. A batch nobody can say of, or false, stops the walk and leaves that
 * till, and every till after it, where they are. One that waits for an approval
 * or was refused one stays too, marked, and the walk goes on. Returns how many
 * sales were made.
 */
export async function replay(
  store: QueueStore,
  send: (body: FlushBody, key: string) => Promise<boolean | Outcome>,
): Promise<number> {
  let sent = 0;
  for (const batch of batches(await store.list())) {
    const said = await send({ till: batch.till, sales: batch.sales }, batch.key);
    const outcome = typeof said === "boolean" ? { became: becameOf(said), repeat: false } : said;
    if (outcome.became === "waiting" || outcome.became === "refused") {
      await store.mark(batch.sent, { batch: batch.key, stands: outcome.became });
      continue;
    }
    if (!isMade(outcome)) break;
    await store.remove(batch.sent);
    sent += batch.sales.length;
  }
  return sent;
}
