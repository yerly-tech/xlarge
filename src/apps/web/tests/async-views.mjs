import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import * as solid from "solid-js";
import { reviewBatch } from "../src/assistant-step.ts";
import { listenBell } from "../src/bell.ts";
import * as protocol from "../src/protocol.ts";
import * as writes from "../src/write-key.ts";
import { asBefore, draftsOf } from "../src/drafts.ts";
import { fileShelf } from "../src/files.ts";
import { listAnswer } from "../src/list-answer.ts";

const { createRoot, createMemo, createSignal, flush, onCleanup } = solid;
const tick = () => new Promise((resolve) => setImmediate(resolve));
const pending = () => Promise.withResolvers();
const source = (file) => readFileSync(new URL("../src/" + file, import.meta.url), "utf8");

// Run the component's setup through its last handler before the JSX. Supply
// the door and browser APIs here so tests can deliver replies in either order.
function setup(file, start, end, expose, inputs = {}) {
  const text = source(file);
  const from = text.indexOf(start);
  const to = end ? text.indexOf(end, from) : text.length;
  assert.ok(from >= 0 && to > from, file + " setup");
  const scope = {
    createSignal, createMemo, onCleanup, createEffect: solid.createEffect, untrack: solid.untrack,
    language: () => "en", token: () => "here", headers: () => ({}),
    toServer: (path) => path, TYPING_PAUSE_MS: 250, ...inputs,
  };
  const body = stripTypeScriptTypes(text.slice(from, to).replaceAll("export ", ""));
  const run = new Function(...Object.keys(scope), body + "\nreturn {" + expose + "}");
  let dispose;
  const result = createRoot((stop) => {
    dispose = stop;
    return run(...Object.values(scope));
  });
  flush();
  return { ...result, dispose };
}

function chatState() {
  const start = "const [asked, setAsked]";
  const end = "/** Whether a conversation";
  const chat = source("chat.tsx");
  const globals = chat.slice(chat.indexOf(start), chat.indexOf(end));
  const names = [...globals.matchAll(/const \[(\w+, \w+)\] = createSignal/g)].map((m) => m[1]);
  return setup("chat.tsx", start, end, [...names, "forgetChats"].join(","));
}

function box(ctx, extra) {
  ctx.searchBoxes ??= new Map();
  return setup("components/table.tsx", "  const drawnOn =", "  const opens =", "lookFor", {
    props: { ctx }, p: () => ({ searchAction: "people.list" }), key: () => "people",
    searchable: () => true, ...extra,
  });
}

for (const change of ["redraw", "record", "filter"]) {
  test("typing just before a " + change + (change === "redraw" ? " keeps the search" : " change leaves the new rows alone"), async () => {
    const calls = [];
    const [, clearFault] = createSignal(false);
    let text;
    const ctx = {
      surface: () => "people", searchText: () => text, setSearchText: (_, next) => { text = next; },
      narrow: (_, action, input) => {
        clearFault(true);
        calls.push([action, input]);
      },
    };
    const view = box(ctx);
    view.lookFor(" Ada ");
    if (change === "record") text = undefined;
    if (change === "filter") text = "other";
    createRoot(() => view.dispose());
    await tick();
    assert.deepEqual(calls, change === "redraw" ? [["people.list", { query: "Ada" }]] : []);
  });
}

test("replacing a waiting review closes the old confirmation", async () => {
  const [step, replace] = createSignal({ outcome: "waiting" });
  const batch = createRoot(() => createMemo(() => {
    const group = reviewBatch({ steps: [step()] }, () => assert.fail("sent"), () => true, () => {});
    onCleanup(group.stop);
    return group;
  }));
  const card = batch().card(step());
  replace({ outcome: "waiting" });
  flush();
  assert.equal(await card.take(), false);
});

test("closing a picture releases its download", async () => {
  const released = [];
  const view = setup("renderer.tsx", "  const [url, setUrl]", "  return (\n    <Show", "url", {
    props: { id: "file" }, fetch: async () => new Response("picture"),
    URL: { createObjectURL: () => "photo", revokeObjectURL: (url) => released.push(url) },
  });
  await tick();
  assert.equal(view.url(), "photo");
  view.dispose();
  assert.deepEqual(released, ["photo"]);
});

test("clearing a group wins over its late answer", async () => {
  const group = pending();
  const props = {
    ctx: { filterLists: new Set(), surface: () => null, ask: () => group.promise },
    listInput: () => ({}), listAction: () => "items", typed: () => "", columns: () => [],
    onArranged: () => {},
  };
  const view = setup("components/list_arrange.tsx", "  const [first, setFirst]", "  const select =", "groups,apply", { props });
  const read = view.apply(["kind"]);
  await view.apply([]);
  group.resolve({ answer: { groups: [{ count: 8 }] } });
  await read;
  flush();
  assert.equal(view.groups(), null);
  view.dispose();
});

test("an address answer cannot repopulate a cleared box", async () => {
  const read = pending();
  let fire;
  const view = setup("components/field.tsx", "  const suggest =", "  const searchable =", "places,typedAddress", {
    p: () => ({ suggest: "places" }), name: () => "street", setTimeout: (run) => { fire = run; },
    props: { ctx: { setDraft() {}, ask: () => read.promise } },
  });
  view.typedAddress("road");
  fire();
  view.typedAddress("");
  read.resolve({ answer: { items: [{ displayName: "old" }] } });
  await tick();
  assert.deepEqual(view.places(), []);
  view.dispose();
});

test("a cancelled scan cannot fill the next form or stop its camera", async () => {
  const frame = pending();
  const second = pending();
  const stopped = [];
  const writes = [];
  let camera = 0;
  const view = setup("components/field.tsx", "  const [open, setOpen] = createSignal(false);\n  const [refused", "  return (\n    <div", "start,stop", {
    props: { ctx: { setDraft: (_, code) => writes.push(code) } },
    openCamera: async () => ++camera, closeCamera: (camera) => stopped.push(camera),
    readFrom: () => camera === 1 ? frame.promise : second.promise,
  });
  const scan = view.start({ play: async () => {} });
  await tick();
  view.stop();
  const next = view.start({ play: async () => {} });
  await tick();
  frame.resolve("old");
  await scan;
  assert.deepEqual(writes, []);
  assert.deepEqual(stopped, [1]);
  second.resolve("new");
  await next;
  assert.deepEqual(writes, ["new"]);
  assert.deepEqual(stopped, [1, 2]);
  view.dispose();
});

test("a late draft preserves a person's later words", async () => {
  const read = pending();
  let text = "ask";
  const ctx = {
    ask: () => read.promise, t: (key) => key, draft: () => ({ note: text }),
    setDraft: (_, next) => { text = next; },
  };
  const view = setup("components/field.tsx", "  const [busy, setBusy]", "  return (\n    <span", "draft", {
    name: () => "note", p: () => ({}), submitOf: () => "", props: { ctx },
  });
  const drafting = view.draft();
  text = "edited";
  read.resolve({ answer: { text: "generated" } });
  await drafting;
  assert.equal(text, "edited");
  view.dispose();
});

test("the bell stays silent after sign-out", async () => {
  let here = true;
  const ticket = pending();
  const listening = listenBell({
    hasToken: () => here, ticket: () => ticket.promise, setRefresh() {}, current: () => null,
    open: () => assert.fail("opened a stream for the last session"),
  });
  here = false;
  ticket.resolve({ ticket: "late" });
  await listening;
});

test("a lost survey reply shows a reason and allows retry", async () => {
  const view = setup("survey.tsx", "  const [answers, setAnswers]", "  return (\n    <div", "send,fault,busy", {
    props: {}, request: async () => { throw new Error("offline"); },
  });
  await view.send();
  flush();
  assert.equal(view.fault(), "recruitment.survey_unreadable");
  assert.equal(view.busy(), false);
  view.dispose();
});

