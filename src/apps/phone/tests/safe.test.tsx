/** Where a session's token lies: in the phone's safe, and nowhere else. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { FakeSafe, FakeServer } from "./fake";
import { place, sessionOf, signIn, xl } from "./steps";

const ONE = "https://one.example.com";
const TWO = "https://two.example.com";
const SLOT = `session ${ONE} one`;
const HERE = { place: place(ONE, "one") };

/** Everything the app wrote to its own files. */
const written = (app: App): string => JSON.stringify(app.storage());
const askedToSignIn = (app: App): boolean =>
  app.requests().some((request) => request.body?.includes('"screen:auth.sign-in"') === true);

describe("a token", () => {
  test("is in the safe and not in the app's files", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const safe = new FakeSafe();
    const app = await xl([server], { storage: HERE, modules: safe.modules });
    await signIn(app);
    await app.waitFor("id:partners.list:table");
    const token = [...server.sessions][0] ?? "";
    expect(Object.fromEntries(safe.items)).toEqual({ [SLOT]: sessionOf(token) });
    expect(written(app)).not.toContain(token);
  });

  test("in the plain file moves over once, and the file no longer has it", async () => {
    const one = new FakeServer(ONE, { key: "one" });
    one.sessions.add("token-of-one");
    const safe = new FakeSafe();
    const plain = { ...HERE, [SLOT]: "token-of-one", [`session ${TWO} two`]: "token-of-two" };
    const app = await xl([one], { storage: plain, modules: safe.modules });
    await app.waitFor("text:Customer 1 of one");
    expect(askedToSignIn(app)).toBe(false);
    expect(Object.fromEntries(safe.items)).toEqual({
      [SLOT]: sessionOf("token-of-one"),
      [`session ${TWO} two`]: "token-of-two",
    });
    expect(written(app)).not.toContain("token-of");
    // The names stay, and nothing the move needed.
    expect(Object.keys(app.storage()).sort()).toEqual(Object.keys(plain).sort());

    const again = await xl([one], { storage: app.storage(), modules: safe.modules });
    await again.waitFor("text:Customer 1 of one");
    // Each token as it moved, and once more with whose the first one is.
    expect(safe.kept).toBe(3);
  });

  test("in the plain file waits there while the safe refuses, and moves when it opens", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("token-of-one");
    const safe = new FakeSafe();
    safe.refuses = "everything";
    const app = await xl([server], {
      storage: { ...HERE, [SLOT]: "token-of-one" },
      modules: safe.modules,
    });
    await app.waitFor(`text:${en["safe.locked"]}`);
    expect(askedToSignIn(app)).toBe(false);
    expect(app.storage()).toEqual({ ...HERE, [SLOT]: "token-of-one" });
    safe.refuses = "nothing";
    await app.press("id:retry");
    await app.waitFor("text:Customer 1 of one");
    expect(Object.fromEntries(safe.items)).toEqual({ [SLOT]: sessionOf("token-of-one") });
    expect(written(app)).not.toContain("token-of");
  });

  test("a locked phone does not give is still there when it is unlocked", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("token-of-one");
    const safe = new FakeSafe();
    safe.items.set(SLOT, "token-of-one");
    const storage = { ...HERE, [SLOT]: "in the safe" };
    safe.refuses = "to read";
    const app = await xl([server], { storage, modules: safe.modules });
    await app.waitFor(`text:${en["safe.locked"]}`);
    expect(app.requests()).toEqual([]);
    expect(app.storage()).toEqual(storage);
    expect(safe.items.size).toBe(1);
    // Asked again while it is still locked: nothing is lost by that either.
    await app.press("id:retry");
    await app.waitFor(`text:${en["safe.locked"]}`);
    expect(safe.items.size).toBe(1);
    safe.refuses = "nothing";
    await app.press("id:retry");
    await app.waitFor("text:Customer 1 of one");
    expect(askedToSignIn(app)).toBe(false);
  });

  test("a locked phone does not give stays there when the person only looks at the sign-in", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("token-of-one");
    const safe = new FakeSafe();
    safe.items.set(SLOT, "token-of-one");
    safe.refuses = "to read";
    const storage = { ...HERE, [SLOT]: "in the safe" };
    const app = await xl([server], { storage, modules: safe.modules });
    await app.waitFor("id:anew");
    await app.press("id:anew");
    await app.waitFor("id:auth.sign-in:root:submit");
    safe.refuses = "nothing";
    const again = await xl([server], { storage: app.storage(), modules: safe.modules });
    await again.waitFor("text:Customer 1 of one");
    expect(askedToSignIn(again)).toBe(false);
  });

  test("the safe does not take lasts while the app is open, is written nowhere, and says so", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const safe = new FakeSafe();
    safe.refuses = "to keep";
    const app = await xl([server], { storage: HERE, modules: safe.modules });
    await signIn(app);
    await app.waitFor("id:partners.list:table");
    await app.waitFor(`text:${en["safe.not_kept"]}`);
    expect(app.storage()).toEqual(HERE);
    const again = await xl([server], { storage: app.storage(), modules: safe.modules });
    await again.waitFor("id:auth.sign-in:root:submit");
    // Tried again once the phone is unlocked, it is kept after all.
    safe.refuses = "nothing";
    await app.press("id:retry");
    await app.waitFor("id:notice", { state: "gone" });
    expect(safe.items.get(SLOT)).toBe(sessionOf([...server.sessions][0]));
    expect(app.storage()).toEqual({ ...HERE, [SLOT]: "in the safe" });
  });

  test("is removed by signing out, by a session that ended and by another server", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const safe = new FakeSafe();
    const app = await xl([server], { storage: HERE, modules: safe.modules });
    await signIn(app);
    await app.waitFor("text:Customer 2 of one");
    expect(safe.items.size).toBe(1);
    server.sessions.clear();
    await app.press("label:Customer 2 of one");
    await app.waitFor(`text:${en["screen.signed_out"]}`);
    expect(safe.items.size).toBe(0);

    await signIn(app);
    await app.waitFor("text:customer2@one.example");
    await app.back();
    expect(safe.items.size).toBe(1);
    await app.press("id:sign-out");
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(safe.items.size).toBe(0);

    // One a server of before left here goes when the person leaves that server.
    safe.items.set(SLOT, "token-of-one");
    await app.press("id:change");
    await app.waitFor("id:own");
    expect(safe.items.size).toBe(0);
    expect(app.storage()).toEqual({});
  });

  test("of an app that was removed is dropped when it is installed again", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("token-of-before");
    const safe = new FakeSafe();
    safe.items.set(SLOT, "token-of-before");
    const app = await xl([server], { modules: safe.modules });
    await app.waitFor("id:own");
    await app.waitUntil(() => safe.items.size === 0);
  });

  test("the safe would not remove is not used again", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const safe = new FakeSafe();
    const app = await xl([server], { storage: HERE, modules: safe.modules });
    await signIn(app);
    await app.waitFor("id:partners.list:table");
    const token = [...server.sessions][0] ?? "";
    safe.refuses = "to remove";
    await app.press("id:sign-out");
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(safe.items.size).toBe(1);

    server.sessions.add(token);
    const again = await xl([server], { storage: app.storage(), modules: safe.modules });
    await again.waitFor("id:auth.sign-in:root:submit");
    expect(JSON.stringify(again.requests())).not.toContain(token);
    safe.refuses = "nothing";
    const later = await xl([server], { storage: again.storage(), modules: safe.modules });
    await later.waitFor("id:auth.sign-in:root:submit");
    expect(safe.items.size).toBe(0);
  });

  test("is in no log and on no screen, whatever the safe says when it refuses", async () => {
    const said: string[] = [];
    const real = { ...console };
    for (const level of ["log", "info", "debug", "warn", "error"] as const) {
      console[level] = (...data: unknown[]) => void said.push(data.map(String).join(" "));
    }
    try {
      const server = new FakeServer(ONE, { key: "one" });
      server.sessions.add("one-token-of-before");
      const safe = new FakeSafe();
      safe.refuses = "everything";
      const app = await xl([server], {
        storage: { ...HERE, [SLOT]: "one-token-of-before" },
        modules: safe.modules,
      });
      await app.waitFor("id:anew");
      await app.press("id:anew");
      await signIn(app);
      await app.waitFor("id:partners.list:table");
      expect(said.join("\n")).not.toContain("one-token-");
      expect(app.texts().join("\n")).not.toContain("one-token-");
      expect(app.texts().join("\n")).not.toContain("the safe refused");
    } finally {
      Object.assign(console, real);
    }
  });
});
