/** The bell asks notify.list even when the ticket fails, and a dead stream asks for a new one. */
import { readFileSync } from "node:fs";

const { BELL_AGAIN_AFTER_MS, listenBell } = await import("../src/bell.ts");

if (BELL_AGAIN_AFTER_MS !== 5000) throw new Error(`the wait is ${BELL_AGAIN_AFTER_MS}`);

function harness(ticket) {
  const calls = [];
  let current = null;
  let refresh = () => {};
  const opened = [];
  const hooks = {
    hasToken: () => true,
    ticket,
    open(name) {
      const listeners = {};
      const source = {
        name,
        close() {
          calls.push(`close:${name}`);
        },
        addEventListener(kind, listener) {
          listeners[kind] = listener;
        },
        fail() {
          listeners.error?.({});
        },
      };
      opened.push(source);
      return source;
    },
    list() {
      calls.push("list");
    },
    onNotice() {},
    setRefresh(list) {
      refresh = list;
      calls.push("refresh");
    },
    later(waitMs, run) {
      calls.push(`later:${waitMs}`);
      sourceLater = run;
    },
    own() {
      calls.push("own");
    },
    current: () => current,
    replace(source) {
      current = source;
    },
  };
  let sourceLater = () => {};
  return {
    calls,
    hooks,
    opened,
    refresh: () => refresh(),
    later: () => sourceLater(),
  };
}

const lost = harness(async () => {
  throw new Error("ticket down");
});
await listenBell(lost.hooks);
if (!lost.calls.includes("refresh")) throw new Error("a failed ticket left the bell with nothing to ask");
if (lost.opened.length !== 0) throw new Error("a failed ticket still opened a stream");
lost.refresh();
if (!lost.calls.includes("list")) throw new Error("opening the bell did not ask notify.list");

const live = harness(async () => ({ ticket: "t1" }));
await listenBell(live.hooks);
if (live.opened[0]?.name !== "t1") throw new Error("the stream was not opened with the ticket");
if (!live.calls.includes("list")) throw new Error("the bell did not ask for what it missed");
if (!live.calls.includes("own")) throw new Error("the stream is not closed when the page goes away");

live.opened[0].fail();
if (!live.calls.includes("close:t1")) throw new Error("a dead stream was left open");
if (!live.calls.includes(`later:${BELL_AGAIN_AFTER_MS}`)) {
  throw new Error("a dead stream did not wait for a new ticket");
}
let again = 0;
live.hooks.ticket = async () => {
  again += 1;
  return null;
};
live.later();
if (again !== 1) throw new Error("the wait did not ask for a new ticket");

// The stream ended and the first replacement ticket failed too.
await Promise.resolve();
live.hooks.ticket = async () => ({ ticket: "restored" });
live.later();
await Promise.resolve();
if (live.opened[1]?.name !== "restored") throw new Error("the bell stayed silent after recovery");

const replaced = harness(async () => ({ ticket: "t2" }));
await listenBell(replaced.hooks);
replaced.hooks.replace({ close() {}, addEventListener() {} });
replaced.opened[0].fail();
if (replaced.calls.includes("close:t2")) throw new Error("an old stream closed the new one");

const text = readFileSync(new URL("../src/main.tsx", import.meta.url), "utf8");
if (!text.includes("listenBell(")) throw new Error("the bell does not use the stream");

console.log("the bell asks notify.list even when the ticket fails, and a dead stream asks for a new one");
