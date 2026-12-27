/** What a screen of the server may start by itself, without the person pressing
 *  anything: a read, or an action on the app's own short list. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { FakeServer, screen } from "./fake";
import { asked, place, xl } from "./steps";

const ONE = "https://one.example.com";
const FORM = "screen:partners.form";

type Part = Record<string, unknown>;

/** A person on a screen the test wrote, opened from the list. */
async function at(
  parts: readonly Part[],
  model: Part = {},
  ready: (server: FakeServer) => void = () => undefined,
): Promise<{ app: App; server: FakeServer }> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  server.screens.set(FORM, screen(FORM, parts, model));
  server.writes.set("partners.wipe", () => ({ id: "wiped" }));
  server.writes.set("talk.seen", () => ({ id: "seen" }));
  ready(server);
  const app = await xl([server], {
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor("text:Customer 1 of one");
  await app.press("text:Add partner");
  await app.waitFor("id:scroll:screen:partners.form");
  return { app, server };
}

const product = { id: "product", component: "Field", field: "product", label: "partners.field.name" };

/** A record whose name is corrected in its row, with this in the row's field. */
const corrected = (edit: Part, update = "partners.wipe"): readonly Part[] => [
  {
    component: "Detail",
    record: { "@path": "/partner" },
    rows: [{ field: "name", label: "partners.field.name", edit: { input: "text", ...edit } }],
    update,
  },
];
const PARTNER = { partner: { id: "one-1", name: "Cobalt", version: 1 } };
const ROW = "id:partners.form:root";

describe("without a press", () => {
  test("a write is not sent by a field inside a record's row", async () => {
    // The row's own action, and one no button of the record names.
    for (const update of ["partners.wipe", "partners.create"]) {
      const { app, server } = await at(corrected({ suggest: "partners.wipe" }, update), PARTNER);
      await app.press(`${ROW}:value:name`);
      await app.type(`${ROW}:edit:name`, " Harbor");
      await app.wait(700);
      expect(asked(app, "partners.wipe")).toBe(0);
      expect(server.did).toEqual([]);
      // Nor is it dropped without a word, and what was typed is there.
      expect(app.texts().join(" ")).toContain(en["screen.unasked"]);
      expect(app.value(`${ROW}:edit:name`)).toBe("Cobalt Harbor");
    }
  });

  test("a write is not sent by the search of a picker inside a record's row", async () => {
    const rows = Array.from({ length: 12 }, (_, n) => ({ id: String(n), name: `Row ${n}` }));
    const { app, server } = await at(
      corrected({ input: "record", from: "partners.wipe", value: "id", show: ["name"] }),
      { ...PARTNER, "partners.wipe": rows },
    );
    await app.press(`${ROW}:value:name`);
    await app.waitFor(`${ROW}:edit:name:search`);
    await app.type(`${ROW}:edit:name:search`, "Row 1");
    await app.wait(700);
    expect(asked(app, "partners.wipe")).toBe(0);
    expect(server.did).toEqual([]);
    expect(app.texts().join(" ")).toContain(en["screen.unasked"]);
  });

  test("a write is not sent because something was typed", async () => {
    const typed: readonly Part[][] = [
      [{ component: "Form", submit: "partners.create", variantChoices: "partners.wipe", children: ["product"] }, product],
      [{ component: "Form", submit: "partners.create", matrix: "partners.wipe", children: ["product"] }, product],
      // Not even one its own button would send.
      [{ component: "Form", submit: "partners.wipe", matrix: "partners.wipe", children: ["product"] }, product],
      [{ component: "Form", submit: "partners.create", children: ["product"] }, { ...product, suggest: "partners.wipe" }],
      [{ component: "Form", submit: "partners.create", children: ["product"] }, { ...product, suggest: "agents.draft", draft: true }],
    ];
    for (const parts of typed) {
      const { app, server } = await at(parts);
      server.writes.set("agents.draft", () => ({}));
      await app.type("id:partners.form:product", "Bolt M8");
      await app.wait(700);
      expect(asked(app, "partners.wipe") + asked(app, "agents.draft")).toBe(0);
      expect(server.did).toEqual([]);
    }
  });

  test("a write is not sent because a list was pulled to its end", async () => {
    const rows = Array.from({ length: 40 }, (_, n) => ({ id: String(n), name: `Row ${n}` }));
    const { app, server } = await at(
      [{ component: "Table", columns: [{ field: "name", grow: true, label: "partners.field.name" }], rowAction: "screen:partners.partner", rows: { "@path": "/rows" } }],
      { rows, _more: { rows: { action: "partners.wipe", input: { id: "one-1" }, cursor: "2" } } },
    );
    await app.scroll("id:scroll:screen:partners.form", 1_500);
    await app.wait(100);
    await app.press("id:more");
    await app.wait(100);
    expect(asked(app, "partners.wipe")).toBe(0);
    expect(server.did).toEqual([]);
  });

  test("a read is sent, and what it answers is drawn while what was typed stays", async () => {
    for (const [parts, answer, drawn] of [
      [
        [{ component: "Form", submit: "partners.create", matrix: "partners.asks", children: ["product"] }, product],
        {
          rows: { name: "Size", values: [{ id: "s", label: "Small" }] },
          columns: { name: "Colour", values: [{ id: "r", label: "Red" }] },
        },
        "Small",
      ],
      [
        [{ component: "Form", submit: "partners.create", children: ["product"] }, { ...product, suggest: "partners.asks" }],
        { suggestions: ["Bolt M8", "Bolt M10"] },
        "Bolt M10",
      ],
    ] as const) {
      const { app } = await at(parts, {}, (server) => void server.answers.set("partners.asks", () => answer));
      await app.type("id:partners.form:product", "Bolt");
      await app.waitFor(`text:${drawn}`);
      expect(app.shows("text:matrix.failed")).toBe(false);
      expect(app.value("id:partners.form:product")).toBe("Bolt");
      expect(asked(app, FORM)).toBe(1);
      await app.type("id:partners.form:product", " M");
      await app.waitUntil(() => asked(app, "partners.asks") === 2);
      // Which actions only read is asked of the server once.
      expect(asked(app, "shell.describe")).toBe(1);
    }
  });

  test("an open conversation is marked as read, once, and the page is not read again", async () => {
    const { app, server } = await at(
      [{ component: "Conversation", kind: "partner", screen: "partners.form", rows: { "@path": "/talk" }, around: { "@path": "/around" } }],
      { talk: [], around: { talk: "r_partner_one1", people: [], unread: true } },
    );
    await app.waitUntil(() => server.did.length === 1);
    await app.wait(200);
    expect(server.did).toEqual([{ name: "talk.seen", input: { id: "r_partner_one1" } }]);
    expect(asked(app, FORM)).toBe(1);
    expect(app.shows("id:notice")).toBe(false);
  });
});

describe("with a press", () => {
  test("a write that the same part also asks while somebody types is sent, once", async () => {
    // By a record's row.
    const row = await at(corrected({ suggest: "partners.wipe" }), PARTNER);
    await row.app.press(`${ROW}:value:name`);
    await row.app.type(`${ROW}:edit:name`, " Harbor");
    await row.app.wait(700);
    expect(row.server.did).toEqual([]);
    await row.app.press(`${ROW}:save:name`);
    await row.app.waitUntil(() => row.server.did.length === 1);
    expect(row.server.did[0]?.input).toEqual({ id: "one-1", version: 1, name: "Cobalt Harbor" });
    // And by a form's own button.
    for (const typed of ["matrix", "variantChoices"]) {
      const { app, server } = await at([
        { component: "Form", submit: "partners.wipe", [typed]: "partners.wipe", children: ["product"] },
        product,
      ]);
      await app.type("id:partners.form:product", "Bolt M8");
      await app.wait(700);
      expect([typed, server.did]).toEqual([typed, []]);
      await app.press("id:partners.form:root:submit");
      await app.waitUntil(() => server.did.length === 1);
      expect(server.did[0]?.input["product"]).toBe("Bolt M8");
      await app.wait(700);
      expect(server.did.length).toBe(1);
    }
  });

  test("a form's own button and a button send their writes", async () => {
    const { app, server } = await at([
      { component: "Card", children: ["form", "wipe"] },
      { id: "form", component: "Form", submit: "partners.create", children: ["product"] },
      product,
      { id: "wipe", component: "Button", action: "partners.wipe", label: "action.save" },
    ]);
    server.writes.set("partners.create", () => ({ id: "made" }));
    await app.press("id:partners.form:wipe");
    await app.waitUntil(() => server.did.length === 1);
    await app.type("id:partners.form:product", "Bolt M8");
    await app.press("id:partners.form:form:submit");
    await app.waitUntil(() => server.did.length === 2);
    expect(server.did.map((each) => each.name)).toEqual(["partners.wipe", "partners.create"]);
  });
});

describe("a server that does not say which actions only read", () => {
  test("is asked again the next time, and the person is told", async () => {
    const server = new FakeServer(ONE, { key: "one", customers: 30 });
    server.sessions.add("kept");
    server.describes = "nothing";
    const app = await xl([server], {
      storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
    });
    await app.waitFor("text:Customer 1 of one");
    await app.type("id:partners.list:table:search", "customer 30");
    await app.submit("id:partners.list:table:search");
    await app.waitFor(`text:${en["fault.answer"]} ${en["fault.kept"]}`);
    expect(asked(app, "partners.list")).toBe(0);
    server.describes = "reads";
    await app.press("id:retry");
    await app.waitFor("text:Customer 1 of one", { state: "gone" });
    expect(app.shows("text:Customer 30 of one")).toBe(true);
    expect(app.shows("id:notice")).toBe(false);
  });
});
