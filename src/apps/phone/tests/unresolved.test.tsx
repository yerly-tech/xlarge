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
  open(servers: readonly FakeServer[], options: Partial<OpenOptions> = {}): Promise<App> {
    return xl(servers, { ...options, storage: this.storage, modules: this.safe.modules });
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

  test("holds a few, and the oldest goes first", async () => {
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
    await lost(app, one);
    const kept = JSON.parse(phone.safe.items.get(`writes ${ONE} one`) ?? "[]") as { key: string }[];
    expect(kept.length).toBe(20);
    expect(kept.map((each) => each.key)).toEqual([...full.slice(1).map((each) => each.key), keys(app)[0]]);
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
