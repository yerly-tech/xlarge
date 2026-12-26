/** A write whose answer was lost keeps its retry key past the session, the
 *  person and the app, for as long as the server knows the key. */

import { describe, expect, test, type App, type OpenOptions } from "nsh/test";
import de from "../client/i18n/de.json";
import en from "../client/i18n/en.json";
import tr from "../client/i18n/tr.json";
import { EMAIL, FakeSafe, FakeServer, PASSWORD } from "./fake";
import { place, signIn, xl } from "./steps";

const ONE = "https://one.example.com";
const TWO = "https://two.example.com";
const OTHER = "kerem@example.com";
const TEXT = "Call back on Monday";
const BOX = "id:partners.partner:talk:text";
const SEND = "id:partners.partner:talk:send";
const HOUR = 3_600_000;
const NOON = Date.UTC(2026, 11, 25, 12);

const said = (app: App): string => app.texts().join(" ");
const keys = (...apps: App[]): (string | undefined)[] =>
  apps.flatMap((app) =>
    app
      .requests()
      .filter((request) => request.body?.includes('"name":"talk.write"') === true)
      .map((request) => request.headers["idempotency-key"]),
  );

function server(origin = ONE, key = "one"): FakeServer {
  const made = new FakeServer(origin, { key });
  made.sessions.add("kept");
  made.writes.set("talk.write", () => ({ id: `message-${made.did.length + 1}` }));
  return made;
}

/** The phone: what outlives an app that is closed. */
class Phone {
  readonly safe = new FakeSafe();
  storage: Record<string, string>;
  constructor(...sessions: readonly (readonly [origin: string, key: string])[]) {
    const [first] = sessions;
    this.storage = { place: place(first![0], first![1]) };
    for (const [origin, key] of sessions) {
      this.storage[`session ${origin} ${key}`] = "in the safe";
      this.safe.items.set(`session ${origin} ${key}`, "kept");
    }
  }
  open(servers: readonly FakeServer[], options: Partial<OpenOptions> = {}, entry?: string): Promise<App> {
    return xl(servers, { ...options, storage: this.storage, modules: this.safe.modules }, entry);
  }
  /** Closed: what it wrote is what the next one finds. */
  close(app: App): void {
    this.storage = app.storage() as Record<string, string>;
  }
}

async function typed(app: App, key = "one", text = TEXT): Promise<void> {
  await app.waitFor(`text:Customer 2 of ${key}`);
  await app.press(`label:Customer 2 of ${key}`);
  await app.waitFor(BOX);
  await app.type(BOX, text);
}

/** The server does it, and a proxy answers for it. */
async function lost(app: App, at: FakeServer): Promise<void> {
  at.loses = "to a proxy";
  await app.press(SEND);
  await app.waitFor("id:notice");
  at.loses = "nothing";
}

async function endedAtTheSignIn(app: App, at: FakeServer): Promise<void> {
  at.sessions.clear();
  await app.press(SEND);
  await app.waitFor("id:auth.sign-in:root:submit");
}

/** Sent, and answered by the server itself. */
async function sent(app: App, at: FakeServer, text = TEXT): Promise<void> {
  const before = keys(app).length;
  if (app.value(BOX) !== text) await app.type(BOX, text);
  await app.press(SEND);
  await app.waitUntil(() => keys(app).length === before + 1);
  await app.waitUntil(() => (app.value(BOX) ?? "") === "");
  await app.wait(100);
  expect(at.did.length).toBeGreaterThan(0);
}

/** Another person, or the same one again, at the sign-in. */
async function changes(app: App, at: FakeServer, email: string): Promise<void> {
  await app.press("id:sign-out");
  at.email = email;
  await signIn(app, PASSWORD, email);
  await app.waitFor("text:Customer 2 of one");
}

