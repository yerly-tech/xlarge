// What became of a write is what the door says beside its answer (review of
// 2026-12-26, 16:23): asked for again when it is not said, unknown when it is
// not learnt, and never read from a field of the answer.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { OUTCOME, learnt, outcomeOf } from "../src/write-key.ts";
import { batches, enqueue, memoryStore, replay, sendBatch, standing } from "../src/pos-queue.ts";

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