test("the latest country wins even if the first price body is still loading", async () => {
  const [language, change] = createSignal("en");
  const slow = pending();
  const view = setup("site.tsx", "  const [prices, setPrices] = createSignal<Prices", "  return { prices, failed", "prices", {
    language, countryOf: (lang) => lang, fetch: async (path) => ({
      ok: true, json: () => path.endsWith("en") ? slow.promise : { currency: "new" },
    }),
  });
  await tick();
  change("fr");
  await tick();
  slow.resolve({ currency: "old" });
  await tick();
  assert.equal(view.prices().currency, "new");
  view.dispose();
});

// Quiet surfaces are the panels beside a screen.
function screen(inputs) {
  return setup("surface.tsx", "  const [surfaceId, setSurfaceId]", "  const view =",
    "apply,ctx,dispatch,model,notice,search,narrow,more,refresh,navigation,surfaceId,told,opening: () => navigating !== 0", {
      writeAt: (model, path, value) => ({ ...model, [path.slice(1)]: value }),
      ...protocol, ...writes, asBefore, draftsOf, fileShelf, listAnswer, quiet: true, section: () => null,
      home: () => "screen:home", events: {}, t: (key) => key, workspace: () => null,
      loadScreenWords: async () => {}, isRead: () => true, SIGN_IN: "screen:auth.sign-in",
      EXPORT: "export:", PICKER_PAGE: 200, wayIn: () => "", token: () => null,
      screenNext: () => null, throughEmpty: (read, _, cursor) => read(cursor),
      ...inputs,
    });
}

const drawn = { createSurface: { surfaceId: "people" } };
for (const method of ["search", "narrow"]) {
  test("a late " + (method === "search" ? "picker search" : "filter") + " cannot fill another record", async () => {
    const reply = pending();
    const view = screen({ request: () => reply.promise });
    view.apply(drawn);
    flush();
    const search = method === "search" ? view.search("people", "Ada") : view.narrow("people", "list", {});
    view.apply(drawn);
    flush();
    reply.resolve(Response.json({ rows: ["old"] }));
    await search;
    flush();
    assert.deepEqual(view.model(), {});
    view.dispose();
  });
}

test("a slow refusal cannot cover the latest screen", async () => {
  const first = pending();
  const view = screen({ request: (path, init) =>
    JSON.parse(init.body).action.name === "screen:first" ? first.promise : Promise.resolve(Response.json([drawn])) });
  const old = view.dispatch("screen:first");
  await tick();
  await view.dispatch("screen:people");
  first.resolve(Response.json({ code: "shell.failed" }, { status: 400 }));
  await old;
  flush();
  assert.equal(view.notice(), null);
  view.dispose();
});

test("an earlier account's late refusal cannot sign the next person out", async () => {
  let session = "first";
  const read = pending();
  const view = screen({ token: () => session, setToken: (next) => { session = next; }, request: () => read.promise });
  const asking = view.ctx.ask("items", {});
  session = "second";
  read.resolve(Response.json({}, { status: 401 }));
  await asking;
  assert.equal(session, "second");
  view.dispose();
});

test("a download that loses the connection shows its refusal", async () => {
  const view = screen({ fetch: async () => { throw new Error("offline"); } });
  assert.equal(await view.dispatch("export:people"), false);
  flush();
  assert.equal(view.notice().code, "shell.failed");
  view.dispose();
});

test("two modules arriving together both keep their words, without the previous language", async () => {
  const [dictionary, setDictionary] = createSignal({ previous: "old" });
  const view = setup("i18n.ts", "function loadDictionary", "export { language", "loadScreenWords,dictionary", {
    dictionary, setDictionary,
    fetch: async (path) => Response.json({ [path.split("=").at(-1)]: "word" }),
  });
  await Promise.all([view.loadScreenWords("a"), view.loadScreenWords("b")]);
  flush();
  assert.deepEqual(view.dictionary(), { a: "word", b: "word" });
  view.dispose();
});

test("the last chosen chat wins and the first is never marked read", async () => {
  const reads = { first: pending(), second: pending() };
  const [current, setCurrent] = createSignal(null);
  const seen = [];
  const view = setup("chat.tsx", "  const [rule, setRule]", "  const back =", "load", {
    ...chatState(), current, setCurrent, asked: () => null, setMine() {}, setView() {}, props: { shown: () => false },
    send: async (action, { id }) => {
      if (action === "talk.one") return reads[id].promise;
      if (action === "talk.seen") seen.push(id);
      return { ok: true, body: {} };
    },
  });
  const first = view.load("first");
  const second = view.load("second");
  reads.second.resolve({ ok: true, body: {} });
  await second;
  reads.first.resolve({ ok: true, body: { unread: true } });
  await first;
  flush();
  assert.equal(current().talk, "second");
  assert.deepEqual(seen, []);
  view.dispose();
});

test("leaving Messages while a support thread loads keeps the next visit clear", async () => {
  const read = pending();
  const [thread, setThread] = createSignal(null);
  const view = setup("helper.tsx", "  const [threads, setThreads]", "  // The list, asked", "openThread", {
    ask: () => read.promise, thread, setThread, setComposing() {}, open: () => true, tab: () => "messages",
  });
  const opening = view.openThread("first");
  view.dispose();
  read.resolve({ id: "first" });
  await opening;
  flush();
  assert.equal(thread(), null);
});

test("a stopped presence check cannot restore a departed colleague", async () => {
  const read = pending();
  const view = setup("presence.ts", "const IDLE_MS", "/** Drop this person", "watchPresence,stopPresence,presenceOf", {
    window: new EventTarget(),
    request: async (_, init) => JSON.parse(init.body).action === "presence.beat" ? Response.json({}) : read.promise,
  });
  view.watchPresence();
  await tick();
  view.stopPresence();
  read.resolve(Response.json({ rows: [{ id: "someone", state: "online" }] }));
  await tick();
  assert.equal(view.presenceOf("someone"), "offline");
  view.dispose();
});

test("the bell cannot bring read notices back from an older list", async () => {
  const replies = [pending(), pending()];
  let index = 0;
  const [bell, setBell] = createSignal([]);
  const view = setup("main.tsx", "  /** The bell as the server", "  /** Add notices", "reread", {
    bell, setBell, noticeKey: (notice) => notice.id, request: () => replies[index++].promise,
  });
  view.reread();
  view.reread();
  replies[1].resolve(Response.json({ rows: [] }));
  await tick();
  replies[0].resolve(Response.json({ rows: [{ id: "read" }] }));
  await tick();
  assert.deepEqual(bell(), []);
  view.dispose();
});

test("a blocked permission prompt reports that notifications could not be enabled", async () => {
  const view = setup("push.ts", "export async function subscribeHere", "async function ask(", "subscribeHere", {
    navigator: { serviceWorker: {} }, window: { PushManager: {}, Notification: {} },
    Notification: { requestPermission: async () => { throw new Error("blocked"); } },
  });
  assert.equal(await view.subscribeHere(), "failed");
  view.dispose();
});

test("a sign-up code does not advance a different email to verification", async () => {
  const read = pending();
  const view = setup("signup.tsx", "  const [email, setEmail]", "  return (\n    <", "askForCode,setEmail,sent", {
    props: { about: {} }, fetch: () => read.promise,
  });
  view.setEmail("first");
  flush();
  const sending = view.askForCode();
  view.setEmail("second");
  flush();
  read.resolve(Response.json({ minutes: 10 }));
  await sending;
  flush();
  assert.equal(view.sent(), false);
  view.dispose();
});