describe("a write whose answer was lost", () => {
  test("is done once when the app was closed at the sign-in and the same person sends the same", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    await endedAtTheSignIn(app, one);
    phone.close(app);

    const again = await phone.open([one]);
    await signIn(again);
    await typed(again);
    await again.press(SEND);
    await again.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(1);
    expect(keys(app, again).length).toBe(3);
    expect(new Set(keys(app, again)).size).toBe(1);

    // It was answered now: the same words are a message of their own.
    await again.type(BOX, TEXT);
    await again.press(SEND);
    await again.waitUntil(() => one.did.length === 2);
    await again.waitUntil(() => (again.value(BOX) ?? "") === "");
    await again.wait(100);
    phone.close(again);
    expect(Object.keys(phone.storage).filter((name) => name.startsWith("writes"))).toEqual([]);
    expect([...phone.safe.items.keys()]).toEqual([`session ${ONE} one`]);
  });

  test("is done once when the server never said whose session it was", async () => {
    const one = server();
    one.fails.set("shell.describe", { status: 503, body: { code: "db.busy" } });
    const app = await new Phone([ONE, "one"]).open([one]);
    await typed(app);
    await lost(app, one);
    await endedAtTheSignIn(app, one);
    await signIn(app);
    await typed(app);
    await app.press(SEND);
    await app.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(1);
    expect(new Set(keys(app)).size).toBe(1);
  });

  test("is done once when the person signed out and in again", async () => {
    const one = server();
    const app = await new Phone([ONE, "one"]).open([one]);
    await typed(app);
    await lost(app, one);
    await app.press("id:sign-out");
    await signIn(app);
    await typed(app);
    await app.press(SEND);
    await app.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(1);
  });

  test("or that was done and shown on no page yet is done once, with the sign-in between", async () => {
    const one = server();
    const app = await new Phone([ONE, "one"]).open([one]);
    await typed(app);
    // Done and answered; the page that would show it is refused.
    one.fails.set("screen:partners.partner", { status: 401, body: { code: "identity.no_session" } });
    await app.press(SEND);
    await app.waitFor("id:auth.sign-in:root:submit");
    // After the sign-in too: what is open is the page of before.
    one.fails.set("screen:partners.partner", { status: 503, body: { code: "db.busy" } });
    await signIn(app);
    await app.waitFor(BOX);
    await app.type(BOX, TEXT);
    await app.press(SEND);
    await app.waitUntil(() => keys(app).length === 2);
    await app.waitUntil(() => (app.value(BOX) ?? "") === "");
    expect(new Set(keys(app)).size).toBe(1);
    expect(one.did.length).toBe(1);
  });

  test("is another write for another person with the same words, one each", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    await endedAtTheSignIn(app, one);
    phone.close(app);
    const next = await phone.open([one]);
    one.email = OTHER;
    await signIn(next, PASSWORD, OTHER);
    await typed(next);
    await next.press(SEND);
    await next.waitUntil(() => one.did.length === 2);
    await next.waitUntil(() => (next.value(BOX) ?? "") === "");
    expect(said(next)).not.toContain(en["write.repeated"]);
    expect(one.did.length).toBe(2);
  });

  test("shares its key with no other server and no other workspace", async () => {
    for (const [origin, key] of [[TWO, "one"], [ONE, "two"]] as const) {
      const one = server();
      const phone = new Phone([ONE, "one"], [origin, key]);
      const app = await phone.open([one]);
      await typed(app);
      await lost(app, one);
      phone.close(app);

      const two = server(origin, key);
      phone.storage["place"] = place(origin, key);
      const there = await phone.open([two]);
      await typed(there, key);
      await there.press(SEND);
      await there.waitUntil(() => two.did.length === 1);
      await there.waitUntil(() => (there.value(BOX) ?? "") === "");
      expect(new Set(keys(app, there)).size).toBe(2);
      phone.close(there);

      // And what was sent there settled nothing here.
      phone.storage["place"] = place(ONE, "one");
      const back = await phone.open([one]);
      await typed(back);
      await back.press(SEND);
      await back.waitFor(`text:${en["write.repeated"]}`);
      expect(one.did.length).toBe(1);
    }
  });

  test("with a changed text is a new write", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    phone.close(app);
    const again = await phone.open([one]);
    await typed(again, "one", `${TEXT}, at ten`);
    await again.press(SEND);
    await again.waitUntil(() => one.did.length === 2);
    expect(new Set(keys(app, again)).size).toBe(2);
  });

  test("is not settled by the sign-in's own 401", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    await endedAtTheSignIn(app, one);
    await signIn(app, "wrong");
    await app.waitFor("text:That e-mail and password do not go together.");
    phone.close(app);
    const again = await phone.open([one]);
    await signIn(again, "wrong");
    await again.waitFor("text:That e-mail and password do not go together.");
    // What was typed at the door is in nothing the phone keeps.
    expect(Object.keys(phone.storage).filter((name) => name.startsWith("writes")).length).toBe(1);
    await again.clear("id:auth.sign-in:email");
    await again.clear("id:auth.sign-in:password");
    await signIn(again);
    await typed(again);
    await again.press(SEND);
    await again.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(1);
  });

  test("is kept before it is sent, with no word of it and no person", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    const answer = one.answer.bind(one);
    let kept: string | undefined;
    one.answer = (request) => {
      if (request.body?.includes('"name":"talk.write"') === true) {
        kept = phone.safe.items.get(`writes ${ONE} one`);
      }
      return answer(request);
    };
    await typed(app);
    await lost(app, one);
    const [entry, ...more] = JSON.parse(kept ?? "[]") as Record<string, unknown>[];
    expect(more).toEqual([]);
    expect(Object.keys(entry ?? {}).sort()).toEqual(["at", "id", "key"]);
    expect(entry?.["key"]).toBe(keys(app)[0]);
    const everything = JSON.stringify([app.storage(), [...phone.safe.items]]);
    for (const word of [TEXT, "Monday", "talk.write", EMAIL]) expect(everything).not.toContain(word);
    // The key and the digest are in the safe alone.
    expect(JSON.stringify(app.storage())).not.toContain(String(entry?.["key"]));
    expect(JSON.stringify(app.storage())).not.toContain(String(entry?.["id"]));
  });
});

