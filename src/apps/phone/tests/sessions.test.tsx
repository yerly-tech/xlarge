/** Signing in, and where a session goes: to the server that gave it. */

import { describe, expect, test } from "nsh/test";
import en from "../client/i18n/en.json";
import { CODE, FakeSafe, FakeServer, screen } from "./fake";
import { asked, place, sessionOf, signIn, xl } from "./steps";

const ONE = "https://one.example.com";
const TWO = "https://two.example.com";

describe("a session", () => {
  test("a wrong password says so, keeps what was typed and gives no session", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const app = await xl([server], { storage: { place: place(ONE, "one") } });
    await signIn(app, "wrong");
    await app.waitFor("text:That e-mail and password do not go together.");
    expect(app.value("id:auth.sign-in:email")).toBe("ayla@example.com");
    expect(Object.keys(app.storage())).toEqual(["place"]);
  });

  test("a sign-in that waits for its second step is not kept, and the session after it is", async () => {
    const server = new FakeServer(ONE, { key: "one", secondStep: true });
    const safe = new FakeSafe();
    const app = await xl([server], { storage: { place: place(ONE, "one") }, modules: safe.modules });
    await signIn(app);
    await app.waitFor("id:auth.second-step:enter:submit");
    expect(Object.keys(app.storage())).toEqual(["place"]);
    expect(safe.items.size).toBe(0);
    await app.type("id:auth.second-step:code", "000000");
    await app.press("id:auth.second-step:enter:submit");
    await app.waitFor("text:The code is wrong or was used already.");
    await app.clear("id:auth.second-step:code");
    await app.type("id:auth.second-step:code", CODE);
    await app.press("id:auth.second-step:enter:submit");
    await app.waitFor("id:partners.list:table");
    expect(safe.items.get(`session ${ONE} one`)).toBe(sessionOf([...server.sessions][0]));
  });

  test("is still there when the app opens again", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const { modules } = new FakeSafe();
    const first = await xl([server], { storage: { place: place(ONE, "one") }, modules });
    await signIn(first);
    await first.waitFor("id:partners.list:table");
    const again = await xl([server], { storage: first.storage(), modules });
    await again.waitFor("id:partners.list:table");
    expect(again.requests().some((request) => request.body?.includes("auth.sign_in\""))).toBe(false);
  });

  test("goes only to the server that gave it, with two servers' sessions on the phone", async () => {
    const one = new FakeServer(ONE, { key: "one" });
    const two = new FakeServer(TWO, { key: "two" });
    one.sessions.add("token-of-one");
    two.sessions.add("token-of-two");
    const kept = {
      [`session ${ONE} one`]: "token-of-one",
      [`session ${TWO} two`]: "token-of-two",
    };
    for (const [origin, key, mine] of [
      [ONE, "one", "token-of-one"],
      [TWO, "two", "token-of-two"],
    ] as const) {
      const app = await xl([one, two], { storage: { ...kept, place: place(origin, key) } });
      await app.waitFor(`text:Customer 1 of ${key}`);
      for (const request of app.requests()) {
        expect(new URL(request.url).origin).toBe(origin);
        expect(request.headers["authorization"]).toBe(`Bearer ${mine}`);
      }
    }
  });

  test("changing the server takes nothing of the first one along", async () => {
    const one = new FakeServer(ONE, { key: "one" });
    const two = new FakeServer(TWO, { key: "two" });
    const app = await xl([one, two], { storage: { place: place(ONE, "one") } });
    await signIn(app);
    await app.waitFor("text:Customer 1 of one");
    const token = [...one.sessions][0] ?? "";
    await app.press("id:sign-out");
    await app.press("id:change");
    await app.waitFor("id:own");
    expect(one.sessions.size).toBe(0);
    expect(app.storage()).toEqual({});

    await app.press("id:own");
    await app.type("id:address", "two.example.com");
    await app.type("id:key", "two");
    await app.press("id:go");
    await signIn(app);
    await app.waitFor("text:Customer 1 of two");
    expect(app.shows("text:Customer 1 of one")).toBe(false);
    for (const request of app.requests()) {
      if (new URL(request.url).origin === TWO) expect(JSON.stringify(request)).not.toContain(token);
    }
  });

  test("that has ended goes back to the door, and then to what was asked for", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const app = await xl([server], { storage: { place: place(ONE, "one") } });
    await signIn(app);
    await app.waitFor("text:Customer 2 of one");
    server.sessions.clear();
    await app.press("label:Customer 2 of one");
    await app.waitFor(`text:${en["screen.signed_out"]}`);
    expect(Object.keys(app.storage())).toEqual(["place"]);
    await signIn(app);
    await app.waitFor("text:customer2@one.example");
  });

  test("a token is in no log and in no address", async () => {
    const said: string[] = [];
    const real = { ...console };
    for (const level of ["log", "info", "debug", "warn", "error"] as const) {
      console[level] = (...data: unknown[]) => void said.push(data.map(String).join(" "));
    }
    try {
      const server = new FakeServer(ONE, { key: "one" });
      const app = await xl([server], { storage: { place: place(ONE, "one") } });
      await signIn(app);
      await app.waitFor("id:partners.list:table");
      const token = [...server.sessions][0] ?? "";
      expect(token.length).toBeGreaterThan(0);
      expect(said.join("\n")).not.toContain(token);
      for (const request of app.requests()) expect(request.url).not.toContain(token);
    } finally {
      Object.assign(console, real);
    }
  });

  test("the sign-in form leaves out the passkey button without a missing part", async () => {
    const app = await xl([new FakeServer(ONE, { key: "one" })], {
      storage: { place: place(ONE, "one") },
    });
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(app.shows("id:auth.sign-in:passkey")).toBe(false);
    expect(app.texts()).not.toContain("Sign in with a passkey");
    expect(app.texts()).not.toContain(en["part.missing"]);
    expect(app.shows("id:auth.sign-in:forgot")).toBe(true);
    expect(app.shows("id:auth.sign-in:have_a_code")).toBe(true);
    await signIn(app);
    await app.waitFor("id:partners.list:table");
    expect(asked(app, "auth.passkey_start")).toBe(0);
  });

  test("the action identifies a passkey button, and downloads still say what needs a browser", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    const home = "screen:partners.list";
    server.screens.set(home, screen(home, [
      { component: "Card", children: ["key", "download"] },
      { id: "key", component: "Button", action: "auth.passkey_start", label: "Use a key" },
      { id: "download", component: "Button", action: "export:partners", label: "Download" },
    ]));
    const app = await xl([server], { storage: { place: place(ONE, "one") } });
    await signIn(app);
    await app.waitFor("id:partners.list:download");
    expect(app.shows("id:partners.list:key")).toBe(false);
    expect(app.texts()).not.toContain(en["part.missing"]);
    await app.press("id:partners.list:download");
    await app.waitFor(`text:${en["screen.not_here"]}`);
    expect(asked(app, "export:partners")).toBe(0);
  });
});
