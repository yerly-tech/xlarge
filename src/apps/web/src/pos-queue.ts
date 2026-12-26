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

export interface QueueStore {
  put(sale: StoredSale): Promise<void>;
  /** Every waiting sale, earliest first. */
  list(): Promise<StoredSale[]>;
  remove(seqs: number[]): Promise<void>;
  /** Keep a sale at the next seq in one step, so a second writer cannot take the same one. */
  append?(sale: NewSale): Promise<StoredSale>;
}

const becameOf = (made: boolean): Became => (made ? "done" : "unknown");

const DB_NAME = "pos-offline";
const STORE_NAME = "sales";

/** A queue that lives in memory. The walk uses this; the till uses IndexedDB. */
export function memoryStore(seed: StoredSale[] = []): QueueStore {
  const rows = seed.slice();
  return {
    async put(sale) {
      const at = rows.findIndex((row) => row.seq === sale.seq);
      if (at >= 0) rows[at] = sale;
      else rows.push(sale);
    },
    async list() {
      return rows.slice().sort((left, right) => left.seq - right.seq);
    },
    async remove(seqs) {
      const drop = new Set(seqs);
      const kept = rows.filter((row) => !drop.has(row.seq));
      rows.splice(0, rows.length, ...kept);
    },
  };
}

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const factory = globalThis.indexedDB;
    if (!factory) {
      reject(new Error("indexedDB is missing"));
      return;
    }
    const request = factory.open(DB_NAME, 1);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME, { keyPath: "seq" });
      }
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("indexedDB did not open"));
  });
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
  return {
    async append(sale) {
      const db = await openDb();
      return new Promise((resolve, reject) => {
        const tx = db.transaction(STORE_NAME, "readwrite");
        const objectStore = tx.objectStore(STORE_NAME);
        const request = objectStore.getAll();
        let stored: StoredSale | undefined;
        request.onsuccess = () => {
          const rows = (request.result as StoredSale[]) ?? [];
          const seq = rows.reduce((max, row) => (row.seq > max ? row.seq : max), 0) + 1;
          stored = withSeq(sale, seq);
          objectStore.put(stored);
        };
        request.onerror = () => reject(request.error ?? new Error("indexedDB did not list"));
        tx.oncomplete = () => {
          if (stored) resolve(stored);
          else reject(new Error("indexedDB did not keep the sale"));
        };
        tx.onerror = () => reject(tx.error ?? new Error("indexedDB did not keep the sale"));
      });
    },
    async put(sale) {
      const db = await openDb();
      await new Promise<void>((resolve, reject) => {
        const tx = db.transaction(STORE_NAME, "readwrite");
        tx.objectStore(STORE_NAME).put(sale);
        tx.oncomplete = () => resolve();
        tx.onerror = () => reject(tx.error ?? new Error("indexedDB did not keep the sale"));
      });
    },
    async list() {
      const db = await openDb();
      const rows = await new Promise<StoredSale[]>((resolve, reject) => {
        const tx = db.transaction(STORE_NAME, "readonly");
        const request = tx.objectStore(STORE_NAME).getAll();
        request.onsuccess = () => resolve((request.result as StoredSale[]) ?? []);
        request.onerror = () => reject(request.error ?? new Error("indexedDB did not list"));
      });
      return rows.slice().sort((left, right) => left.seq - right.seq);
    },
    async remove(seqs) {
      const db = await openDb();
      await new Promise<void>((resolve, reject) => {
        const tx = db.transaction(STORE_NAME, "readwrite");
        const store = tx.objectStore(STORE_NAME);
        for (const seq of seqs) store.delete(seq);
        tx.oncomplete = () => resolve();
        tx.onerror = () => reject(tx.error ?? new Error("indexedDB did not drop the sales"));
      });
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

/** One writer per store. Two `enqueue` calls used to both read the list, both
 *  take the same seq, and the second `put` replaced the first. The till's
 *  store also allocates the seq inside one IndexedDB transaction, so two tabs
 *  cannot take it either. */
const writers = new WeakMap<QueueStore, Promise<void>>();

function oneWriter<T>(store: QueueStore, work: () => Promise<T>): Promise<T> {
  const earlier = writers.get(store) ?? Promise.resolve();
  const run = earlier.then(work, work);
  writers.set(
    store,
    run.then(
      () => undefined,
      () => undefined,
    ),
  );
  return run;
}

export function enqueue(store: QueueStore, sale: NewSale): Promise<StoredSale> {
  return oneWriter(store, async () => {
    if (store.append) return store.append(sale);
    const existing = await store.list();
    const seq = existing.reduce((max, row) => (row.seq > max ? row.seq : max), 0) + 1;
    const stored = withSeq(sale, seq);
    await store.put(stored);
    return stored;
  });
}

interface Batch {
  /** The retry key the batch goes under, made of its sales' own keys: the same
   *  sales are the same batch, and one more is another. */
  key: string;
  till: string;
  seqs: number[];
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
      seqs: group.map((row) => row.seq),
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
  const rows = await store.list();
  let sent = 0;
  for (const batch of batches(rows)) {
    const mark = async (stands?: StoredSale["stands"]) => {
      for (const row of rows.filter((each) => batch.seqs.includes(each.seq))) {
        if (row.batch !== batch.key || row.stands !== stands) {
          await store.put({ ...row, batch: batch.key, ...(stands && { stands }) });
        }
      }
    };
    const said = await send({ till: batch.till, sales: batch.sales }, batch.key);
    const outcome = typeof said === "boolean" ? { became: becameOf(said), repeat: false } : said;
    if (outcome.became === "waiting" || outcome.became === "refused") {
      await mark(outcome.became);
      continue;
    }
    if (!isMade(outcome)) break;
    await store.remove(batch.seqs);
    sent += batch.sales.length;
  }
  return sent;
}