describe("that sending again does not do it twice", () => {
  const look = en["fault.maybe_sent_look"];

  test("is not said when the key could not be stored", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    phone.safe.refuses = "to keep";
    await typed(app);
    await lost(app, one);
    expect(said(app)).toContain(look);
    expect(said(app)).not.toContain(en["fault.maybe_sent"]);
    expect(app.value(BOX)).toBe(TEXT);
    // The app still has the key, and once the safe takes it, says so.
    phone.safe.refuses = "nothing";
    await app.press("id:dismiss");
    await lost(app, one);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    expect(one.did.length).toBe(1);
  });

  test("is said for a day, and then the person is told to look, before anything is sent", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one], { clock: { time: NOON } });
    await typed(app);
    await lost(app, one);
    await app.clock?.fastForward(23 * HOUR);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    await app.clock?.fastForward(HOUR);
    expect(said(app)).toContain(look);
    expect(said(app)).not.toContain(en["fault.maybe_sent"]);
    // The phone keeps it no longer than the server does.
    expect(phone.safe.items.has(`writes ${ONE} one`)).toBe(false);

    await app.press("id:dismiss");
    await app.press(SEND);
    await app.waitFor(`text:${look}`);
    expect(app.value(BOX)).toBe(TEXT);
    expect(keys(app).length).toBe(1);
    // Told, and sent all the same: that is theirs to say.
    await app.press(SEND);
    await app.waitUntil(() => one.did.length === 2);
    expect(new Set(keys(app)).size).toBe(2);
  });

  test("a key a day old is gone when the app opens, before anybody signs in", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one], { clock: { time: NOON } });
    await typed(app);
    await lost(app, one);
    await endedAtTheSignIn(app, one);
    phone.close(app);
    expect(phone.safe.items.has(`writes ${ONE} one`)).toBe(true);
    const again = await phone.open([one], { clock: { time: NOON + 25 * HOUR } });
    await again.waitFor("id:auth.sign-in:root:submit");
    expect(phone.safe.items.has(`writes ${ONE} one`)).toBe(false);
  });

  test("with the clock set back the key is still used, and nothing is promised of it", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one], { clock: { time: NOON } });
    await typed(app);
    await lost(app, one);
    phone.close(app);
    const again = await phone.open([one], { clock: { time: NOON - 5 * HOUR } });
    await typed(again);
    await lost(again, one);
    expect(said(again)).toContain(look);
    await again.press("id:dismiss");
    await again.press(SEND);
    await again.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(1);
    expect(new Set(keys(app, again)).size).toBe(1);

    // Kept for a day from when that was seen, and not until the old hour.
    phone.close(app);
    phone.safe.items.set(`writes ${ONE} one`, JSON.stringify([
      { id: "a".repeat(64), key: "b".repeat(32), at: NOON + 1000 * HOUR },
    ]));
    const third = await phone.open([one], { clock: { time: NOON } });
    await third.waitFor("text:Customer 1 of one");
    await third.clock?.fastForward(25 * HOUR);
    expect(phone.safe.items.has(`writes ${ONE} one`)).toBe(false);
  });

  test("has its words in every language", () => {
    for (const words of [en, tr, de]) {
      expect(words["fault.maybe_sent_look"].length).toBeGreaterThan(20);
      expect(words["fault.maybe_sent_look"] === words["fault.maybe_sent"]).toBe(false);
    }
  });
});

