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
  soldAt?: string;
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
  tillNow: string;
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
export type Mark = { batch: string; stands: StoredSale["stands"] | undefined };

/** The queue. Two tabs of one browser share it, and an answer may come late,
 *  so a sale that was sent is changed only while its place still holds it, and
 *  looked at in the same step. */
export interface QueueStore {
  /** Every waiting sale, earliest first. */
  list(): Promise<StoredSale[]>;
  /** Keep a sale at the next number, in one step. A number is used once, and
   *  so is a key: the same sale handed over again is the one already kept. */
  append(sale: NewSale, pending?: () => boolean): Promise<StoredSale | undefined>;
  /** Mark the sales of a batch, all of them or none. */
  mark(sent: readonly Sent[], mark: Mark): Promise<void>;
  /** Drop the sales of a batch, all of them or none. */
  remove(sent: readonly Sent[]): Promise<void>;
}

const becameOf = (made: boolean): Became => (made ? "done" : "unknown");

const DB_NAME = "pos-offline-2";
/** The queue of a client before this one, which knows a sale by its place
 *  alone. A tab may still run it, so its database is read here and never
 *  written, not even to a newer version, and this client's own is another. */
const OLDER_DB = "pos-offline";
const SALES = "sales";
const STATE = "state";

/** The last number given out, and the keys of the older queue's sales that
 *  were taken over. A key is kept for good: its row stays where it was. */
type State = { last: number; taken: string[] };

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
    async append(sale, pending) {
      if (pending && !pending()) return;
      const kept = rows.find((row) => row.key === sale.key);
      if (kept) return kept;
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

/** One transaction: over when all of it is kept, or none of it. */
async function inOne<T>(
  name: string,
  make: (opening: IDBOpenDBRequest) => void,
  stores: string[],
  mode: IDBTransactionMode,
  work: (tx: IDBTransaction, say: (value: T) => void) => void,
): Promise<T> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const opening = globalThis.indexedDB.open(name, 1);
    opening.onupgradeneeded = () => make(opening);
    opening.onsuccess = () => resolve(opening.result);
    opening.onerror = () => reject(opening.error);
  });
  try {
    return await new Promise<T>((resolve, reject) => {
      const tx = db.transaction(stores, mode);
      let said: T;
      tx.oncomplete = () => resolve(said);
      tx.onabort = () => reject(tx.error ?? new Error("indexedDB did not keep the change"));
      work(tx, (value) => { said = value; });
    });
  } finally {
    db.close();
  }
}

function makeQueue({ result: db }: IDBOpenDBRequest): void {
  db.createObjectStore(SALES, { keyPath: "seq" });
  db.createObjectStore(STATE);
}

const own = <T>(work: (tx: IDBTransaction, say: (value: T) => void) => void) =>
  inOne(DB_NAME, makeQueue, [SALES, STATE], "readwrite", work);

/** What the older queue holds. None when the browser does not give it, or when
 *  there is none: opening it would make one, so that is taken back. */
const olderSales = () =>
  inOne<StoredSale[]>(OLDER_DB, (opening) => opening.transaction?.abort(), [SALES], "readonly", (tx, say) => {
    const request = tx.objectStore(SALES).getAll();
    request.onsuccess = () => say(request.result);
  }).catch(() => []);

/** Take over what the older queue holds and this one has not had, then go on
 *  in the same transaction with the next number. A sale keeps the code it was
 *  printed with, and every number after it is above that. */
async function takingOver<T>(
  then: (sales: IDBObjectStore, next: () => number, say: (value: T) => void) => void,
): Promise<T> {
  const older = await olderSales();
  return own<T>((tx, say) => {
    const sales = tx.objectStore(SALES);
    const request = tx.objectStore(STATE).get(STATE);
    request.onsuccess = () => {
      const { last, taken }: State = request.result ?? { last: 0, taken: [] };
      const state = { last, taken: [...taken] };
      for (const sale of older) {
        if (state.taken.includes(sale.key)) continue;
        state.taken.push(sale.key);
        state.last = Math.max(state.last + 1, Number(/^L-(\d+)$/.exec(sale.localCode)?.[1] ?? 0));
        sales.add(withSeq(sale, state.last));
      }
      then(sales, () => (state.last += 1), say);
      if (state.last !== last) tx.objectStore(STATE).put(state, STATE);
    };
  });
}

/** Do something to each sale that still stands where it was sent from. */
const toSent = (sent: readonly Sent[], change: (sales: IDBObjectStore, row: StoredSale) => void) =>
  own<void>((tx) => {
    const sales = tx.objectStore(SALES);
    for (const { seq, key } of sent) {
      const request = sales.get(seq);
      request.onsuccess = () => {
        const row = request.result as StoredSale | undefined;
        if (row?.key === key) change(sales, row);
      };
    }
  });

