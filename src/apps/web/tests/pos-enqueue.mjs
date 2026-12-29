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

// A new tab stores the middle sale while the original tab is still opening
// the database. The following sale may be stored but cannot go past it.
globalThis.indexedDB = sharedDatabase();
const tab = browserStore();
const other = browserStore();
const sent = [];
const book = async (body) => {
  sent.push(...body.sales.map(row => row.cash));
  return true;
};
let held = true;
const middle = { place: 20, pending: () => held };
let resume;
const wait = new Promise(resolve => { resume = resolve; });
let reached;
const paused = new Promise(resolve => { reached = resolve; });
indexedDB.opening = () => {
  indexedDB.opening = undefined;
  reached();
  return wait;
};
const late = tab.append({ ...named, cash: "2" }, middle);
await paused;
await other.append({ ...sale, cash: "1" }, { place: 10, pending: () => true });
await other.append({ ...sale, cash: "3" }, { place: 30, pending: () => true });
await replay(other, book, middle.place);
assert.deepEqual(sent, ["1"]);
await other.append({ ...named, cash: "2" }, middle);
held = false;
await replay(other, book);
assert.deepEqual(sent, ["1", "2", "3"]);
resume();
await late;
assert.deepEqual(await tab.list(), []);
