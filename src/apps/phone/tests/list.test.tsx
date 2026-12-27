/** The customers: pages, search, a record, and a line that comes and goes. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { FakeServer } from "./fake";
import { place, xl } from "./steps";

const ONE = "https://one.example.com";
const NO_LINE = "io: Network is unreachable";
const OFF = "io: Connection refused (os error 61)";

async function signedIn(
  customers: number,
  page?: number,
): Promise<{ app: App; server: FakeServer }> {
  const server = new FakeServer(ONE, { key: "one", customers, ...(page && { page }) });
  server.sessions.add("kept");
  const app = await xl([server], {
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor("text:Customer 1 of one");
  return { app, server };
}

const asked = (app: App, name: string): number =>
  app.requests().filter((request) => request.body?.includes(`"name":"${name}"`)).length;

describe("the customers", () => {
  test("a page more comes near the end of the list, once", async () => {
    // A pull moves 10 points a frame, and each frame draws the page: short
    // pages, so that the end is near after a short one.
    const { app } = await signedIn(75, 35);
    expect(app.shows("text:Customer 35 of one")).toBe(true);
    expect(app.shows("text:Customer 36 of one")).toBe(false);
    const view = app.layout("id:scroll:screen:partners.list");
    const last = app.layout("id:more");
    if (view === null || last === null) throw new Error("no list");
    // How far to pull until two screens are left under the one shown.
    const near = last.y + last.height - view.y - view.height * 3;
    expect(near).toBeGreaterThan(100);
    expect(asked(app, "partners.list")).toBe(0);
    await app.scroll("id:scroll:screen:partners.list", 50);
    expect(asked(app, "partners.list")).toBe(0);
    await app.scroll("id:scroll:screen:partners.list", near);
    await app.waitFor("text:Customer 70 of one");
    expect(asked(app, "partners.list")).toBe(1);
    await app.press("id:more");
    await app.waitFor("text:Customer 75 of one");
    expect(app.shows("id:more")).toBe(false);
    expect(app.count("text:Customer 1 of one")).toBe(1);
  });

  test("ten thousand come by pages", async () => {
    const { app } = await signedIn(10_000);
    const began = performance.now();
    let slowest = 0;
    for (let page = 2; page <= 50; page += 1) {
      const at = performance.now();
      await app.press("id:more");
      await app.waitUntil(() => app.shows(`text:Customer ${page * 200} of one`), { timeout: 60_000 });
      slowest = Math.max(slowest, performance.now() - at);
    }
    console.log(
      `10,000 rows in 50 pages: ${Math.round(performance.now() - began)} ms, the slowest page ${Math.round(slowest)} ms`,
    );
    expect(app.shows("id:more")).toBe(false);
    expect(asked(app, "partners.list")).toBe(49);
    // How many, not how fast: a busy machine takes longer than a test's 30 s.
  }, 300_000);

  test("a search asks the server, and its pages are the search's", async () => {
    const { app } = await signedIn(450);
    await app.type("id:partners.list:table:search", "customer 4");
    await app.submit("id:partners.list:table:search");
    await app.waitFor("text:Customer 4 of one");
    await app.waitFor("text:Customer 1 of one", { state: "gone" });
    // 4, 40 to 49 and 400 to 450.
    expect(app.shows("text:Customer 450 of one")).toBe(true);
    expect(app.shows("id:more")).toBe(false);
    await app.clear("id:partners.list:table:search");
    await app.type("id:partners.list:table:search", "nobody at all");
    await app.submit("id:partners.list:table:search");
    await app.waitFor("text:Nothing here yet");
  });

  test("a row opens its record, and back is the list as it was", async () => {
    const { app } = await signedIn(450);
    await app.press("id:more");
    await app.waitFor("text:Customer 201 of one");
    await app.press("label:Customer 201 of one");
    await app.waitFor("text:customer201@one.example");
    const before = app.requests().length;
    await app.back();
    await app.waitFor("text:Customer 201 of one");
    expect(app.requests().length).toBe(before);
  });

  test("an action on a record is about that record, and the record is read again", async () => {
    const { app, server } = await signedIn(3);
    await app.press("label:Customer 2 of one");
    await app.waitFor("id:partners.partner:archive");
    await app.press("id:partners.partner:archive");
    await app.press("id:partners.partner:archive:ask:yes");
    await app.waitFor("id:partners.partner:restore");
    expect(server.rows.map((row) => row["archived"])).toEqual([false, true, false]);
  });
});

describe("a line that is lost", () => {
  test("keeps the list, says so, and asks again when told to", async () => {
    const { app, server } = await signedIn(450);
    server.down = OFF;
    await app.press("label:Customer 3 of one");
    await app.waitFor("id:notice");
    expect(app.texts().join(" ")).toContain(en["fault.off"]);
    expect(app.shows("text:Customer 3 of one")).toBe(true);
    await app.press("id:retry");
    await app.waitFor("id:notice");
    server.down = null;
    await app.press("id:retry");
    await app.waitFor("text:customer3@one.example");
    expect(app.shows("id:notice")).toBe(false);
  });

  test("asks again by itself when the line is back", async () => {
    const { app, server } = await signedIn(450);
    server.down = NO_LINE;
    await app.setNetworkState({ kind: "none" });
    await app.press("id:more");
    await app.waitFor("id:notice");
    expect(app.texts().join(" ")).toContain(en["fault.offline"]);
    expect(app.shows("text:Customer 200 of one")).toBe(true);
    server.down = null;
    await app.setNetworkState({ kind: "wifi" });
    await app.waitFor("text:Customer 400 of one");
    expect(app.shows("id:notice")).toBe(false);
  });

  test("from the start is a sentence and a button, never an empty screen", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.down = OFF;
    const app = await xl([server], { storage: { place: place(ONE, "one") } });
    await app.waitFor("id:retry");
    expect(app.texts().join(" ")).toContain(en["fault.off"]);
    expect(app.shows("id:change")).toBe(true);
    server.down = null;
    await app.press("id:retry");
    await app.waitFor("id:auth.sign-in:root:submit");
  });

  test("a write that did not get through is not sent again by itself", async () => {
    const { app, server } = await signedIn(3);
    await app.press("label:Customer 2 of one");
    await app.waitFor("id:partners.partner:archive");
    server.down = NO_LINE;
    await app.setNetworkState({ kind: "none" });
    await app.press("id:partners.partner:archive");
    await app.press("id:partners.partner:archive:ask:yes");
    await app.waitFor("id:notice");
    expect(app.texts().join(" ")).toContain(en["fault.not_sent"]);
    expect(app.shows("id:retry")).toBe(false);
    server.down = null;
    await app.setNetworkState({ kind: "wifi" });
    await app.wait(300);
    expect(asked(app, "partners.archive")).toBe(1);
    expect(server.rows.every((row) => row["archived"] === false)).toBe(true);
  });
});
