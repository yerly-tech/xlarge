// A tab with an older client open beside this one (reviews of 2026-12-26, 22:39
// and 22:49). That client knows a sale by its place alone and uses a place
// again, so whatever it does late, no sale of this client's may be in reach of
// it. What it sends too is booked once by its own key: the door's test is
// `till_walks.rs`.
import assert from "node:assert/strict";
import test from "node:test";
import { browserStore, enqueue, newKey, replay, standing } from "../src/pos-queue.ts";
import { sharedDatabase } from "./shared-database.mjs";

const NEWER = "pos-offline-2";
const OLDER = "pos-offline";
const done = { became: "done", repeat: false };
const sale = (cash = "1.00") => ({ till: "a", lines: [{ product: "PAPER", qty: "1" }], cash });
const codes = (rows) => rows.map((row) => row.localCode);

/** The store of the older client, as it is on main. */
function olderStore() {
  const openDb = () => new Promise((resolve, reject) => {
    const request = indexedDB.open(OLDER, 1);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains("sales")) db.createObjectStore("sales", { keyPath: "seq" });
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
  const writing = async (work) => {
    const db = await openDb();
    return new Promise((resolve, reject) => {
      const tx = db.transaction("sales", "readwrite");
      let stored;
      work(tx.objectStore("sales"), (row) => { stored = row; });
      tx.oncomplete = () => resolve(stored);
      tx.onerror = () => reject(tx.error);
    });
  };
  return {
    append: (sale) => writing((store, say) => {
      const request = store.getAll();
      request.onsuccess = () => {
        const seq = request.result.reduce((max, row) => (row.seq > max ? row.seq : max), 0) + 1;
        const stored = { ...sale, seq, key: newKey(), localCode: `L-${seq}` };
        store.put(stored);
        say(stored);
      };
    }),
    put: (sale) => writing((store) => store.put(sale)),
    list: () => writing((store, say) => {
      const request = store.getAll();
      request.onsuccess = () => say(request.result);
    }),
    remove: (seqs) => writing((store) => { for (const seq of seqs) store.delete(seq); }),
  };
}

/** A door that knows a sale by its key, and what each client sends it. */
function door() {
  const sent = [];
  const booked = new Map();
  const take = (sales) => {
    for (const each of sales) {
      sent.push(each.key);
      if (!booked.has(each.key)) booked.set(each.key, each.cash);
    }
  };
  return {
    sent, booked,
    newer: (store) => replay(store, async (body) => { take(body.sales); return done; }),
    async older(store) {
      const rows = await store.list();
      take(rows);
      await store.remove(rows.map((row) => row.seq));
    },
  };
}

function browser() {
  globalThis.indexedDB = sharedDatabase();
  return { one: browserStore(), older: olderStore(), at: door() };
}

/** What the older tab does when its answer to A comes late. The first is the
 *  client of this branch before it had a queue of its own. */
const LATE = {
  "late waiting reply": (older, a) => older.put({ ...a, batch: a.key, stands: "waiting" }),
  "late approval": (older, a) => older.remove([a.seq]),
  "own put": (older, a) => older.put(a),
};

/** How the newer tab's sale B comes to be, once it has sent A. */
const NEXT = {
  "a sale queued after": async ({ one, at }) => {
    await at.newer(one);
    return enqueue(one, sale("2.00"));
  },
  // The newer tab began to keep B before the older one queued A.
  "a paused append": async ({ one, at }, begun) => {
    await at.newer(one);
    begun.go();
    return begun.kept;
  },
};

for (const [late, act] of Object.entries(LATE)) {
  for (const [how, keep] of Object.entries(NEXT)) {
    test(`an older tab's ${late} does not reach ${how}`, async () => {
      const tabs = browser();
      const { one, older, at } = tabs;
      let begun;
      if (how === "a paused append") {
        let go;
        const held = new Promise((resolve) => { go = resolve; });
        // Held once it has read the older queue, which is empty yet.
        let reached;
        const waits = new Promise((resolve) => { reached = resolve; });
        indexedDB.opening = (name) => {
          if (name !== NEWER) return undefined;
          indexedDB.opening = undefined;
          reached();
          return held;
        };
        begun = { go, kept: enqueue(one, sale("2.00")) };
        await waits;
      }
      const a = await older.append(sale("1.00"));
      const b = await keep(tabs, begun);
      await act(older, a);
      assert.deepEqual((await one.list()).map((row) => row.key), [b.key]);
      assert.notEqual(b.localCode, a.localCode);
      await at.newer(one);
      await at.older(older);
      await at.newer(one);
      assert.deepEqual(await one.list(), []);
      assert.deepEqual([...at.booked].sort(), [[a.key, "1.00"], [b.key, "2.00"]].sort());
      assert.equal(at.sent.filter((key) => key === b.key).length, 1);
    });
  }

  test(`a sale the older tab queues after the removal is sent, whatever its ${late}`, async () => {
    const { one, older, at } = browser();
    const a = await older.append(sale("1.00"));
    await at.newer(one);
    await older.remove([a.seq]);
    const b = await older.append(sale("2.00"));
    assert.equal(b.seq, a.seq, "the older client uses a place again");
    // It is seen before the older tab's own late answer takes it away.
    const c = await enqueue(one, sale("3.00"));
    await act(older, a);
    await at.newer(one);
    await at.older(older);
    await at.newer(one);
    assert.deepEqual([...at.booked].sort(), [[a.key, "1.00"], [b.key, "2.00"], [c.key, "3.00"]].sort());
    assert.deepEqual(await one.list(), []);
  });
}

test("what an older version left is sent once, and does not come back", async () => {
  const { one, older, at } = browser();
  const left = [await older.append(sale("1.00")), await older.append(sale("2.00"))];
  assert.deepEqual(codes(await one.list()), codes(left), "the printed code stays");
  assert.equal(await at.newer(one), 2);
  const reloaded = browserStore();
  assert.deepEqual(await reloaded.list(), []);
  assert.equal(await at.newer(reloaded), 0);
  assert.deepEqual(at.sent, left.map((row) => row.key));
  assert.deepEqual(await older.list(), left, "the older queue is as it was");
});

test("a new sale's code is above every code in either queue", async () => {
  const { one, older } = browser();
  await enqueue(one, sale());
  await older.put({ ...sale(), seq: 7, key: newKey(), localCode: "L-7" });
  assert.equal((await enqueue(one, sale())).localCode, "L-8");
  await older.put({ ...sale(), seq: 3, key: newKey(), localCode: "L-3" });
  assert.equal((await enqueue(one, sale())).localCode, "L-10", "the place of the copy is a number too");
  assert.deepEqual(codes(await one.list()), ["L-1", "L-7", "L-8", "L-3", "L-10"]);
});

test("a sale is not taken over with what became of it there", async () => {
  const { one, older, at } = browser();
  await older.put({ ...sale(), seq: 1, key: newKey(), localCode: "L-1", batch: "b", stands: "refused" });
  assert.deepEqual(standing(await one.list()), { waiting: 0, refused: 0 });
  assert.equal(await at.newer(one), 1);
});

test("two tabs that take a sale over at once have one of it", async () => {
  const { one, older } = browser();
  const other = browserStore();
  const left = await older.append(sale());
  const [here, there] = await Promise.all([one.list(), other.list(), enqueue(one, sale()), enqueue(other, sale())]);
  assert.equal(here.length >= 1 && there.length >= 1, true);
  const rows = await one.list();
  assert.equal(rows.filter((row) => row.key === left.key).length, 1);
  assert.equal(new Set(codes(rows)).size, 3);
});

test("a take-over that is cut short is made whole the next time", async () => {
  const { one, older, at } = browser();
  await one.list();
  const left = [await older.append(sale("1.00")), await older.append(sale("2.00"))];
  const database = indexedDB.databases.get(NEWER);
  let before = 2;
  database.answered = () => { if (--before === 0) throw new Error("QuotaExceededError"); };
  await assert.rejects(one.list());
  database.answered = undefined;
  assert.equal(await at.newer(one), 2);
  assert.deepEqual(at.sent, left.map((row) => row.key));
});

test("the new queue works without the older one, and makes none", async () => {
  const { one, at } = browser();
  await enqueue(one, sale());
  assert.equal(indexedDB.databases.has(OLDER), false);
  indexedDB.opening = (name) => { if (name === OLDER) throw new Error("SecurityError"); };
  await enqueue(one, sale("2.00"));
  assert.equal(await at.newer(one), 2);
  assert.deepEqual(await one.list(), []);
});