describe("the store of unresolved writes", () => {
  test("damaged or unreadable is an empty one, and the app opens and sends", async () => {
    for (const text of ["", "{", "null", "7", '[1,null,{"id":"x"}]', '[{"id":"","key":"k\\n","at":"now"}]']) {
      const one = server();
      const phone = new Phone([ONE, "one"]);
      phone.storage[`writes ${ONE} one`] = "in the safe";
      phone.safe.items.set(`writes ${ONE} one`, text);
      const app = await phone.open([one]);
      await typed(app);
      await lost(app, one);
      expect([text, said(app).includes(en["fault.maybe_sent"])]).toEqual([text, true]);
    }
    // Something else where the app says that it is in the safe.
    const one = server();
    const phone = new Phone([ONE, "one"]);
    phone.storage[`writes ${ONE} one`] = "what is this";
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
  });

  test("the safe does not open leaves what is there, and nothing is promised", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    await endedAtTheSignIn(app, one);
    phone.close(app);
    const before = phone.safe.items.get(`writes ${ONE} one`);
    phone.safe.refuses = "to read";
    const again = await phone.open([one]);
    await signIn(again);
    await typed(again, "one", "Something else");
    await lost(again, one);
    expect(said(again)).toContain(en["fault.maybe_sent_look"]);
    expect(phone.safe.items.get(`writes ${ONE} one`)).toBe(before);
  });

  test("holds twenty, and throws none of them away for another", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const full = Array.from({ length: 20 }, (_, n) => ({
      id: n.toString(16).padStart(64, "0"),
      key: n.toString(16).padStart(32, "0"),
      at: Date.now() - (20 - n) * 60_000,
    }));
    phone.storage[`writes ${ONE} one`] = "in the safe";
    phone.safe.items.set(`writes ${ONE} one`, JSON.stringify(full));
    const app = await phone.open([one]);
    await typed(app);
    await app.press(SEND);
    await app.waitFor(`text:${en["fault.too_many_waiting"].replace("{n}", "20")}`);
    expect(keys(app)).toEqual([]);
    expect(JSON.parse(phone.safe.items.get(`writes ${ONE} one`) ?? "[]")).toEqual(full);
  });

  test("keeps nothing of a write that never left the phone", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    one.down = "io: Connection refused (os error 61)";
    await app.press(SEND);
    await app.waitFor("id:notice");
    expect(said(app)).toContain(en["fault.not_sent"]);
    await app.waitUntil(() => !phone.safe.items.has(`writes ${ONE} one`));
  });

  test("a write is not sent once its session ended while its key was stored", async () => {
    const one = new FakeServer(ONE, { key: "one", customers: 60, page: 35 });
    one.sessions.add("kept");
    one.writes.set("talk.write", () => ({ id: "message" }));
    const phone = new Phone([ONE, "one"]);
    const safe: Record<string, unknown> = phone.safe.modules["phone-safe"];
    const keep = phone.safe.modules["phone-safe"]["Safe.keep"];
    let stored = 0;
    safe["Safe.keep"] = async (name: string, value: string) => {
      if (name.startsWith("writes")) {
        stored += 1;
        await new Promise<void>((done) => void setTimeout(done, 2_500));
      }
      keep(name, value);
    };
    const app = await phone.open([one]);
    await app.waitFor("text:Customer 2 of one");
    // The list's next page is refused while the safe takes its time.
    one.slow.set("partners.list", 1_500);
    one.fails.set("partners.list", { status: 401, body: { code: "identity.no_session" } });
    await app.press("id:more");
    await typed(app);
    await app.press(SEND);
    await app.waitFor("id:auth.sign-in:root:submit");
    await app.wait(2_600);
    expect(stored).toBe(1);
    expect(keys(app)).toEqual([]);
    expect(one.did).toEqual([]);
  });
});

