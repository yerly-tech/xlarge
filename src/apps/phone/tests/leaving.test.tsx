/** Signing out: this phone forgets first, and the server is told after it. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { FakeSafe, FakeServer } from "./fake";
import { asked, place, signIn, xl } from "./steps";

const ONE = "https://one.example.com";
const SLOT = `session ${ONE} one`;
const NO_LINE = "io: Network is unreachable";

async function signedIn(clock?: Record<string, never>): Promise<{
  app: App;
  server: FakeServer;
  safe: FakeSafe;
}> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  const safe = new FakeSafe();
  const app = await xl([server], {
    ...(clock && { clock }),
    storage: { place: place(ONE, "one"), [SLOT]: "kept" },
    modules: safe.modules,
  });
  await app.waitFor("text:Customer 1 of one");
  return { app, server, safe };
}

const said = (app: App): string => app.texts().join(" ");

function out(app: App, safe: FakeSafe): void {
  expect(said(app)).not.toContain("of one");
  expect(said(app)).not.toContain("@one.example");
  expect(safe.items.size).toBe(0);
  expect(Object.keys(app.storage())).toEqual(["place"]);
}

describe("signing out", () => {
  test("without a connection clears the pages and forgets, and says why there is no sign-in", async () => {
    for (const record of [false, true]) {
      const { app, server, safe } = await signedIn();
      if (record) {
        await app.press("label:Customer 2 of one");
        await app.waitFor("text:customer2@one.example");
      }
      server.down = NO_LINE;
      await app.setNetworkState({ kind: "none" });
      await app.press("id:sign-out");
      await app.waitFor("id:notice");
      out(app, safe);
      expect(said(app)).toContain(en["screen.out"]);
      expect(said(app)).toContain(en["fault.offline"]);
      expect(said(app)).not.toContain(en["fault.kept"]);
      const again = await xl([server], { storage: app.storage(), modules: safe.modules });
      await again.waitFor("id:notice");
      expect(said(again)).not.toContain("of one");

      // The line is back: the sign-in comes by itself.
      server.down = null;
      await app.setNetworkState({ kind: "wifi" });
      await app.waitFor("id:auth.sign-in:root:submit");
      expect(said(app)).not.toContain(en["screen.out"]);
      // Asked for again once, and not for ever.
      expect(asked(app, "screen:auth.sign-in")).toBe(2);
    }
  });

  test("does not wait for a server that does not answer, and tells it with the token once", async () => {
    const { app, server, safe } = await signedIn({});
    server.slow.set("auth.sign_out", 3_600_000);
    server.slow.set("screen:auth.sign-in", 3_600_000);
    let keptThen = -1;
    const answer = server.answer.bind(server);
    server.answer = (request) => {
      if (request.body?.includes('"auth.sign_out"') === true) keptThen = safe.items.size;
      return answer(request);
    };
    await app.press("id:sign-out");
    out(app, safe);
    // Closed in the middle, and opened again.
    server.slow.delete("screen:auth.sign-in");
    const again = await xl([server], { storage: app.storage(), modules: safe.modules });
    await again.waitFor("id:auth.sign-in:root:submit");
    expect(asked(again, "screen:partners.list")).toBe(0);
    const told = app.requests().filter((request) => request.body?.includes('"auth.sign_out"'));
    expect(told.map((request) => request.headers["authorization"])).toEqual(["Bearer kept"]);
    // By then the phone had forgotten.
    expect(keptThen).toBe(0);
  });

  test("the answers to what was asked before it change nothing after it", async () => {
    const { app, server, safe } = await signedIn();
    server.slow.set("screen:partners.partner", 1_200);
    await app.press("label:Customer 2 of one");
    await app.press("id:sign-out");
    server.slow.clear();
    await signIn(app);
    await app.waitFor("text:Customer 1 of one");
    await app.wait(1_400);
    // Neither its page nor, had it been refused, the end of the new session.
    expect(app.shows("text:customer2@one.example")).toBe(false);
    expect(app.shows("text:Customer 1 of one")).toBe(true);
    expect(safe.items.size).toBe(1);
  });

  test("a refusal of the old session does not end the new one", async () => {
    const { app, server, safe } = await signedIn();
    server.slow.set("screen:partners.partner", 1_200);
    server.fails.set("screen:partners.partner", { status: 401, body: { code: "identity.no_session" } });
    await app.press("label:Customer 2 of one");
    await app.press("id:sign-out");
    await signIn(app);
    await app.waitFor("text:Customer 1 of one");
    await app.wait(1_400);
    expect(app.shows("id:auth.sign-in:root:submit")).toBe(false);
    expect(said(app)).not.toContain(en["screen.signed_out"]);
    expect(safe.items.size).toBe(1);
  });
});