test("switching companies twice leaves the last company selected", async () => {
  const { switchedCompany } = await import("../src/switch_company.ts");
  const first = pending();
  const calls = [];
  const view = setup("company.tsx", "  const [current, setCurrent]", "  return (", "current,choose", {
    switchedCompany, workspace: () => ({ currentCompany: "a" }), props: {},
    request: async (_, init) => {
      const { company } = JSON.parse(init.body).context;
      calls.push(company);
      return company === "b" ? first.promise : { ok: true };
    },
  });
  const b = view.choose("b");
  flush();
  const c = view.choose("c");
  await tick();
  assert.deepEqual(calls, ["b"]);
  first.resolve({ ok: true });
  await Promise.all([b, c]);
  flush();
  assert.deepEqual(calls, ["b", "c"]);
  assert.equal(view.current(), "c");
  view.dispose();
});

test("a signature arriving on another record cannot submit or release that form", async () => {
  const signing = pending();
  let record = { id: "one" };
  const calls = [];
  const ctx = {
    model: () => ({ helper: "local", digestAction: "digest" }),
    about: () => record, draft: () => ({ code: "pair" }),
    setBusy: (value) => calls.push(value), send: () => calls.push("sent"),
  };
  const view = setup("components/form.tsx", "async function pairOnThisComputer", "async function signatureFromCard",
    "pairOnThisComputer", { atPath: (model) => model, signatureFromCard: () => signing.promise });
  const done = view.pairOnThisComputer(ctx, { properties: { submit: "save" } }, "/sign");
  record = { id: "two" };
  signing.resolve({ signature: "signed" });
  await done;
  assert.deepEqual(calls, [true]);
  view.dispose();
});

test("leaving a record while inserting a ready text keeps the new draft untouched", async () => {
  const read = pending();
  const writes = [];
  const ctx = {
    surface: () => "page", about: () => ({ id: "one" }), t: (name) => name,
    draft: () => ({}), setDraft: (_, text) => writes.push(text),
    ask: (action) => action === "fill" ? read.promise : Promise.resolve({}),
  };
  const props = { ctx, offer: { fill: "fill" }, component: { properties: { field: "body" } } };
  const view = setup("components/field.tsx", "  const [texts, setTexts]", "  return (\n    <Show", "insert", {
    name: () => "body", props,
  });
  const inserting = view.insert("text");
  view.dispose();
  read.resolve({ answer: { text: "old" } });
  await inserting;
  assert.deepEqual(writes, []);
});

test("a closed chart stops resizing", () => {
  let resize;
  const frames = new Set();
  const view = setup("components/chart.tsx", "  const [wide, setWide]", "  const [focused, setFocused]",
    "measured", {
      points: () => [1],
      ResizeObserver: class {
        constructor(callback) { resize = callback; }
        observe() {}
        disconnect() {}
      },
      requestAnimationFrame: () => { frames.add(1); return 1; },
      cancelAnimationFrame: (id) => frames.delete(id),
    });
  view.measured({});
  resize();
  view.dispose();
  assert.equal(frames.size, 0);
});

test("a refresh from the old record cannot overtake navigation", async () => {
  const open = pending();
  const requests = [];
  const view = screen({
    request: async (_, init) => {
      const name = JSON.parse(init.body).action.name;
      requests.push(name);
      return name === "screen:next" ? open.promise : Response.json([drawn]);
    },
  });
  view.apply(drawn);
  flush();
  const leaving = view.dispatch("screen:next");
  await tick();
  await view.refresh();
  open.resolve(Response.json([{ createSurface: { surfaceId: "next" } }]));
  await leaving;
  flush();
  assert.deepEqual(requests, ["screen:next"]);
  assert.equal(view.ctx.surface(), "next");
  view.dispose();
});

test("a saved grouping immediately shows its own search", () => {
  const [typed, update] = createSignal("old");
  const inputs = [];
  const props = {
    typed, listKey: () => "list", listInput: () => ({}), listAction: () => "list",
    columns: () => [], searchable: () => true, onArranged() {},
    ctx: {
      filterLists: new Set(), surface: () => null, setSearchText: (_, value) => update(value),
      narrow: (_, __, input) => inputs.push(input),
      ask: async (_, { input }) => { inputs.push(input); return {}; },
    },
  };
  const view = setup("components/list_arrange.tsx", "  const [first, setFirst]", "  const select =", "setKept,useFilter", { props });
  view.setKept([{ id: "one", spec: { query: "new", by: ["kind"] } }]);
  flush();
  view.useFilter("one");
  assert.deepEqual(inputs, [{ query: "new" }, { query: "new" }]);
  view.dispose();
});

test("the next message stays in the box when the first is sent", async () => {
  const sent = pending();
  const [current, setCurrent] = createSignal({ talk: "one", other: { id: "other" } });
  const view = setup("chat.tsx", "  const [rule, setRule]", "  const back =", "post,setRule,setDraft,draft", {
    ...chatState(), current, setCurrent, asked: () => null, setMine() {}, setView() {}, props: { shown: () => false },
    send: async (action) => action === "talk.write_to" ? sent.promise : { ok: true, body: {} },
  });
  view.setRule({ accepted: true });
  view.setDraft("message");
  flush();
  const posting = view.post();
  view.setDraft("next");
  flush();
  sent.resolve({ ok: true, body: { talk: "one" } });
  await posting;
  flush();
  assert.equal(view.draft(), "next");
  view.dispose();
});

test("typing more in Help keeps earlier results out", async () => {
  const first = pending();
  let fire;
  const [found, setFound] = createSignal(null);
  const view = setup("helper.tsx", "  function search(text:", "  function fromAsk", "search", {
    setFound, setQuery() {}, setTimeout: (run) => { fire = run; }, pause: undefined,
    articleTurn: 0, asked: 0, ask: () => first.promise,
  });
  view.search("ad");
  fire();
  view.search("ada");
  first.resolve({ rows: ["old"] });
  await tick();
  assert.equal(found(), null);
  view.dispose();
});

test("a candidate cannot be applied to an edited question", async () => {
  const rights = pending();
  const requests = [];
  let text = "first";
  const [asking, setAsking] = createSignal(false);
  const view = setup("helper.tsx", "  async function choose(candidate", "  async function read(", "choose", {
    question: () => text, generation: 1, asking, setAsking, chosen: () => [], setChosen() {}, setFailed() {},
    rightsFor: () => rights.promise, props: {}, send: async (_, body) => {
      requests.push(body);
      return { ok: false, body: {} };
    },
  });
  const choosing = view.choose({ id: "one" });
  text = "second";
  rights.resolve("read");
  await choosing;
  flush();
  assert.deepEqual(requests, []);
  assert.equal(asking(), false);
  view.dispose();
});

test("a late logo failure cannot hide the replacement", async () => {
  const old = pending();
  const [language, change] = createSignal("en");
  const view = setup("shell/menu.tsx", "  const [address, setAddress]", "  return address;", "address", {
    language, workspace: () => ({ workspace: { logo: "id" } }), headers: (lang) => lang,
    fetch: async (_, init) => init.headers === "en" ? old.promise : new Response("logo"),
    URL: { createObjectURL: () => "new", revokeObjectURL() {} },
  });
  change("de");
  await tick();
  old.reject(new Error("offline"));
  await tick();
  assert.equal(view.address(), "new");
  view.dispose();
});

test("a demo that opens late cannot take a visitor away from a new page", async () => {
  const read = pending();
  let page = "first";
  const visits = [];
  const view = setup("frontpage.tsx", "  async function open(kind:", "  return (\n    <div", "open", {
    fetch: () => read.promise, setBusy() {}, busy: () => false, setRefusal() {},
    place: () => page, window: { location: { assign: (url) => visits.push(url) } },
  });
  const opening = view.open("first");
  page = "other";
  read.resolve(Response.json({ host: "demo", session: "demo" }));
  await opening;
  assert.deepEqual(visits, []);
  view.dispose();
});

