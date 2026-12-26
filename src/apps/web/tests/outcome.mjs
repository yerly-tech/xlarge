// What became of a write is what the door says beside its answer (review of
// 2026-12-26, 16:23): asked for again when it is not said, unknown when it is
// not learnt, and never read from a field of the answer.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { APPROVAL, OUTCOME, fileOf, learnt, outcomeOf } from "../src/write-key.ts";
import { batches, browserStore, enqueue, memoryStore, replay, sendBatch, standing } from "../src/pos-queue.ts";
import { sharedDatabase } from "./shared-database.mjs";

const answer = (said, status = 200) => new Response("{}", { status, headers: said ? { [OUTCOME]: said } : {} });

test("only what the door says counts, and an error says nothing", () => {
  for (const became of ["done", "waiting", "approved", "refused"]) {
    assert.deepEqual(outcomeOf(answer(became)), { became, repeat: false });
    assert.deepEqual(outcomeOf(answer(`${became}; repeat`)), { became, repeat: true });
  }
  for (const said of [undefined, "", "made", "; repeat", "Done"]) {
    assert.equal(outcomeOf(answer(said)).became, "unknown", String(said));
  }
  assert.equal(outcomeOf(answer("done", 500)).became, "unknown");
});

test("an answer that does not say is asked about once, with the same write", async () => {
  let asked = 0;
  const again = (...said) => async () => { asked += 1; return answer(...said); };
  assert.equal((await learnt(answer("waiting"), again("done"))).became, "waiting");
  assert.equal(asked, 0, "it had said so");
  // The person pressed once, so what is learnt so is no repeat to them.
  for (const became of ["done", "waiting", "approved", "refused"]) {
    assert.deepEqual(await learnt(answer(), again(`${became}; repeat`)), { became, repeat: false });
  }
  assert.equal(asked, 4);
  assert.equal((await learnt(answer(), again())).became, "unknown");
  assert.equal((await learnt(answer(), again("done", 502))).became, "unknown");
  assert.equal((await learnt(answer(), async () => { throw new TypeError("gone"); })).became, "unknown");
});

const sale = (till = "a") => ({ till, lines: [{ product: "PAPER", qty: "1" }], cash: "1.00" });

test("a till's batch that waits for an approval stays, says so, and is asked about under one key", async () => {
  const store = memoryStore();
  await enqueue(store, sale());
  await enqueue(store, sale());
  const sent = [];
  let said = { became: "waiting", repeat: false };
  const send = async (body, key) => {
    sent.push([key, body.sales.map((each) => each.localCode)]);
    return body.sales.length === 2 ? said : { became: "done", repeat: false };
  };
  assert.equal(await replay(store, send), 0);
  assert.deepEqual(standing(await store.list()), { waiting: 2, refused: 0 });
  // One rung up later is a batch of its own, and is not held up by the first.
  await enqueue(store, sale());
  assert.equal(await replay(store, send), 1);
  assert.equal((await store.list()).length, 2);
  assert.deepEqual(sent.map(([, codes]) => codes), [["L-1", "L-2"], ["L-1", "L-2"], ["L-3"]]);
  assert.equal(sent[1][0], sent[0][0], "the same batch under the same key");
  assert.notEqual(sent[2][0], sent[0][0]);
  assert.match(sent[0][0], /^[0-9a-f]{32}$/);
  said = { became: "approved", repeat: true };
  assert.equal(await replay(store, send), 2);
  assert.deepEqual(await store.list(), []);
});

test("a till's refused batch stays and is not sent again", async () => {
  const store = memoryStore();
  await enqueue(store, sale());
  let sent = 0;
  const send = async () => { sent += 1; return { became: "refused", repeat: true }; };
  assert.equal(await replay(store, send), 0);
  assert.equal(await replay(store, send), 0);
  assert.equal(sent, 1);
  assert.deepEqual(standing(await store.list()), { waiting: 0, refused: 1 });
});

