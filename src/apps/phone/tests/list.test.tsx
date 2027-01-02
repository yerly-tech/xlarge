/** The customers: pages, search, a record, and a line that comes and goes. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { typedStart } from "../../web/src/list-answer";
import { FakeServer, screen } from "./fake";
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

  test("a search follows empty pages and pauses after ten", async () => {
    const { app, server } = await signedIn(5);
    const original = server.page.bind(server);
    server.page = (input) => {
      const at = Number(input["cursor"] ?? 0);
      if (input["query"] === "later" && at === 2) return original({ query: "Customer 4" });
      return { rows: [], nextCursor: at < 10 ? String(at + 1) : null };
    };
    const box = "id:partners.list:table:search";
    await app.type(box, "later");
    await app.submit(box);
    await app.waitFor("text:Customer 4 of one");
    await app.waitFor("text:Customer 1 of one", { state: "gone" });
    expect(asked(app, "partners.list")).toBe(3);
    await app.clear(box);
    await app.type(box, "missing");
    await app.submit(box);
    await app.waitFor("id:more");
    expect(asked(app, "partners.list")).toBe(13);
    expect(app.shows("id:partners.list:table:empty")).toBe(false);
    await app.press("id:more");
    await app.waitFor("id:partners.list:table:empty");
    expect(asked(app, "partners.list")).toBe(14);
  });

  test("searches on two pages finish independently when going back", async () => {
    const { app, server } = await signedIn(5, 2);
    const other = "screen:partners.partner";
    server.screens.set(other, screen(other, [
      { component: "Card", children: ["second"] },
      { id: "second", component: "Table", rows: { "@path": "/partners" },
        columns: [{ field: "name", label: "partners.field.name" }],
        rowAction: other, search: true, searchAction: "partners.list" },
    ], { partners: [] }));
    const original = server.page.bind(server);
    server.page = (input) => {
      if (input["query"] !== "first") return original(input);
      if (!input["cursor"]) return { rows: [], nextCursor: "next" };
      if (input["cursor"] === "next") {
        server.slow.set("partners.list", 1200);
        return { rows: [server.rows[2]!], nextCursor: "end" };
      }
      return { rows: [server.rows[4]!], nextCursor: null };
    };
    await app.type("id:partners.list:table:search", "first");
    await app.submit("id:partners.list:table:search");
    await app.waitFor("text:" + en["action.looking"]);
    server.slow.clear();
    await app.press("label:Customer 1 of one");
    const box = "id:partners.partner:second:search";
    await app.waitFor(box);
    await app.type(box, "Customer 4");
    await app.submit(box);
    await app.waitFor("text:Customer 4 of one");
    await app.back();
    await app.waitFor("text:Customer 3 of one");
    expect(app.shows("text:" + en["action.looking"])).toBe(false);
    await app.press("id:more");
    await app.waitFor("text:Customer 5 of one");
  });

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

test("Show refreshes the fields beside a list and keeps its original company", async () => {
  const { app, server } = await signedIn(5);
  const name = "screen:partners.partner";
  server.screens.set(name, screen(name, [
    { component: "Card", children: ["filter", "table", "warnings"] },
    { id: "filter", component: "Form", filters: "table", children: ["month"], submitLabel: "action.show" },
    { id: "month", component: "Field", input: "choice", field: "firstMonth", options: ["01", "07"],
      default: { saved: "/sheet/firstMonth", company: "/sheet/company" } },
    { id: "table", component: "Table", rows: { "@path": "/sheet/rows" }, searchAction: "partners.list",
      columns: [{ field: "name", label: "partners.field.name" }] },
    { id: "warnings", component: "Table", rows: { "@path": "/sheet/differences" },
      columns: [{ field: "name", label: "partners.field.name" }] },
  ], { sheet: { rows: [], differences: [], company: "south", firstMonth: "07" } }));
  let sent: unknown;
  server.page = (input) => {
    sent = input;
    return { rows: [server.rows[2]!], differences: [{ name: "Carry differs" }], firstMonth: "07",
      company: "south", nextCursor: null };
  };
  await app.press("label:Customer 1 of one");
  const show = "id:partners.partner:filter:submit";
  await app.waitFor(show);
  await app.press(show);
  await app.waitFor("text:Customer 3 of one");
  expect(sent).toEqual({ company: "south" });
  expect(app.shows("text:Carry differs")).toBe(true);
});

test("a first day nobody typed is the server's, and a typed one stays", async () => {
  const { app, server } = await signedIn(5);
  const name = "screen:partners.partner";
  const now = "2026-07-01";
  server.screens.set(name, screen(name, [
    { component: "Card", children: ["filter", "table"] },
    { id: "filter", component: "Form", filters: "table", children: ["from", "to"], submitLabel: "action.show" },
    { id: "from", component: "Field", input: "date", field: "from", default: { yearStartOf: "to", path: "/income/from" } },
    // A plain box: what is asked here is what goes out, not how the last day is picked.
    { id: "to", component: "Field", input: "text", field: "to" },
    { id: "table", component: "Table", rows: { "@path": "/income/rows" }, searchAction: "partners.list",
      columns: [{ field: "name", label: "partners.field.name" }] },
  ], { income: { rows: [], from: now } }));
  let sent: Record<string, unknown> = {};
  let shows = 0;
  // A year that begins in July, chosen here as the server chooses it.
  server.page = (input) => {
    sent = input;
    shows += 1;
    const to = String(input["to"] || "2027-01-02");
    const year = Number(to.slice(0, 4)) - (to.slice(5, 7) < "07" ? 1 : 0);
    return { rows: [{ name: `Shown ${shows}` }], from: input["from"] ?? `${year}-07-01`, nextCursor: null };
  };
  const first = "id:partners.partner:from";
  const last = "id:partners.partner:to";
  const pick = async (day: string): Promise<void> => {
    await app.press(`${first}:trigger`);
    await app.waitFor(`label:${day}`);
    await app.press(`label:${day}`);
  };
  const show = async (day: string): Promise<unknown> => {
    await app.clear(last);
    if (day !== "") await app.type(last, day);
    const next = shows + 1;
    await app.press("id:partners.partner:filter:submit");
    await app.waitFor(`text:Shown ${next}`);
    return sent["from"];
  };
  await app.press("label:Customer 1 of one");
  await app.waitFor("id:partners.partner:filter:submit");
  // Back, forward, back again, and with no last day at all.
  for (const day of ["2026-03-31", "2026-08-31", "2026-06-30", ""]) expect(await show(day)).toBe(undefined);
  await pick("2026-07-15");
  expect(await show("2026-08-31")).toBe("2026-07-15");
  expect(await show("2027-09-30")).toBe("2026-07-15");
  // An emptied one is the server's again.
  expect(typedStart("", "2026-07-15", "2026-07-15")).toBe(undefined);
  // The screen opened again starts anew.
  await app.back();
  await app.waitFor("label:Customer 1 of one");
  await app.press("label:Customer 1 of one");
  await app.waitFor("id:partners.partner:filter:submit");
  expect(await show("2026-03-31")).toBe(undefined);
});

test("each card sends only its own payment id and answer", async () => {
  const { app, server } = await signedIn(2);
  const other = "screen:partners.partner";
  server.screens.set(other, screen(other, [
    { component: "Card", children: ["payments"] },
    { id: "payments", component: "Table", rows: { "@path": "/payments" },
      columns: [{ field: "order", label: "partners.field.name" }],
      buttons: [
        { action: "payment.resolve_advance", label: "Same", field: "reviewId", input: { same: true } },
        { action: "payment.resolve_advance", label: "Separate", field: "reviewId", input: { same: false } },
      ] },
  ], { payments: [{ order: "First" }, { order: "Second", reviewId: "card" }] }));
  server.writes.set("payment.resolve_advance", () => {
    server.screens.set(other, screen(other, [
      { component: "Card", children: ["empty"] },
      { id: "empty", component: "Text", code: "No more payments" },
    ], {}));
    return { said: { code: "Saved separately" } };
  });
  await app.press("label:Customer 1 of one");
  await app.waitFor("text:Second");
  expect(app.count("label:Same")).toBe(1);
  expect(app.layout("label:Separate")!.height).toBeGreaterThan(43);
  await app.press("label:Separate");
  await app.waitUntil(() => server.did.length > 0);
  await app.waitFor("text:No more payments");
  await app.waitFor("text:Saved separately");
  expect(app.count("label:Separate")).toBe(0);
  expect(server.did).toEqual([{ name: "payment.resolve_advance", input: { id: "card", same: false } }]);
});