test("a queued till cannot start replay as someone else", async () => {
  let person = "one";
  const stored = pending();
  const calls = [];
  const view = setup("pos-offline.tsx", "  let reading = 0;", "  createEffect(", "settle", {
    props: { screen: () => "till" }, spec: () => ({ action: "flush" }), token: () => person, bag: () => ({}), navigator: {},
    storeLine: () => stored.promise, lineIsUp: () => true,
    replay: async () => { calls.push(person); return 1; }, queueChanged() {},
  });
  const flushing = view.settle();
  await tick();
  person = "two";
  stored.resolve();
  await flushing;
  assert.deepEqual(calls, []);
  view.dispose();
});

test("a preview error arriving after the fields were cleared stays hidden", async () => {
  const [draft, change] = createSignal({ name: "first" });
  const body = pending();
  let fire;
  const view = setup("renderer.tsx", "  const [address, setAddress]", "  const title =", "refused,drawing", {
    props: { ctx: { draft } }, p: () => ({ draft: ["name"], action: "export:page" }),
    PREVIEW_PAUSE_MS: 600, setTimeout: (run) => { fire = run; },
    fetch: async () => ({ ok: false, json: () => body.promise }),
  });
  fire();
  await tick();
  change({});
  flush();
  body.resolve({ code: "old" });
  await tick();
  assert.equal(view.refused(), null);
  assert.equal(view.drawing(), false);
  view.dispose();
});

test("leaving a field cannot advance a closed wizard", () => {
  const box = new EventTarget();
  box.matches = () => true;
  const document = new EventTarget();
  document.activeElement = box;
  const view = setup("typing.ts", "let turn =", null, "onceFree", { document, HTMLElement: EventTarget });
  document.dispatchEvent(new Event("input"));
  let moved = false;
  const cancel = view.onceFree(() => { moved = true; });
  cancel?.();
  box.dispatchEvent(new Event("focusout"));
  assert.equal(moved, false);
  view.dispose();
});

test("a dismissed field explanation cannot pop back open", async () => {
  const read = pending();
  const document = new EventTarget();
  const view = setup("mark.tsx", "  const [open, setOpen]", "  return (\n    <span", "open,show,attach: (box) => root = box", {
    document, Node: EventTarget, props: { article: "help" }, firstParagraph: () => read.promise,
  });
  view.attach({ isConnected: true, contains: () => false });
  view.show();
  document.dispatchEvent(new Event("pointerdown"));
  read.resolve({ title: "old", paragraph: "old" });
  await tick();
  assert.equal(view.open(), false);
  view.dispose();
});

test("signing in shows a notice if the menu cannot load", async () => {
  let session = null;
  const view = screen({
    request: async () => Response.json({ token: "new" }),
    token: () => session, setToken: (next) => { session = next; },
    describe: async () => { throw new Error("offline"); },
  });
  assert.equal(await view.dispatch("auth.sign_in"), false);
  flush();
  assert.equal(view.notice().code, "shell.failed");
  view.dispose();
});

function support(send, ask = async () => null) {
  const [thread, setThread] = createSignal(null);
  return setup("helper.tsx", "  const [threads, setThreads]", "  // The list, asked",
    "post,draft,setDraft,refused,leaveMessages,thread,openThread,startWriting,listThreads,listSent,threads,sent", {
      thread, setThread, composing: () => true, setComposing() {}, setTab() {}, props: { screen: () => null, tell() {} },
      send, ask, open: () => true, tab: () => "messages",
    });
}

for (const ok of [true, false]) {
  test("leaving Messages " + (ok ? "clears a sent team draft" : "keeps a refused team draft"), async () => {
    const answer = pending();
    const reads = [];
    const view = support(() => answer.promise, async (name) => { reads.push(name); });
    view.setDraft("hello");
    flush();
    const posted = view.post();
    view.leaveMessages();
    answer.resolve({ ok, body: { id: "one", code: "shell.failed" } });
    await posted;
    flush();
    assert.equal(view.draft(), ok ? "" : "hello");
    assert.equal(view.refused(), ok ? null : "shell.failed");
    assert.deepEqual(reads, ok ? ["support.threads", "support.thread"] : []);
    view.dispose();
  });
}

test("a team reply cannot open over the next thread or clear its draft", async () => {
  const sent = pending();
  const view = support(() => sent.promise, async (_, { id }) => ({ id }));
  await view.openThread("one");
  flush();
  view.setDraft("hello");
  flush();
  const post = view.post();
  await view.openThread("two");
  flush();
  view.setDraft("next");
  flush();
  sent.resolve({ ok: true, body: { id: "one" } });
  await post;
  flush();
  assert.equal(view.thread().id, "two");
  assert.equal(view.draft(), "next");
  view.dispose();
});

function comments(ctx) {
  return setup("renderer.tsx", "  const composeKey =", "  const toggle = (person:",
    "post,takeBack,reactOn,text,setCompose", {
      props: { ctx, component: { id: "notes" } }, p: () => ({ kind: "partner" }),
      value: () => "", around: () => ({}),
    });
}

for (const edit of ["", "next"]) {
  test("a repeated comment after a redraw " + (edit ? "preserves edits" : "clears the sent draft"), async () => {
    let pages = 0;
    const keys = [];
    const view = screen({
      isRead: (name) => name !== "talk.write", typedInto: (d, k, v) => ({ ...d, [k]: v }),
      request: async (_, init) => {
        if (JSON.parse(init.body).action.name === "talk.write") {
          keys.push(init.headers["idempotency-key"]);
          if (keys.length === 1) throw new Error("lost");
          return Response.json({}, { headers: { "x-xl-outcome": "done; repeat" } });
        }
        if (JSON.parse(init.body).action.name === "mail.templates") return Response.json({});
        if (++pages === 2) note.dispose();
        return Response.json([drawn]);
      },
    });
    await view.dispatch("screen:people", { id: "one" });
    flush();
    const note = comments(view.ctx);
    note.setCompose({ text: "once" });
    flush();
    await note.post();
    flush();
    assert.equal(note.text(), "once");
    const sending = note.post();
    if (edit) note.setCompose({ text: edit });
    flush();
    await sending;
    await tick();
    assert.ok(keys[0]);
    assert.equal(keys[0], keys[1]);
    assert.equal(note.text(), edit);
    assert.ok(pages >= 2);
    note.dispose();
    view.dispose();
  });
}

for (const method of ["takeBack", "reactOn"]) {
  test("a comment " + (method === "takeBack" ? "withdrawal" : "reaction") + " updates the same record only", async () => {
    for (const same of [true, false]) {
      const result = pending();
      let id = "one";
      let reads = 0;
      const note = comments({
        about: () => ({ id }), surface: () => "people", send: () => result.promise,
        refresh: () => reads++, ask: async () => ({}),
      });
      const posting = note[method]("message", "emoji");
      note.dispose();
      if (!same) id = "two";
      result.resolve(true);
      await posting;
      assert.equal(reads, Number(same));
    }
  });
}