describe("a key is let go only for the person whose write was answered", () => {
  const look = en["fault.maybe_sent_look"];
  const WRITES = `writes ${ONE} one`;
  const ANSWERED = `answered ${ONE} one`;

  /** From when `on` is set, a safe that takes one more change and no other: the
   *  key before it is sent, and not that it was answered. */
  function takesOneMore(phone: Phone): { on: boolean } {
    const last = { on: false };
    const module: Record<string, unknown> = phone.safe.modules["phone-safe"];
    const keep = phone.safe.modules["phone-safe"]["Safe.keep"];
    module["Safe.keep"] = (name: string, value: string) => {
      keep(name, value);
      if (last.on) phone.safe.refuses = "to keep";
    };
    return last;
  }

  test("a safe that does not open stops the same write until the person was told", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    await endedAtTheSignIn(app, one);
    phone.close(app);

    phone.safe.refuses = "to read";
    const again = await phone.open([one]);
    await signIn(again);
    await typed(again);
    await again.press(SEND);
    await again.waitFor(`text:${look}`);
    expect(again.value(BOX)).toBe(TEXT);
    expect(keys(again)).toEqual([]);
    expect(one.did.length).toBe(1);

    // Told, and sent all the same: a second write, with a key of its own.
    await sent(again, one);
    expect(one.did.length).toBe(2);
    expect(new Set(keys(app, again)).size).toBe(2);

    // The safe opens, and what they were told of is over for them.
    phone.safe.refuses = "nothing";
    await sent(again, one);
    expect(one.did.length).toBe(3);
    expect(new Set(keys(app, again)).size).toBe(3);
  });

  test("what is sent after that and not answered has one key", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one], { clock: { time: NOON } });
    await typed(app);
    await lost(app, one);
    phone.close(app);
    phone.safe.refuses = "to read";
    // The session is in the same safe, so the person signs in anew.
    delete phone.storage[`session ${ONE} one`];
    const again = await phone.open([one], { clock: { time: NOON } });
    await signIn(again);
    await typed(again);
    await again.press(SEND);
    await again.waitFor(`text:${look}`);
    await again.press("id:dismiss");
    await lost(again, one);
    // Nothing is promised of what the safe did not take.
    expect(said(again)).toContain(look);
    phone.safe.refuses = "nothing";
    await again.press("id:dismiss");
    await again.press(SEND);
    await again.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(2);
    expect(new Set(keys(app, again)).size).toBe(2);
  });

  test("a safe that refuses where nothing is said to be sends, and promises nothing", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    phone.safe.refuses = "everything";
    await lost(app, one);
    expect(said(app)).toContain(look);
    expect(one.did.length).toBe(1);
  });

  test("an answered write is over when the safe does not take the change", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const last = takesOneMore(phone);
    const app = await phone.open([one]);
    await typed(app, "one", "Something else");
    await lost(app, one);
    await app.press("id:dismiss");
    last.on = true;
    await app.clear(BOX);
    await sent(app, one);
    const stale = phone.safe.items.get(WRITES) ?? "";
    expect(stale).toContain(String(keys(app)[1]));
    expect(app.storage()[ANSWERED]).toMatch(/^[0-9a-f]{64}$/);
    // It says nothing of the write, its key or the person.
    expect(stale).not.toContain(EMAIL);
    expect(JSON.stringify(app.storage())).not.toContain(String(keys(app)[1]));
    expect(JSON.stringify(app.storage())).not.toContain(EMAIL);
    phone.close(app);

    last.on = false;
    phone.safe.refuses = "nothing";
    const again = await phone.open([one]);
    await typed(again);
    await sent(again, one);
    expect(said(again)).not.toContain(en["write.repeated"]);
    expect(one.did.length).toBe(3);
    expect(new Set(keys(app, again)).size).toBe(3);
    // The other one still waits, and what was answered has left nothing.
    expect(phone.safe.items.get(WRITES)).toContain(String(keys(app)[0]));
    expect(phone.safe.items.get(WRITES)).not.toContain(String(keys(app)[1]));
    expect(again.storage()[ANSWERED]).toBe(undefined);
  });

  test("another person's answer settles nothing of the first one's", async () => {
    for (const owner of ["named", "not named"]) {
      const one = server();
      if (owner === "not named") {
        one.fails.set("shell.describe", { status: 503, body: { code: "db.busy" } });
      }
      const phone = new Phone([ONE, "one"]);
      const app = await phone.open([one]);
      await typed(app);
      await lost(app, one);
      one.fails.clear();
      await changes(app, one, OTHER);
      await typed(app);
      await sent(app, one);
      expect([owner, one.did.length]).toEqual([owner, 2]);
      // The app is closed too: what is written down says the same.
      phone.close(app);
      const back = await phone.open([one]);
      await back.waitFor("text:Customer 2 of one");
      await changes(back, one, EMAIL);
      await typed(back);
      await back.press(SEND);
      await back.waitFor(`text:${en["write.repeated"]}`);
      expect([owner, one.did.length]).toEqual([owner, 2]);

      // Both were answered: what either sends now is new.
      await sent(back, one);
      expect([owner, one.did.length]).toEqual([owner, 3]);
      await changes(back, one, OTHER);
      await typed(back);
      await sent(back, one);
      expect([owner, one.did.length]).toEqual([owner, 4]);
    }
  });

  test("two persons who wait on the same words each retry their own", async () => {
    const one = server();
    const app = await new Phone([ONE, "one"]).open([one]);
    await typed(app);
    await lost(app, one);
    await changes(app, one, OTHER);
    await typed(app);
    await lost(app, one);
    await changes(app, one, EMAIL);
    await typed(app);
    await sent(app, one);
    expect(one.did.length).toBe(2);
    // The first one's second message waits beside the other person's first.
    await app.type(BOX, TEXT);
    await lost(app, one);
    expect(one.did.length).toBe(3);
    await changes(app, one, OTHER);
    await typed(app);
    await app.press(SEND);
    await app.waitFor(`text:${en["write.repeated"]}`);
    await changes(app, one, EMAIL);
    await typed(app);
    await app.press(SEND);
    await app.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(3);
  });

  test("a retry whose owner the server does not name is still the same write", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app);
    await lost(app, one);
    phone.close(app);
    one.fails.set("shell.describe", { status: 503, body: { code: "db.busy" } });
    const again = await phone.open([one]);
    await typed(again);
    await again.press(SEND);
    await again.waitFor(`text:${en["write.repeated"]}`);
    expect(one.did.length).toBe(1);
    await sent(again, one);
    expect(one.did.length).toBe(2);
  });

  test("twenty that wait are kept, and the next is refused with words", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await phone.open([one]);
    await typed(app, "one", "Message 1");
    for (let n = 1; n <= 20; n += 1) {
      if (n > 1) {
        await app.clear(BOX);
        await app.type(BOX, `Message ${n}`);
      }
      await lost(app, one);
      expect([n, said(app).includes(en["fault.maybe_sent"])]).toEqual([n, true]);
      await app.press("id:dismiss");
    }
    expect(new Set(keys(app)).size).toBe(20);
    await app.clear(BOX);
    await app.type(BOX, "One more");
    await app.press(SEND);
    await app.waitFor(`text:${en["fault.too_many_waiting"].replace("{n}", "20")}`);
    expect(app.value(BOX)).toBe("One more");
    expect(keys(app).length).toBe(20);
    phone.close(app);

    // After a restart too; and one of the twenty goes, with the key it had.
    const again = await phone.open([one]);
    await typed(again, "one", "One more");
    await again.press(SEND);
    await again.waitFor(`text:${en["fault.too_many_waiting"].replace("{n}", "20")}`);
    expect(keys(again)).toEqual([]);
    await again.clear(BOX);
    await again.type(BOX, "Message 1");
    await again.press(SEND);
    await again.waitFor(`text:${en["write.repeated"]}`);
    expect(keys(again)).toEqual([keys(app)[0]]);
    expect(one.did.length).toBe(20);

    // That one was answered, so there is room.
    await again.waitUntil(() => (again.value(BOX) ?? "") === "");
    await sent(again, one, "One more");
    expect(one.did.length).toBe(21);
  });

  test("an answer that can be written down nowhere is told to the person", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const last = takesOneMore(phone);
    const app = await phone.open([one], {}, "./NoMarks.tsx");
    await typed(app, "one", "Something else");
    await lost(app, one);
    await app.press("id:dismiss");
    last.on = true;
    await app.clear(BOX);
    await app.type(BOX, TEXT);
    await app.press(SEND);
    await app.waitFor(`text:${en["write.not_noted"]}`);
    expect(one.did.length).toBe(2);
    expect(app.value(BOX) ?? "").toBe("");
    expect(app.storage()[ANSWERED]).toBe(undefined);
  });

  test("has its words in every language", () => {
    for (const words of [en, tr, de]) {
      expect(words["fault.too_many_waiting"]).toContain("{n}");
      expect(words["write.not_noted"].length).toBeGreaterThan(20);
    }
  });
});