test("a till's batch nobody can say of stays, and is asked about before that", async () => {
  const store = memoryStore();
  await enqueue(store, sale());
  await enqueue(store, sale("b"));
  const [first] = batches(await store.list());
  const keys = [];
  const post = (...answers) => async (headers) => {
    keys.push(headers["idempotency-key"]);
    const next = answers.shift();
    if (!next) throw new TypeError("gone");
    return next;
  };
  for (const answers of [[answer(), answer()], [answer(undefined, 500)], []]) {
    const outcome = await sendBatch(first.key, {}, post(...answers));
    assert.equal(outcome.became, "unknown");
    assert.equal(await replay(store, async () => outcome), 0);
  }
  assert.equal((await store.list()).length, 2);
  assert.equal((await sendBatch(first.key, {}, post(answer(), answer("waiting; repeat")))).became, "waiting");
  assert.deepEqual(new Set(keys), new Set([first.key]));
});

const said = (became) => ({ became, repeat: false });

/** Two tabs of one browser, and two holders of one queue in memory. */
const TWO = {
  "two tabs": () => {
    globalThis.indexedDB = sharedDatabase();
    return [browserStore(), browserStore()];
  },
  memory: () => {
    const store = memoryStore();
    return [store, store];
  },
};

for (const [where, two] of Object.entries(TWO)) {
  // Review of 2026-12-26, 21:44: the other tab's answer came after the queue
  // was empty and the next sale had the first one's place.
  for (const late of ["waiting", "refused", "approved", "done"]) {
    test(`a late ${late} is not about the sale that came after (${where})`, async () => {
      const [one, other] = two();
      const first = await enqueue(one, sale());
      let answer;
      const slow = replay(other, () => new Promise((resolve) => { answer = resolve; }));
      while (!answer) await new Promise((resolve) => setTimeout(resolve, 0));
      assert.equal(await replay(one, async () => said("approved")), 1);
      const next = await enqueue(one, { ...sale(), cash: "9.00" });
      assert.notEqual(next.localCode, first.localCode, "a number is used once");
      answer(said(late));
      await slow;
      assert.deepEqual(await one.list(), [next]);
    });

    test(`a place that holds another sale is left alone by a ${late} (${where})`, async () => {
      const [one, other] = two();
      const kept = await enqueue(one, sale());
      const sent = [{ seq: kept.seq, key: "0".repeat(32) }];
      if (late === "waiting" || late === "refused") await other.mark(sent, { batch: "b", stands: late });
      else await other.remove(sent);
      assert.deepEqual(await one.list(), [kept]);
    });
  }

  test(`two tabs that keep a sale at once keep both (${where})`, async () => {
    const [one, other] = two();
    const kept = await Promise.all([enqueue(one, sale()), enqueue(other, sale()), enqueue(one, sale())]);
    assert.deepEqual(kept.map((row) => row.seq).sort(), [1, 2, 3]);
    assert.equal((await other.list()).length, 3);
  });
}

test("a number is above what an older client queued without counting", async () => {
  const [one] = TWO["two tabs"]();
  await enqueue(one, sale());
  const { rows } = indexedDB.tables.get("pos-offline");
  rows.set(7, { ...rows.get(1), seq: 7, key: "f".repeat(32) });
  assert.equal((await enqueue(one, sale())).localCode, "L-8");
});

/** What a tab with an older client does to the queue, over the same database:
 *  it numbers a sale from what waits, counts no number, and writes and deletes
 *  by place alone. */
const olderTab = () => {
  const table = () => indexedDB.tables.get("pos-offline");
  const change = async (work) => {
    if (!table()) await browserStore().list();
    table().turn = table().turn.then(() => work(table().rows));
    await table().turn;
  };
  return {
    append: async (row) => {
      let stored;
      await change((rows) => {
        const seq = Math.max(0, ...rows.keys()) + 1;
        stored = { ...row, seq, key: "a".repeat(32), localCode: `L-${seq}` };
        rows.set(seq, stored);
      });
      return stored;
    },
    put: (row) => change((rows) => rows.set(row.seq, row)),
    remove: (seqs) => change((rows) => { for (const seq of seqs) rows.delete(seq); }),
  };
};

// Review of 2026-12-26, 22:39: the new tab freed a place it had never counted.
for (const late of ["waiting", "approved"]) {
  test(`an older tab's late ${late} does not reach the sale that came after`, async () => {
    const [one] = TWO["two tabs"]();
    const older = olderTab();
    const first = await older.append(sale());
    assert.equal(await replay(one, async () => said("approved")), 1);
    const next = await enqueue(one, { ...sale(), cash: "9.00" });
    if (late === "waiting") await older.put({ ...first, batch: first.key, stands: "waiting" });
    else await older.remove([first.seq]);
    assert.deepEqual((await one.list()).filter((row) => row.key === next.key), [next]);
    assert.notEqual(next.seq, first.seq);
    assert.notEqual(next.localCode, first.localCode);
    const sent = [];
    const send = async (body) => { sent.push(...body.sales.map((each) => each.key)); return said("done"); };
    await replay(one, send);
    await replay(one, send);
    assert.equal(sent.filter((key) => key === next.key).length, 1);
    assert.deepEqual(await one.list(), []);
  });
}