function chats(send, extra = {}) {
  const state = extra.state ?? chatState();
  const { current, setCurrent, setAsked, view, setView } = state;
  const alerts = [];
  const props = { shown: () => false, tell: (code) => alerts.push(code) };
  const chat = setup("chat.tsx", "  const [rule, setRule]", "  const back =",
    "post,postChannel,joinChannel,reactTo,accept,takeBack,load,changeConversation,openOne,openChannel,setOpenChannel,list,channelsOf,channels,rule,setRule,draft,setDraft,refused",
    { ...state, props, send, mineOf: (v) => v ?? [], ...extra });
  chat.setRule({ accepted: true });
  flush();
  return { ...chat, state, current, setCurrent, setAsked, alerts, view, back() {
    chat.changeConversation();
    setCurrent(null);
    chat.setOpenChannel(null);
    setView("list");
    flush();
  } };
}

const person = { talk: "one", other: { id: "a" } };
const room = { id: "one", name: "office", joined: true, rows: [] };
const yes = (body = {}) => ({ ok: true, body });
const no = { ok: false, body: { code: "shell.failed" } };

for (const channel of [false, true]) {
  const label = channel ? "channel" : "personal";
  const write = channel ? "talk.channel_write" : "talk.write_to";
  test("Back keeps a refused " + label + " message for its recipient alone", async () => {
    const answer = pending();
    const chat = chats(async (name) => name === write ? answer.promise : yes());
    const open = () => channel ? chat.setOpenChannel(room) : chat.setCurrent(person);
    open();
    flush();
    chat.setDraft("hello");
    flush();
    const posting = channel ? chat.postChannel() : chat.post();
    chat.back();
    chat.setCurrent({ talk: "two", other: { id: "b" } });
    flush();
    assert.equal(chat.draft(), "");
    chat.setDraft("next");
    flush();
    answer.resolve(no);
    await posting;
    flush();
    assert.equal(chat.draft(), "next");
    chat.back();
    open();
    flush();
    assert.equal(chat.draft(), "hello");
    assert.equal(chat.refused(), no.body.code);
    chat.dispose();
  });

  test("Back updates the " + label + " list without reopening a sent message", async () => {
    const answer = pending();
    const reads = [];
    const chat = chats(async (name) => {
      if (name === write) return answer.promise;
      reads.push(name);
      return yes();
    });
    if (channel) chat.setOpenChannel(room);
    else chat.setCurrent(person);
    flush();
    chat.setDraft("hello");
    flush();
    const posting = channel ? chat.postChannel() : chat.post();
    chat.back();
    answer.resolve(yes({ talk: "one" }));
    await posting;
    flush();
    assert.ok(reads.includes(channel ? "talk.channels" : "talk.mine"));
    assert.equal(chat.current(), null);
    assert.equal(chat.openChannel(), null);
    chat.dispose();
  });
}

for (const method of ["joinChannel", "reactTo", "takeBack", "accept"]) {
  test("Back still reports a refused " + ({ joinChannel: "channel join", reactTo: "reaction", takeBack: "withdrawal", accept: "rule acceptance" })[method], async () => {
    const answer = pending();
    const chat = chats(() => answer.promise);
    if (method === "takeBack") chat.setCurrent(person);
    else if (method !== "accept") chat.setOpenChannel({ ...room, joined: method !== "joinChannel" });
    flush();
    const writing = chat[method]("note", "emoji");
    chat.back();
    answer.resolve(no);
    await writing;
    flush();
    assert.deepEqual(chat.alerts, [no.body.code]);
    chat.dispose();
  });
}

test("accepting the rule and going Back updates it without opening the people list", async () => {
  const answer = pending();
  const chat = chats(async (name) => name === "talk.accept_rule" ? answer.promise : yes());
  chat.setRule({ accepted: false });
  flush();
  const accepting = chat.accept();
  chat.back();
  answer.resolve(yes({ rule: { accepted: true } }));
  await accepting;
  flush();
  assert.ok(chat.rule().accepted);
  assert.equal(chat.view(), "list");
  chat.dispose();
});

test("the bell keeps an open chat and its draft when the read fails", async () => {
  const streams = new Set();
  class Stream extends EventTarget {
    constructor() { super(); streams.add(this); }
    close() { streams.delete(this); }
  }
  let fail = true;
  const chat = chats(async (name) => {
    if (name === "notify.ticket") return yes({ ticket: "one" });
    if (name === "talk.one") return fail ? no : yes({ ...person, rows: [{ text: "later" }] });
    return yes();
  }, { EventSource: Stream, props: { shown: () => true } });
  chat.setCurrent(person);
  await tick();
  chat.setDraft("keep");
  await tick();
  const [stream] = streams;
  assert.ok(stream);
  chat.setAsked("one");
  await tick();
  assert.ok(streams.has(stream));
  assert.equal(chat.draft(), "keep");
  fail = false;
  stream.dispatchEvent(new Event("changed"));
  await tick();
  assert.equal(chat.current().rows[0].text, "later");
  chat.dispose();
  assert.equal(streams.size, 0);
});

for (const first of ["screen first", "words first", "words before the first screen"]) {
  test("a language change follows navigation with " + first, async () => {
    let lang = "en";
    const page = pending();
    const words = pending();
    const calls = [];
    const dictionaries = [];
    const surface = screen({
      language: () => lang, loadScreenWords: async (name) => dictionaries.push([name, lang]),
      request: async (_, init) => {
        const { name, context } = JSON.parse(init.body).action;
        calls.push([name, context.id, lang]);
        return calls.length === 1 ? page.promise : Response.json([drawn]);
      },
    });
    if (first !== "words before the first screen") surface.apply({ createSurface: { surfaceId: "home" } });
    flush();
    const shell = setup("main.tsx", "  async function switchTo(", "  /** Open a screen from", "switchTo", {
      surface, language: () => lang, setLanguage: (next) => { lang = next; }, setFailed() {},
      home: () => "screen:home", words: () => words.promise,
    });
    const opening = surface.dispatch("screen:people", { id: "a" });
    await tick();
    const switching = shell.switchTo("de");
    if (first !== "screen first") {
      words.resolve();
      await tick();
    }
    page.resolve(Response.json([drawn]));
    await opening;
    await tick();
    words.resolve();
    await switching;
    await tick();
    assert.deepEqual(calls, [["screen:people", "a", "en"], ["screen:people", "a", "de"]]);
    assert.deepEqual(dictionaries.at(-1), ["screen:people", "de"]);
    assert.equal(surface.surfaceId(), "people");
    shell.dispose();
    surface.dispose();
  });
}

test("a redraw asks once for the search typed just before it", async () => {
  let text;
  const calls = [];
  const ctx = {
    surface: () => "people", searchText: () => text, setSearchText: (_, next) => { text = next; },
    narrow: (_, __, input) => calls.push(input),
  };
  const old = box(ctx);
  old.lookFor("Ada");
  old.dispose();
  const next = box(ctx);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(calls, [{ query: "Ada" }]);
  next.dispose();
});

for (const change of ["Back", "sign-out"]) {
  test(change + " during the workspace read starts the bell only for the signed-in person", async () => {
    let session = null;
    const workspace = pending();
    const bells = [];
    const view = screen({
      token: () => session, setToken: (next) => { session = next; }, describe: () => workspace.promise,
      events: { signedIn: () => bells.push(session) },
      request: async (_, init) => JSON.parse(init.body).action.name === "auth.sign_in"
        ? Response.json({ token: "new" }) : Response.json([drawn]),
    });
    const signIn = view.dispatch("auth.sign_in");
    await tick();
    assert.equal(session, "new");
    await view.dispatch("screen:people");
    if (change === "sign-out") session = null;
    workspace.resolve(true);
    await signIn;
    flush();
    assert.deepEqual(bells, change === "Back" ? ["new"] : []);
    assert.equal(view.surfaceId(), "people");
    view.dispose();
  });
}