describe("one session is one person, from its sign-in to its end", () => {
  const SESSION = `session ${ONE} one`;
  const WRITES = `writes ${ONE} one`;

  /** Whether the server says who is signed in. */
  function names(at: FakeServer, does: boolean): void {
    at.fails.clear();
    if (!does) at.fails.set("shell.describe", { status: 503, body: { code: "db.busy" } });
  }

  /** The app closed and opened again, on the record. */
  async function reopened(phone: Phone, at: FakeServer, named: boolean, before?: App): Promise<App> {
    if (before !== undefined) phone.close(before);
    names(at, named);
    const app = await phone.open([at]);
    await typed(app);
    return app;
  }

  /** The same again: the server had done it, and says so. */
  async function repeated(app: App): Promise<void> {
    if (app.value(BOX) !== TEXT) await app.type(BOX, TEXT);
    await app.press(SEND);
    await app.waitFor(`text:${en["write.repeated"]}`);
    await app.wait(100);
  }

  const inTheSafe = (phone: Phone): Record<string, unknown> =>
    JSON.parse(phone.safe.items.get(SESSION) ?? "{}") as Record<string, unknown>;

  for (const [when, first, second, third] of [
    ["does not name it in the second step", true, false, true],
    ["names it only in the third step", false, false, true],
    ["names it only in the second step", false, true, false],
    ["names it only in the first step", true, false, false],
    ["never names it", false, false, false],
  ] as const) {
    test(`lost, retried and sent on purpose is two writes when the server ${when}`, async () => {
      const one = server();
      const phone = new Phone([ONE, "one"]);
      const app = await reopened(phone, one, first);
      await lost(app, one);
      const again = await reopened(phone, one, second, app);
      await repeated(again);
      expect(one.did.length).toBe(1);
      const last = await reopened(phone, one, third, again);
      await sent(last, one);
      expect(said(last)).not.toContain(en["write.repeated"]);
      const [k1, k2, k3, ...more] = keys(app, again, last);
      expect([k2 === k1, k3 === k1, more.length]).toEqual([true, false, 0]);
      expect(one.did.length).toBe(2);
    });
  }

  test("lost, retried and sent on purpose is two writes when the same person signed in again before the retry", async () => {
    for (const named of [true, false]) {
      const one = server();
      const phone = new Phone([ONE, "one"]);
      const app = await reopened(phone, one, named);
      await lost(app, one);
      await changes(app, one, EMAIL);
      await typed(app);
      await repeated(app);
      const last = await reopened(phone, one, false, app);
      await sent(last, one);
      const [k1, k2, k3, ...more] = keys(app, last);
      expect([named, k2 === k1, k3 === k1, more.length]).toEqual([named, true, false, 0]);
      expect(one.did.length).toBe(2);
    }
  });

  test("lost, retried and sent on purpose is two writes when the same person signed in again after the retry", async () => {
    for (const named of [true, false]) {
      const one = server();
      const phone = new Phone([ONE, "one"]);
      const app = await reopened(phone, one, named);
      await lost(app, one);
      const again = await reopened(phone, one, false, app);
      await repeated(again);
      await changes(again, one, EMAIL);
      await typed(again);
      await sent(again, one);
      const [k1, k2, k3, ...more] = keys(app, again);
      expect([named, k2 === k1, k3 === k1, more.length]).toEqual([named, true, false, 0]);
      expect(one.did.length).toBe(2);
    }
  });

  test("another person who signed in between has a write of their own, and takes none", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await reopened(phone, one, true);
    await lost(app, one);
    await changes(app, one, OTHER);
    await typed(app);
    await sent(app, one);
    expect(one.did.length).toBe(2);
    await changes(app, one, EMAIL);
    const again = await reopened(phone, one, false, app);
    await repeated(again);
    expect(one.did.length).toBe(2);
    const last = await reopened(phone, one, true, again);
    await sent(last, one);
    const [k1, k2, k3, k4, ...more] = keys(app, again, last);
    expect([k2 === k1, k3 === k1, k4 === k1, more.length]).toEqual([true, true, false, 0]);
    expect(one.did.length).toBe(3);
  });

  /** Another person waits on the same words, so their key stays whatever is
   *  answered here, and the session after theirs is of nobody known. */
  async function besideAnother(): Promise<{ one: FakeServer; phone: Phone; before: App }> {
    const one = server();
    one.email = OTHER;
    const phone = new Phone([ONE, "one"]);
    const before = await reopened(phone, one, true);
    await lost(before, one);
    phone.close(before);
    one.email = EMAIL;
    phone.safe.items.set(SESSION, "kept");
    return { one, phone, before };
  }

  test("what a session sent before it was named counts for the person", async () => {
    const { one, phone, before } = await besideAnother();
    const app = await reopened(phone, one, false);
    await sent(app, one);
    expect(one.did.length).toBe(2);
    const named = await reopened(phone, one, true, app);
    await named.wait(100);
    // For the person, and not for that session alone.
    await changes(named, one, EMAIL);
    await typed(named);
    await sent(named, one);
    expect(said(named)).not.toContain(en["write.repeated"]);
    expect(one.did.length).toBe(3);
    // The other one's is still theirs.
    await changes(named, one, OTHER);
    await typed(named);
    await repeated(named);
    expect(one.did.length).toBe(3);
    const [k1, k2, k3, k4] = keys(before, app, named);
    expect([k2 === k1, k3 === k1, k4 === k1]).toEqual([true, false, true]);
  });

  test("so does what is on its way while the server names it", async () => {
    const { one, phone } = await besideAnother();
    names(one, true);
    one.slow.set("shell.describe", 1_500);
    one.slow.set("talk.write", 3_000);
    const app = await phone.open([one]);
    await typed(app);
    await app.press(SEND);
    await app.waitUntil(() => keys(app).length === 1);
    expect(inTheSafe(phone)["person"]).toBe(undefined);
    await app.waitUntil(() => typeof inTheSafe(phone)["person"] === "string");
    expect(app.value(BOX)).toBe(TEXT);
    await app.waitUntil(() => (app.value(BOX) ?? "") === "");
    await app.wait(100);
    one.slow.clear();
    await sent(app, one);
    expect(one.did.length).toBe(3);
    expect(new Set(keys(app)).size).toBe(2);
  });

  test("a session has one random name, kept with its token, until the server says a person", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await reopened(phone, one, false);
    await lost(app, one);
    const kept = inTheSafe(phone);
    expect(kept["token"]).toBe("kept");
    expect(kept["own"]).toMatch(/^[0-9a-f]{32}$/);
    expect(kept["person"]).toBe(undefined);
    const again = await reopened(phone, one, false, app);
    await lost(again, one);
    expect(inTheSafe(phone)).toEqual(kept);
    // One sender, however often the app was opened.
    const [entry] = JSON.parse(phone.safe.items.get(WRITES) ?? "[]") as { id: string }[];
    expect(entry?.id.split(" ").length).toBe(2);
    // The plain storage says nothing of it.
    expect(JSON.stringify(again.storage())).not.toContain(String(kept["own"]));

    const named = await reopened(phone, one, true, again);
    await named.waitUntil(() => typeof inTheSafe(phone)["person"] === "string");
    expect(phone.safe.items.get(SESSION)).not.toContain(EMAIL);
    await named.press("id:sign-out");
    await named.waitFor("id:auth.sign-in:root:submit");
    expect(phone.safe.items.has(SESSION)).toBe(false);
  });

  test("the server is right when it names somebody else than the phone kept", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await reopened(phone, one, true);
    await app.waitUntil(() => typeof inTheSafe(phone)["person"] === "string");
    const before = inTheSafe(phone)["person"];
    one.email = OTHER;
    const again = await reopened(phone, one, true, app);
    await again.waitUntil(() => inTheSafe(phone)["person"] !== before);
    expect(JSON.stringify(inTheSafe(phone))).not.toContain(String(before));
    expect(inTheSafe(phone)["token"]).toBe("kept");
  });

  test("a person who is only remembered opens no page and no typed text", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    const app = await reopened(phone, one, true);
    await app.waitUntil(() => typeof inTheSafe(phone)["person"] === "string");
    const again = await reopened(phone, one, false, app);
    await endedAtTheSignIn(again, one);
    expect(said(again)).toContain(en["screen.signed_out_lost"]);
    await signIn(again);
    await again.waitFor("text:Customer 2 of one");
    await again.wait(100);
    expect(again.shows(BOX)).toBe(false);
  });

  test("a safe that does not take the name leaves the token, and takes it later", async () => {
    const one = server();
    const phone = new Phone([ONE, "one"]);
    phone.safe.refuses = "to keep";
    const app = await reopened(phone, one, true);
    await app.wait(100);
    expect(phone.safe.items.get(SESSION)).toBe("kept");
    phone.safe.refuses = "nothing";
    await lost(app, one);
    expect(inTheSafe(phone)["token"]).toBe("kept");
    expect(typeof inTheSafe(phone)["person"]).toBe("string");
  });
});
