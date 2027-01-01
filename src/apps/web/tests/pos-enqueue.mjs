/** Two sales queued at once both stay, and the till's store takes the next seq in one step. */
import assert from "node:assert/strict";
import { sharedDatabase } from "./shared-database.mjs";
const { browserStore, enqueue, memoryStore, replay } = await import("../src/pos-queue.ts");

const sale = { till: "till-1", lines: [{ product: "PAPER", qty: "1" }], cash: "1.00" };

const ordered = memoryStore();
const earlier = await enqueue(ordered, sale);
const later = await enqueue(ordered, { ...sale, cash: "2.00" });
if (earlier.seq !== 1 || later.seq !== 2) {
  throw new Error(`queued sales were not ordered: ${earlier.seq}, ${later.seq}`);
}

const store = memoryStore();
const [first, second] = await Promise.all([enqueue(store, sale), enqueue(store, { ...sale, cash: "3.00" })]);
if (first.seq === second.seq) throw new Error(`both sales took seq ${first.seq}`);
const waiting = await store.list();
if (waiting.length !== 2) throw new Error(`one sale replaced the other (${waiting.length})`);
const keys = new Set(waiting.map((row) => row.key));
if (keys.size !== 2) throw new Error("the two sales share a key");

// The same sale handed over twice, by a second press or a second tab, is one.
const pressed = memoryStore();
const named = { ...sale, key: "ab".repeat(16) };
await Promise.all([enqueue(pressed, named), enqueue(pressed, named)]);
const once = await pressed.list();
if (once.length !== 1) throw new Error(`one sale is in the queue ${once.length} times`);

let appends = 0;
const atomic = {
  async append(body) {
    appends += 1;
    return {
      till: body.till,
      lines: body.lines,
      cash: body.cash,
      seq: appends,
      key: body.key ?? `k${appends}`,
      localCode: body.localCode ?? `L-${appends}`,
    };
  },
  async list() {
    throw new Error("list ran beside append");
  },
  async put() {
    throw new Error("put ran beside append");
  },
  async remove() {},
};
const kept = await enqueue(atomic, sale);
if (appends !== 1 || kept.seq !== 1) throw new Error("append was not the writer");

const till = browserStore();
if (typeof till.append !== "function") throw new Error("the till queue has no single writer");

console.log("two sales queued at once both stay");

// Another tab stores and books the sale while this tab opens the database.
globalThis.indexedDB = sharedDatabase();
const other = browserStore();
let held = true;
indexedDB.opening = async () => {
  indexedDB.opening = undefined;
  await enqueue(other, named);
  held = false;
  await replay(other, async () => true);
};
await till.append(named, () => held);
assert.equal(held, false);
assert.deepEqual(await till.list(), []);

// The clock sample belongs to this transmission, even after a lost reply.
const clock = Date.now;
try {
  const dated = memoryStore();
  Date.now = () => Date.parse("2026-12-31T20:00:00Z");
  await enqueue(dated, sale);
  for (const hour of ["22", "23"]) {
    const sentAt = `2026-12-31T${hour}:00:00.000Z`;
    Date.now = () => Date.parse(sentAt);
    await replay(dated, async (body) => {
      assert.equal(body.sales[0].soldAt, "2026-12-31T20:00:00.000Z");
      assert.equal(body.tillNow, sentAt);
      return false;
    });
  }
} finally {
  Date.now = clock;
}

const { joinLine, notStored, storeLine } = await import("../src/pos-line.ts");
const backup = new Map();
globalThis.window = {
  localStorage: {
    get length() { return backup.size; },
    key: (i) => [...backup.keys()][i],
    setItem: (key, value) => backup.set(key, value),
    getItem: (key) => backup.get(key) ?? null,
    removeItem: (key) => backup.delete(key),
  },
  removeEventListener() {},
};
Date.now = () => Date.parse("2026-12-31T20:00:00Z");
joinLine(named);
Date.now = clock;
assert.equal(notStored()[0].soldAt, "2026-12-31T20:00:00.000Z");
await storeLine(till);
assert.equal((await till.list())[0].soldAt, "2026-12-31T20:00:00.000Z");