for (const change of ["leaving", "switching accounts"]) {
  test(change + " between two batches continues only for the same seller", async () => {
    const queue = await import("../src/pos-queue.ts");
    const store = queue.memoryStore();
    for (const till of ["one", "two"]) await queue.enqueue(store, { till, lines: [] });
    let session = "one";
    let spec = { action: "flush" };
    const calls = [];
    const view = setup("pos-offline.tsx", "  let reading = 0;", "  createEffect(", "settle", {
      spec: () => spec, token: () => session, bag: () => store, navigator: {}, ...queue,
      props: { screen: () => spec ? "till" : "other" }, OFFLINE_QUEUE: "queue", PROTOCOL_VERSION: "1.0",
      storeLine: async () => {}, lineIsUp: () => true, queueChanged() {},
      request: async (_, init) => {
        const { context, surfaceId } = JSON.parse(init.body).action;
        calls.push([context.till, surfaceId]);
        if (change === "leaving") spec = null;
        else session = "two";
        return Response.json({}, { headers: { "x-xl-outcome": "done" } });
      },
    });
    await view.settle();
    assert.deepEqual(calls, change === "leaving" ? [["one", "till"], ["two", "till"]] : [["one", "till"]]);
    assert.equal((await store.list()).length, 2 - calls.length);
    view.dispose();
  });
}

for (const method of ["save", "publish", "drop"]) {
  test("a redrawn list learns the result of a filter " + method, async () => {
    for (const refused of [undefined, no.body]) {
      const reply = pending();
      const alerts = [];
      let written = false;
      const ctx = {
        surface: () => "people", tell: (error) => alerts.push(error), filterLists: new Set(),
        ask: async (name) => name === "filters.read"
          ? { answer: { filters: written && method === "drop" ? [] : [{ id: "one", name: written ? "after" : "before" }] } }
          : reply.promise,
      };
      const list = () => setup("components/list_arrange.tsx", "  const [first, setFirst]", "  const select =",
        "save,publish,drop,setFilterName,setChosen,kept", {
          asFilters: (rows) => rows, props: { ctx, typed: () => "" },
        });
      const old = list();
      old.setFilterName("after");
      old.setChosen("one");
      await tick();
      const posting = old[method]();
      old.dispose();
      const next = list();
      await tick();
      written = true;
      reply.resolve({ refused });
      await posting;
      await tick();
      if (refused) assert.deepEqual(alerts, [refused]);
      else assert.equal(next.kept()[0]?.name, method === "drop" ? undefined : "after");
      next.dispose();
    }
  });
}

test("a company switch still refreshes after the select is redrawn", async () => {
  const { switchedCompany } = await import("../src/switch_company.ts");
  const first = pending();
  const calls = [];
  const view = setup("company.tsx", "  const [current, setCurrent]", "  return (", "choose", {
    switchedCompany, workspace: () => ({ currentCompany: "a" }), props: { onSwitched: () => calls.push("refresh") },
    request: async (_, init) => {
      const { company } = JSON.parse(init.body).context;
      calls.push(company);
      return company === "b" ? first.promise : { ok: true };
    },
  });
  const b = view.choose("b");
  await view.choose("c");
  view.dispose();
  first.resolve({ ok: true });
  await b;
  assert.deepEqual(calls, ["b", "c", "refresh"]);
});

test("a demo refusal stays available after a visitor changes page", async () => {
  const reply = pending();
  let page = "first";
  const errors = [];
  const view = setup("frontpage.tsx", "  async function open(kind:", "  return (\n    <div", "open", {
    fetch: () => reply.promise, setBusy() {}, busy: () => false, setRefusal: (error) => errors.push(error),
    place: () => page,
  });
  const opening = view.open("first");
  page = "other";
  reply.resolve(Response.json(no.body, { status: 400 }));
  await opening;
  assert.deepEqual(errors.at(-1), no.body);
  view.dispose();
});

for (const action of ["save", "correction", "save without a destination"]) {
  test("a late " + action + " reports its result without touching the new screen", async () => {
    const reply = pending();
    const calls = [];
    const view = screen({
      isRead: (name) => name.startsWith("screen:"),
      request: async (_, init) => {
        const { name, context } = JSON.parse(init.body).action;
        calls.push([name, context.id]);
        if (name === "update") return reply.promise;
        return Response.json([drawn]);
      },
    });
    await view.dispatch("screen:people", { id: "one" });
    flush();
    const writing = action === "correction" ? view.ctx.correct("update", "one", () => ({ id: "one" }))
      : view.dispatch("update", { id: "one" }, action === "save" ? "screen:old" : undefined);
    await view.dispatch("screen:people", { id: "two" });
    flush();
    const done = action === "save without a destination";
    reply.resolve(done
      ? Response.json({ said: { code: "saved" } }, { headers: { "x-xl-outcome": "done" } })
      : Response.json({}, { headers: { "x-xl-outcome": "waiting", "x-xl-approval": "pending" } }));
    await writing;
    await tick();
    if (done) assert.equal(view.told()?.code, "saved");
    else assert.equal(view.told()?.request, "pending");
    assert.deepEqual(calls, [
      ["screen:people", "one"], ["update", "one"], ["screen:people", "two"],
    ]);
    view.dispose();
  });
}

test("a late save refusal is told on the page without marking a new record", async () => {
  const reply = pending();
  const view = screen({
    request: async (_, init) => JSON.parse(init.body).action.name === "update" ? reply.promise : Response.json([drawn]),
  });
  const save = view.dispatch("update");
  await view.dispatch("screen:people", { id: "two" });
  reply.resolve(Response.json({ code: "shell.failed", field: "name" }, { status: 400 }));
  await save;
  flush();
  assert.equal(view.notice()?.code, "shell.failed");
  assert.deepEqual(view.ctx.errors(), {});
  view.dispose();
});

test("a newer reaction cannot swallow a refusal of the first", async () => {
  const first = pending();
  const chat = chats(async (_, { emoji }) => emoji === "first" ? first.promise : yes({ mine: ["next"] }));
  chat.setOpenChannel({ ...room, rows: [{ id: "note" }] });
  flush();
  const before = chat.reactTo("note", "first");
  await chat.reactTo("note", "next");
  first.resolve(no);
  await before;
  flush();
  assert.equal(chat.refused(), "shell.failed");
  assert.deepEqual(chat.openChannel().rows[0].myReactions, ["next"]);
  chat.dispose();
});

test("a reply to the team clears only the draft in its own thread", async () => {
  const answer = pending();
  const view = support(() => answer.promise, async (_, { id }) => ({ id }));
  await view.openThread("one");
  flush();
  view.setDraft("same");
  flush();
  const post = view.post();
  await view.openThread("two");
  flush();
  assert.equal(view.draft(), "");
  view.setDraft("same");
  flush();
  answer.resolve(yes({ id: "one" }));
  await post;
  flush();
  assert.equal(view.draft(), "same");
  await view.openThread("one");
  flush();
  assert.equal(view.draft(), "");
  view.dispose();
});

test("a newly typed team message survives even when the words are the same", async () => {
  const answer = pending();
  const view = support(() => answer.promise, async (_, { id }) => ({ id }));
  view.setDraft("same");
  flush();
  const post = view.post();
  view.setDraft("same");
  flush();
  answer.resolve(yes({ id: "one" }));
  await post;
  flush();
  assert.equal(view.draft(), "same");
  assert.equal(view.thread(), null);
  view.dispose();
});

test("a change on the old chat stream cannot cancel a choice in the bell", async () => {
  let stream;
  const choice = pending();
  class Stream extends EventTarget {
    constructor() { super(); stream = this; }
    close() {}
  }
  const chat = chats(async (name, { id }) => {
    if (name === "notify.ticket") return yes({ ticket: "one" });
    if (name === "talk.one" && id === "two") return choice.promise;
    return yes(person);
  }, { EventSource: Stream, props: { shown: () => true } });
  chat.setCurrent(person);
  await tick();
  chat.setAsked("two");
  await tick();
  stream.dispatchEvent(new Event("changed"));
  await tick();
  choice.resolve(yes({ other: { id: "b" } }));
  await tick();
  assert.equal(chat.current().talk, "two");
  chat.dispose();
});