function withSeq(sale: NewSale, seq: number): StoredSale {
  const stored: StoredSale = {
    till: sale.till,
    lines: sale.lines,
    seq,
    key: sale.key ?? newKey(),
    localCode: sale.localCode ?? localCode(seq),
  };
  if (sale.soldAt) stored.soldAt = sale.soldAt;
  if (sale.partner) stored.partner = sale.partner;
  if (sale.cash) stored.cash = sale.cash;
  if (sale.card) stored.card = sale.card;
  if (sale.transfer) stored.transfer = sale.transfer;
  return stored;
}

/** The till's queue, in the browser. */
export function browserStore(): QueueStore {
  return {
    list: () => takingOver<StoredSale[]>((sales, _, say) => {
      const request = sales.getAll();
      request.onsuccess = () => say(request.result);
    }),
    append: (sale, pending) => takingOver<StoredSale | undefined>((sales, next, say) => {
      // Another tab may have booked the sale while we opened the database.
      if (pending && !pending()) return say(undefined);
      const stored = withSeq(sale, next());
      const request = sales.getAll();
      request.onsuccess = () => {
        const kept = (request.result as StoredSale[]).find((row) => row.key === stored.key);
        if (!kept) sales.add(stored);
        say(kept ?? stored);
      };
    }),
    mark: (sent, mark) => toSent(sent, (sales, row) => sales.put({ ...row, ...mark })),
    remove: (sent) => toSent(sent, (sales, row) => sales.delete(row.seq)),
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
export async function enqueue(store: QueueStore, sale: NewSale): Promise<StoredSale> {
  const stored = await store.append({ soldAt: new Date(Date.now()).toISOString(), ...sale });
  if (!stored) throw new Error("unconditional append was dropped");
  return stored;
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
  const sent = group[0]?.batch;
  if (sent) return sent;
  const all = group.reduce((sum, row) => sum ^ BigInt(`0x${row.key}`), 0n);
  return all.toString(16).padStart(32, "0");
}

/** How many sales wait for an approval, and how many were refused one. */
export function standing(rows: StoredSale[]): { waiting: number; refused: number } {
  const of = (stands: StoredSale["stands"]) => rows.filter((row) => row.stands === stands).length;
  return { waiting: of("waiting"), refused: of("refused") };
}

/** What became of a batch, and whether its key is `spent`: the door says that
 *  nobody knows, and will say no more under that key for a day. */
export type Sending = Outcome & { readonly spent?: boolean };

const SPENT: readonly unknown[] = ["db.outcome_unknown", "once.in_flight"];

/** One batch sent, and what the door said became of it: an error or an answer
 *  that never came is unknown, and the batch goes again with the next flush. */
export async function sendBatch(
  key: string,
  headers: Record<string, string>,
  post: (headers: Record<string, string>) => Promise<Response>,
): Promise<Sending> {
  const send = () => post(withRetryKey(headers, key));
  try {
    const response = await send();
    if (response.ok) {
      const said = await learnt(response, send);
      return said.became === "unknown" && said.request ? { ...said, spent: true } : said;
    }
    const { code } = (await response.json()) as { code?: unknown };
    return SPENT.includes(code) ? { ...UNKNOWN, spent: true } : UNKNOWN;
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
  if (row.soldAt) sale.soldAt = row.soldAt;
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
 * or was refused one stays too, marked, and the walk goes on. One whose key is
 * spent goes under a new key next time: each sale has a key of its own, and the
 * door finds out by it what became of that sale. Returns how many sales were
 * made.
 */
export async function replay(
  store: QueueStore,
  send: (body: FlushBody, key: string) => Promise<boolean | Sending>,
): Promise<number> {
  let sent = 0;
  for (const batch of batches(await store.list())) {
    const said = await send({ till: batch.till, sales: batch.sales, tillNow: new Date(Date.now()).toISOString() }, batch.key);
    const outcome: Sending = typeof said === "boolean" ? { became: becameOf(said), repeat: false } : said;
    if (outcome.became === "waiting" || outcome.became === "refused") {
      await store.mark(batch.sent, { batch: batch.key, stands: outcome.became });
      continue;
    }
    if (outcome.spent) await store.mark(batch.sent, { batch: newKey(), stands: undefined });
    if (!isMade(outcome)) break;
    await store.remove(batch.sent);
    sent += batch.sales.length;
  }
  return sent;
}