test("a place whose number cannot be counted is not freed, and the batch keeps its key", async () => {
  const [one] = TWO["two tabs"]();
  const kept = await enqueue(one, sale());
  const keys = [];
  const done = async (_, key) => { keys.push(key); return said("done"); };
  const numbers = indexedDB.tables.get("pos-offline-numbers");
  numbers.written = () => { throw new Error("QuotaExceededError"); };
  await assert.rejects(replay(one, done));
  assert.deepEqual(await one.list(), [kept]);
  numbers.written = undefined;
  assert.equal(await replay(one, done), 1);
  assert.deepEqual(await one.list(), []);
  assert.equal(keys.length, 2);
  assert.equal(keys[1], keys[0]);
});

test("a refusal that is interrupted marks no sale of its batch, and the batch keeps its key", async () => {
  const [one] = TWO["two tabs"]();
  await enqueue(one, sale());
  await enqueue(one, sale());
  const keys = [];
  const refused = async (_, key) => { keys.push(key); return said("refused"); };
  const table = indexedDB.tables.get("pos-offline");
  // The tab goes once the first row is written: two reads and a write.
  let left;
  const send = async (...sent) => { left = 3; return refused(...sent); };
  table.written = () => { if (left > 0 && --left === 0) throw new Error("the tab was closed"); };
  await assert.rejects(replay(one, send));
  assert.deepEqual(standing(await one.list()), { waiting: 0, refused: 0 });
  assert.equal(await replay(one, refused), 0);
  assert.deepEqual(standing(await one.list()), { waiting: 0, refused: 2 });
  assert.equal(keys.length, 2);
  assert.equal(keys[1], keys[0]);
  assert.equal(await replay(one, refused), 0);
  assert.equal(keys.length, 2, "a refused batch is not sent again");
});