test("a code request reports which address received it after the field changes", async () => {
  const reply = pending();
  const form = setup("signup.tsx", "  const [email, setEmail]", "  return (\n    <", "askForCode,setEmail,said", {
    props: { about: {} }, fetch: () => reply.promise,
  });
  form.setEmail("first");
  flush();
  const asking = form.askForCode();
  form.setEmail("other");
  flush();
  reply.resolve(Response.json({ minutes: 5 }));
  await asking;
  flush();
  assert.equal(form.said()?.params.email, "first");
  form.dispose();
});

test("a queued sale cannot start sending for the next seller", async () => {
  let session = "first";
  const sent = [];
  const view = setup("pos-offline.tsx", "  let reading = 0;", "  createEffect(", "settle", {
    props: { screen: () => "till" }, spec: () => ({ action: "flush" }), token: () => session,
    bag: () => ({}), navigator: {}, storeLine: async () => {}, lineIsUp: () => true,
    replay: async () => { sent.push(session); return 1; }, queueChanged() {},
  });
  const queued = view.settle();
  session = "second";
  await queued;
  assert.deepEqual(sent, []);
  view.dispose();
});

for (const ok of [true, false]) {
  test("reopening the bubble shows " + (ok ? "the first message once sent" : "the refused first message and its draft"), async () => {
    const answer = pending();
    const send = async (name) => {
      if (name === "talk.write_to") return answer.promise;
      if (name === "talk.one") return yes({ ...person, rows: [{ text: "hello" }] });
      return yes();
    };
    const chat = chats(send);
    chat.setCurrent({ ...person, talk: null });
    flush();
    chat.setDraft("hello");
    flush();
    const posting = chat.post();
    chat.dispose();
    const next = chats(send, { state: chat.state });
    assert.equal(next.draft(), "hello");
    answer.resolve(ok ? yes({ talk: "one" }) : no);
    await posting;
    await tick();
    assert.equal(next.draft(), ok ? "" : "hello");
    if (ok) assert.equal(next.current().rows[0].text, "hello");
    else assert.equal(next.refused(), no.body.code);
    next.state.forgetChats();
    flush();
    next.setCurrent(person);
    flush();
    assert.equal(next.draft(), "");
    next.dispose();
    next.state.dispose();
  });
}

test("the page stays in the last language chosen", async () => {
  const words = pending();
  let lang = "en";
  const reads = [];
  const shell = setup("main.tsx", "  async function switchTo(", "  /** Open a screen from", "switchTo", {
    surface: { navigation: () => 1, surfaceId: () => "people", refresh: () => reads.push(lang) },
    language: () => lang, setLanguage: (next) => { lang = next; }, setFailed() {},
    words: async (name) => name === "de" ? words.promise : undefined,
  });
  const first = shell.switchTo("de");
  await shell.switchTo("en");
  words.resolve();
  await first;
  assert.deepEqual(reads, ["en"]);
  shell.dispose();
});

test("leaving a channel still refreshes its list after joining", async () => {
  const result = pending();
  const reads = [];
  const chat = chats(async (action) => {
    if (action === "talk.join_channel") return result.promise;
    reads.push(action);
    return yes();
  });
  chat.setOpenChannel({ ...room, joined: false });
  flush();
  const joining = chat.joinChannel();
  chat.back();
  result.resolve(yes());
  await joining;
  flush();
  assert.deepEqual(reads, ["talk.channels"]);
  assert.equal(chat.openChannel(), null);
  chat.dispose();
});

test("a late chat refusal leaves the next person’s message alone", async () => {
  const answer = pending();
  let session = "first";
  const chat = chats(() => answer.promise, { token: () => session });
  chat.setCurrent(person);
  flush();
  chat.setDraft("hello");
  flush();
  const posting = chat.post();
  session = "second";
  chat.state.forgetChats();
  flush();
  chat.setCurrent(person);
  flush();
  chat.setDraft("hello");
  flush();
  answer.resolve(no);
  await posting;
  flush();
  assert.equal(chat.draft(), "hello");
  assert.equal(chat.refused(), null);
  assert.deepEqual(chat.alerts, []);
  chat.dispose();
});

const pageOf = (value) => [drawn, { updateDataModel: { surfaceId: "people", path: "/", value } }];

test("a refresh shows the rows the server has now, and asks the kept search again", async () => {
  let version = 0;
  const asked = [];
  const people = ["Ada", "Bob"];
  const view = screen({ request: async (_, init) => {
    const { name, context } = JSON.parse(init.body).action;
    if (name.startsWith("screen:")) return Response.json(pageOf({
      version: ++version, people: [...people], pages: [`change ${version}`],
      _more: { pages: { action: "pages", cursor: "second" } },
    }));
    asked.push(context.cursor ?? context.query);
    if (context.cursor) return Response.json({ rows: [context.cursor], nextCursor: "third" });
    return Response.json({ rows: people.filter((name) => name.includes(context.query ?? "")) });
  } });
  await view.dispatch("screen:people");
  flush();
  const table = box(view.ctx);
  view.ctx.setSearchText("people", "Ada");
  await view.narrow("people", "people", { query: "Ada" });
  await view.more("pages");
  flush();
  assert.deepEqual(view.model().pages, ["change 1", "second"]);
  // Saved while the list was searched: it matches, and it has to be there.
  people.push("Ada Two");
  await view.refresh();
  flush();
  assert.deepEqual(view.model().pages, ["change 2"]);
  await new Promise((resolve) => setTimeout(resolve, 0));
  await new Promise((resolve) => setTimeout(resolve, 0));
  flush();
  assert.equal(view.ctx.searchText("people"), "Ada");
  assert.deepEqual(view.model().people, ["Ada", "Ada Two"]);
  assert.deepEqual(asked, ["Ada", "second", "Ada"]);
  table.dispose();
  view.dispose();
});

test("a save landing while the next list opens asks for that list once", async () => {
  const page = pending(), saved = pending();
  let reads = 0;
  const view = screen({ request: async (_, init) => {
    if (JSON.parse(init.body).action.name === "save") return saved.promise;
    reads++;
    return page.promise;
  } });
  const writing = view.dispatch("save", {}, "screen:old");
  const opening = view.dispatch("screen:people");
  await tick();
  saved.resolve(Response.json({ said: { code: "saved" } }));
  await writing;
  page.resolve(Response.json([drawn]));
  await opening;
  await tick();
  assert.equal(reads, 1);
  assert.equal(view.told().code, "saved");
  view.dispose();
});

test("leaving the sign-in form before the answer still starts the session", async () => {
  const reply = pending(), bells = [];
  let landed = false;
  let session = null;
  const view = screen({
    start: () => { landed = true; }, token: () => session, setToken: (next) => { session = next; }, describe: async () => true,
    events: { signedIn: () => bells.push(session) },
    request: async (_, init) => JSON.parse(init.body).action.name === "auth.sign_in"
      ? reply.promise : Response.json([drawn]),
  });
  const signing = view.dispatch("auth.sign_in");
  await view.dispatch("screen:people");
  reply.resolve(Response.json({ token: "new" }));
  await signing;
  assert.equal(session, "new");
  assert.deepEqual(bells, ["new"]);
  assert.ok(landed);
  view.dispose();
});

for (const action of ["sending", "joining", "reacting twice"]) {
  test("a chat chosen in the bell opens while " + action + " in a channel", async () => {
    const answer = pending(), choice = pending();
    const chat = chats(async (name, { emoji }) => {
      if (name === "talk.one") return choice.promise;
      if (name === "talk.channel_write" || name === "talk.join_channel" || emoji === "first") return answer.promise;
      return yes();
    });
    chat.setOpenChannel({ ...room, joined: action !== "joining" });
    flush();
    chat.setDraft("hello");
    flush();
    const writing = action === "sending" ? chat.postChannel() :
      action === "joining" ? chat.joinChannel() : chat.reactTo("note", "first");
    if (action === "reacting twice") await chat.reactTo("note", "second");
    chat.setAsked("two");
    await tick();
    answer.resolve(yes());
    await writing;
    choice.resolve(yes({ other: { id: "b" } }));
    await tick();
    assert.equal(chat.current()?.talk, "two");
    assert.equal(chat.openChannel(), null);
    chat.dispose();
  });
}

test("a successful reaction clears the earlier refusal even after reopening", async () => {
  const chat = chats(async (_, { emoji }) => emoji === "first" ? no : yes());
  chat.setOpenChannel(room);
  flush();
  await chat.reactTo("note", "first");
  flush();
  assert.equal(chat.refused(), no.body.code);
  await chat.reactTo("note", "second");
  flush();
  assert.equal(chat.refused(), null);
  await chat.reactTo("note", "first");
  flush();
  const reacting = chat.reactTo("note", "second");
  chat.back();
  await reacting;
  chat.setOpenChannel(room);
  flush();
  assert.equal(chat.refused(), null);
  chat.dispose();
});

test("reopening Messages shows the first team conversation sent while closed", async () => {
  const reply = pending();
  const view = support(() => reply.promise, async (_, { id }) => ({ id, messages: ["hello"] }));
  view.setDraft("hello");
  flush();
  const posting = view.post();
  view.leaveMessages();
  reply.resolve(yes({ id: "one" }));
  await posting;
  flush();
  assert.deepEqual(view.thread()?.messages, ["hello"]);
  view.dispose();
});

for (const kind of ["chat", "channel", "team thread", "chat list", "channel list", "team list", "inbox"]) {
  test("after a refresh fails, the " + kind + " still shows the latest messages", async () => {
    const earlier = pending();
    let result;
    const chat = chats(async (name) => {
      if (name === "talk.write_to") return yes({ talk: "one" });
      if (name === "talk.mine" && kind === "chat") return yes();
      return result;
    });
    const team = support(null, async () => (await result).body ?? null);
    const [read, rows] = {
      chat: [() => chat.load("one", undefined, () => true), () => chat.current().rows],
      channel: [() => chat.openOne("one", "office"), () => chat.openChannel().rows],
      "team thread": [() => team.openThread("one"), () => team.thread().rows],
      "chat list": [chat.list, chat.state.mine], "channel list": [chat.channelsOf, chat.channels],
      "team list": [team.listThreads, team.threads], inbox: [team.listSent, team.sent],
    }[kind];
    if (kind === "chat") chat.setCurrent(person);
    if (kind === "channel") chat.setOpenChannel(room);
    flush();
    const good = (text) => yes({ id: "one", other: person.other, rows: [{ text }] });
    result = good("first");
    await read();
    flush();
    result = earlier.promise;
    if (kind === "chat") chat.setDraft("sent");
    flush();
    const waiting = kind === "chat" ? chat.post() : read();
    await tick();
    result = { ok: false };
    await read();
    flush();
    assert.equal(rows()[0]?.text, "first");
    earlier.resolve(good("sent"));
    await waiting;
    flush();
    assert.equal(rows()[0]?.text, "sent");
    if (kind === "chat") assert.equal(chat.draft(), "");
    const slow = pending();
    result = slow.promise;
    const stale = read();
    result = good("latest");
    await read();
    slow.resolve(good("old"));
    await stale;
    flush();
    assert.equal(rows()[0]?.text, "latest");
    chat.dispose();
    team.dispose();
  });
}

test("a failed follow-up read leaves the new comment on the record", async () => {
  const first = pending();
  let reads = 0;
  const notes = (rows) => [...pageOf({ notes: rows, _more: { notes: { action: "earlier", cursor: "prev" } } }),
    { updateComponents: { surfaceId: "people", components: [
      { id: "comments", component: "Conversation", rows: { "@path": "/notes" } },
    ] } }];
  const view = screen({ request: async (_, init) => {
    if (JSON.parse(init.body).action.name === "earlier") return Response.json({ rows: ["previous"] });
    return ++reads === 1 ? first.promise : Response.json({}, { status: 500 });
  } });
  for (const message of notes(["first"])) view.apply(message);
  flush();
  await view.more("notes");
  const reading = view.refresh();
  view.ctx.refresh();
  first.resolve(Response.json(notes(["first", "sent"])));
  await reading;
  flush();
  assert.equal(reads, 2);
  assert.deepEqual(view.model().notes, ["first", "sent"]);
  view.dispose();
});

test("more rows of a list leave what the screen reads beside them", async () => {
  const sent = [];
  const view = screen({ request: async (_, init) => {
    sent.push(JSON.parse(init.body).action);
    return Response.json({ rows: [{ n: 3 }], awaitingApproval: true, rejectedFile: null, nextCursor: null });
  } });
  const problems = { rows: [{ n: 2 }], rejectedFile: "file", awaitingApproval: null };
  for (const message of pageOf({ problems, _more: {
    problems: { action: "imports.problems", input: { job: "one" }, cursor: "2" } } })) view.apply(message);
  flush();
  await view.more("problems");
  flush();
  assert.equal(sent[0].name, "imports.problems");
  assert.deepEqual(sent[0].context, { job: "one", cursor: "2" });
  assert.deepEqual(view.model().problems, { ...problems, rows: [{ n: 2 }, { n: 3 }] });
  assert.equal(view.model()._more.problems, undefined);
  view.dispose();
});

for (const redraw of [false, true]) {
  test("clearing the palette search before a refresh with " + (redraw ? "a new table" : "the same table"), async () => {
    const calls = [];
    const view = screen({ request: async (_, init) => {
      const { name, context } = JSON.parse(init.body).action;
      if (name.startsWith("screen:")) return Response.json(pageOf({ people: ["Ada"] }));
      calls.push(context);
      return Response.json({ rows: ["Ada", "Bob"] });
    } });
    await view.dispatch("screen:people");
    flush();
    const draw = () => box(view.ctx, { p: () => ({ searchAction: "people.list", searchText: "Ada" }) });
    let table = draw();
    table.lookFor("");
    await view.refresh();
    flush();
    if (redraw) {
      table.dispose();
      table = draw();
    }
    await new Promise((resolve) => setTimeout(resolve, 0));
    await tick();
    flush();
    assert.deepEqual(view.model().people, ["Ada", "Bob"]);
    assert.deepEqual(calls, [{}]);
    table.dispose();
    view.dispose();
  });
}

test("refreshing an unfiltered list after clearing asks only for the screen", async () => {
  const calls = [];
  const view = screen({ request: async (_, init) => {
    const { name } = JSON.parse(init.body).action;
    calls.push(name);
    return Response.json(name.startsWith("screen:") ? pageOf({ people: ["Ada", "Bob"] }) : { rows: ["Ada", "Bob"] });
  } });
  await view.dispatch("screen:people");
  flush();
  const table = box(view.ctx);
  table.lookFor("");
  await view.refresh();
  flush();
  await new Promise((resolve) => setTimeout(resolve, 0));
  await tick();
  assert.deepEqual(calls, ["screen:people", "screen:people"]);
  table.dispose();
  view.dispose();
});