test("a file is one the door says it kept, with a text for an id", async () => {
  const upload = (became, body, { status = 200, request } = {}) =>
    fileOf(new Response(typeof body === "string" ? body : JSON.stringify(body), {
      status, headers: { ...(became && { [OUTCOME]: became }), ...(request && { [APPROVAL]: request }) },
    }));
  assert.equal(await upload("done", { id: "file" }), "file");
  assert.equal(await upload("approved; repeat", { id: "file" }), "file");
  for (const [became, body, more, code] of [
    // The older server's answer to an upload that waits: no outcome beside it.
    [undefined, { waiting: true, request: "one" }, { request: "one" }, "shell.write_unknown"],
    [undefined, { id: "file" }, {}, "shell.write_unknown"],
    ["waiting", { id: "one" }, { request: "one" }, "shell.write_waiting"],
    ["refused", { id: "one" }, {}, "shell.write_refused"],
    ["done", {}, {}, "shell.write_unknown"],
    ["done", { id: 7 }, {}, "shell.write_unknown"],
    ["done", { id: " " }, {}, "shell.write_unknown"],
    ["done", null, {}, "shell.write_unknown"],
    ["done", "<html>", {}, "shell.write_unknown"],
    [undefined, { code: "files.too_big" }, { status: 413 }, "files.too_big"],
    [undefined, "<html>", { status: 502 }, "shell.failed"],
  ]) await assert.rejects(upload(became, body, more), { code }, JSON.stringify([became, body]));
  // Both doors, a file's and a video's, go through it, and nothing else reads an upload.
  const surface = readFileSync(new URL("../src/surface.tsx", import.meta.url), "utf8");
  const sends = surface.slice(surface.indexOf("async function upload("));
  assert.match(sends.slice(0, sends.indexOf("\n  }\n")), /return fileOf\(await fetch\(video \? toServer\("\/api\/v1\/media"\) : toServer\("\/api\/v1\/files"\)/);
});

// The four names an answer's own field may have. A client that reads one from
// an answer takes a module's word for the door's, which was three of the faults
// this check is here for. What is left below is no answer's field.
const NAMES = "approved|refused|repeated|waiting";
const READS = [
  new RegExp(`[\\w)\\]!]\\s*(?:\\?\\.|\\.)\\s*(?:${NAMES})\\b(?!\\s*\\()`, "g"),
  new RegExp(`\\[\\s*["'\`](?:${NAMES})["'\`]\\s*\\]`, "g"),
  new RegExp(`(?:const|let|var|\\()\\s*\\{[^{}()=;]*\\b(?:${NAMES})\\b[^{}()=;]*\\}\\s*(?:=(?!=|>)|:|\\))`, "g"),
];
const NOT_AN_ANSWER = {
  // A dashboard card's own state, one of many in the answer of a read.
  "web/src/components/dashboard.tsx": ["card.refused"],
  // What `ask` of surface.tsx hands on (see `HANDED_ON`), kept in a name.
  "web/src/components/form.tsx": ["asked.refused"],
  "web/src/passkey.ts": ["started.refused"],
  // The words a till screen gives its queue, and the queue's own count.
  "web/src/pos-offline.tsx": ["named?.waiting", "named.waiting", "held().waiting", "held().refused"],
  // Whether an address was taken (phone).
  "phone/client/Connect.tsx": ["at.refused", "found.refused"],
  // A survey link that opened with a fault.
  "web/src/survey.tsx": ["props.refused"],
};

/** `{ answer, refused }` taken from `ctx.ask(...)`: `refused` there is an error
 *  the client made of the status or of the outcome, and not the answer's. */
const HANDED_ON = /=\s*await\s+(?:props\.)?(?:ctx\.)?ask\($|ask\([^;]*\)\.then\(\(\{[^{}]*\}\)$/;

/** The source without its comments, and the words it says without the text. */
const bare = (source) => source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "$1");

function readsIn(source) {
  const text = bare(source);
  const handedOn = (found) => {
    const start = text.lastIndexOf("\n", found.index) + 1;
    const rest = text.slice(start, found.index + found[0].length + 60);
    const call = rest.indexOf("ask(", found.index - start + found[0].length);
    return HANDED_ON.test(text.slice(start, found.index + found[0].length)) ||
      (call >= 0 && HANDED_ON.test(rest.slice(0, call + 4)));
  };
  return READS.flatMap((pattern) => [...text.matchAll(pattern)]).filter((found) => !handedOn(found)).map((found) => {
    const line = text.slice(text.lastIndexOf("\n", found.index) + 1, found.index + found[0].length);
    return line.trim();
  }).filter((line) => !/(?:t|say)\(\s*["'`][\w.${}]*$/.test(line) && !/["'`][\w.]*\.(?:approved|refused|repeated|waiting)$/.test(line));
}

test("the check sees a read however it is written", () => {
  for (const source of [
    "if (body.waiting) go();", "body?.refused", "(await read()).approved", "answer!.repeated", 'record["refused"]',
    "const { id, waiting } = body;", "const { waiting: held } = body;",
    "const { refused } = await response.json();", "receive: ({ refused }) => {}",
  ]) assert.equal(readsIn(source).length > 0, true, source);
  for (const source of [
    't("agents.outcome.waiting")', "// body.waiting", "waiting()", "const { answer, refused } = await props.ctx.ask(name, {});", 'outcome.became === "waiting"', "(refused ?? tell)(error)",
  ]) assert.deepEqual(readsIn(source), [], source);
});

test("no client file reads what became of a write from an answer", () => {
  const apps = new URL("../../", import.meta.url);
  const stale = new Map(Object.entries(NOT_AN_ANSWER).map(([file, reads]) => [file, new Set(reads)]));
  const found = [];
  for (const root of ["web/src", "phone/client"]) {
    for (const name of readdirSync(new URL(`${root}/`, apps), { recursive: true })) {
      if (!/\.tsx?$/.test(name)) continue;
      const file = `${root}/${name}`;
      for (const line of readsIn(readFileSync(new URL(file, apps), "utf8"))) {
        const known = (NOT_AN_ANSWER[file] ?? []).find((read) => line.endsWith(read));
        if (known) stale.get(file).delete(known);
        else found.push(`${file}: ${line}`);
      }
    }
  }
  assert.deepEqual(found, []);
  assert.deepEqual([...stale].filter(([, left]) => left.size > 0).map(([file, left]) => [file, ...left]), [], "no longer read");
});
