/** What a person typed is theirs until the server has said that it was done. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import words from "./fixtures/i18n/words.json";
import { EMAIL, FakeServer, PASSWORD, screen } from "./fake";
import { asked, place, signIn, xl } from "./steps";

const ONE = "https://one.example.com";
const FORM = "screen:partners.form";
const RECORD = "screen:partners.partner";
const NO_LINE = "io: Network is unreachable";

type Part = Record<string, unknown>;

const LIST_COLUMNS = [{ field: "name", label: "partners.field.name" }];
const NAME: Part = { id: "name", component: "Field", field: "name", label: "partners.field.name" };

async function signedIn(
  ready: (server: FakeServer) => void = () => undefined,
  locale = "en-US",
): Promise<{
  app: App;
  server: FakeServer;
}> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  for (const name of ["talk.write", "partners.update", "partners.create", "dashboards.save"]) {
    server.writes.set(name, () => ({ id: "done" }));
  }
  server.screens.set("screen:shell.boards", screen("screen:shell.boards", [
    { component: "Text", text: "The boards" },
  ]));
  ready(server);
  const app = await xl([server], {
    locale,
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor("text:Customer 1 of one");
  return { app, server };
}

async function onRecord(): Promise<{ app: App; server: FakeServer }> {
  const at = await signedIn();
  await at.app.press("label:Customer 2 of one");
  await at.app.waitFor("id:partners.partner:talk:text");
  return at;
}

async function onForm(
  parts: readonly Part[],
  model: Part = {},
  options: { locale?: string; ready?: (server: FakeServer) => void } = {},
): Promise<{ app: App; server: FakeServer }> {
  const at = await signedIn((server) => {
    server.screens.set(FORM, screen(FORM, parts, model));
    options.ready?.(server);
  }, options.locale);
  await at.app.press("id:partners.list:add");
  await at.app.waitFor(`id:scroll:${FORM}`);
  return at;
}

const said = (app: App): string => app.texts().join(" ");

describe("numbers typed on the phone", () => {
  const root = "id:partners.form:root";
  const send = root + ":submit";
  const box = "id:partners.form:amount";
  const form = { component: "Form", submit: "partners.create", children: ["amount"] };
  const amount = { id: "amount", component: "Field", field: "amount", input: "money", label: "accounting.field.balance" };
  const question = (lang: "en" | "tr", decimal: string) =>
    words[lang]["field.ambiguous_number"].replace("{decimal}", decimal).replace("{grouped}", "1500");

  for (const [locale, lang, decimal] of [["tr-TR", "tr", "1,50"], ["en-US", "en", "1.50"]] as const) {
    for (const typed of ["1.500", "1,500"]) {
      test(`money typed as ${typed} in ${lang} stays until the person chooses`, async () => {
        const { app, server } = await onForm([form, { ...amount, default: "1.500" }], {}, { locale });
        await app.clear(box);
        await app.type(box, typed);
        await app.press(send);
        expect(app.texts()).toContain(question(lang, decimal));
        expect(app.value(box)).toBe(typed);
        expect(asked(app, "partners.create")).toBe(0);
        await app.clear(box);
        await app.type(box, decimal);
        await app.press(send);
        await app.waitUntil(() => server.did.length === 1);
        expect(server.did[0]?.input).toEqual({ amount: "1.50" });
      });
    }
  }

  test("an untouched amount goes as it came and a cleared one stays out", async () => {
    const { app, server } = await onForm([form, { ...amount, default: "1.500" }]);
    await app.press(send);
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input).toEqual({ amount: "1.500" });
    await app.waitUntil(() => app.enabled(box));
    await app.clear(box);
    await app.press(send);
    await app.waitUntil(() => server.did.length === 2);
    expect(server.did[1]?.input).toEqual({});
  });

  test("a quantity keeps all its digits and follows the language of entry", async () => {
    const { app, server } = await onForm([form, { ...amount, input: "decimal" }], {}, { locale: "tr-TR" });
    await app.type(box, "1..500");
    await app.press(send);
    expect(app.texts()).toContain(words.tr["field.invalid_number"]);
    await app.clear(box);
    await app.type(box, "9.007.199.254.740.993,0100");
    await app.setLocaleSettings({ languages: ["en-US"] });
    await app.press(send);
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input).toEqual({ amount: "9007199254740993.0100" });
  });

  test("a whole number suggests only the whole reading", async () => {
    const { app, server } = await onForm([form, { ...amount, input: "number" }]);
    await app.type(box, "1,500");
    await app.press(send);
    expect(app.texts()).toContain(words.en["field.ambiguous_integer"].replace("{grouped}", "1500"));
    await app.clear(box);
    await app.type(box, "1,,2");
    await app.press(send);
    expect(app.texts()).toContain(words.en["field.invalid_integer"]);
    expect(asked(app, "partners.create")).toBe(0);
    await app.clear(box);
    await app.type(box, "+1500");
    await app.press(send);
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input).toEqual({ amount: "1500" });
  });

  test("a record checks even a correction that looks like the stored amount", async () => {
    const { app, server } = await onForm([{
      component: "Detail", update: "partners.update", record: { "@path": "/partner" },
      rows: [{ field: "amount", label: amount.label, edit: { input: "money" } }],
    }], { partner: { id: "one-2", amount: "1.500" } });
    const edit = root + ":edit:amount";
    await app.press(root + ":value:amount");
    await app.clear(edit);
    await app.type(edit, "1.500");
    await app.press(root + ":save:amount");
    expect(app.texts()).toContain(question("en", "1.50"));
    expect(app.value(edit)).toBe("1.500");
    expect(asked(app, "partners.update")).toBe(0);
    await app.clear(edit);
    await app.type(edit, "1,50");
    await app.press(root + ":save:amount");
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input).toEqual({ id: "one-2", amount: "1.50" });
  });

  test("a wizard asks before the next step and sends the corrected amount", async () => {
    const { app, server } = await onForm([
      { ...form, component: "Wizard", children: ["amount", "name"] }, amount, NAME,
    ]);
    const next = root + ":next";
    await app.type(box, "1,500");
    await app.press(next);
    expect(app.texts()).toContain(question("en", "1.50"));
    expect(app.value(box)).toBe("1,500");
    await app.clear(box);
    await app.type(box, "1,50");
    await app.press(next);
    await app.type("id:partners.form:name", "1.500");
    await app.press(next);
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input).toEqual({ amount: "1.50", name: "1.500" });
  });

  test("a grid checks each quantity and names the cell that needs a choice", async () => {
    const { app, server } = await onForm([
      { ...form, matrix: "sales.order_matrix", children: ["product"] },
      { ...NAME, id: "product", field: "product" },
    ], {}, {
      ready: (server) => server.answers.set("sales.order_matrix", () => ({
        rows: { name: "Size", values: [{ id: "s", label: "Small" }] },
        columns: { name: "Colour", values: [{ id: "r", label: "Red" }, { id: "b", label: "Blue" }] },
      })),
    });
    await app.type("id:partners.form:product", "Bolt");
    const cell = root + ":matrix:cell:s:";
    await app.waitFor(cell + "r");
    await app.type(cell + "r", "2,5");
    await app.type(cell + "b", "1,500");
    await app.press(send);
    expect(app.texts()).toContain("Small Blue: " + question("en", "1.50"));
    expect(app.value(cell + "r")).toBe("2,5");
    expect(asked(app, "partners.create")).toBe(0);
    await app.clear(cell + "b");
    await app.press(send);
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input["cells"]).toEqual([{ values: ["s", "r"], qty: "2.5" }]);
  });

  for (const start of ["1,5", "1.5"]) {
    test(`a quantity begun as ${start} in English and finished in Turkish remembers both until cleared`, async () => {
      const { app, server } = await onForm([form, { ...amount, input: "decimal" }]);
      await app.type(box, start);
      await app.setLocaleSettings({ languages: ["tr-TR"] });
      await app.type(box, "00");
      await app.press(send);
      expect(app.texts()).toContain(question("tr", "1,50"));
      expect(asked(app, "partners.create")).toBe(0);
      await app.clear(box);
      await app.type(box, "1,500");
      await app.press(send);
      await app.waitUntil(() => server.did.length === 1);
      expect(server.did[0]?.input).toEqual({ amount: "1.500" });
    });
  }
});

/** Sends it when the line is gone, when the server refuses it and when the
 *  answer is lost, looks each time at what was typed, and then sends it. */
async function survives(
  { app, server }: { app: App; server: FakeServer },
  write: string,
  send: () => Promise<void>,
  typed: () => unknown,
): Promise<void> {
  const before = typed();
  server.down = NO_LINE;
  await app.setNetworkState({ kind: "none" });
  await send();
  await app.waitFor("id:notice");
  expect(["no line", typed()]).toEqual(["no line", before]);
  expect(said(app)).toContain(en["fault.not_sent"]);
  server.down = null;
  await app.setNetworkState({ kind: "wifi" });
  await app.press("id:dismiss");

  server.fails.set(write, { status: 400, body: { code: "partners.title.list" } });
  await send();
  await app.waitFor("id:notice-text");
  expect(["refused", typed()]).toEqual(["refused", before]);
  expect(said(app)).toContain("Partners");
  server.fails.clear();
  await app.press("id:dismiss");
  expect(server.did).toEqual([]);

  server.loses = "to a proxy";
  await send();
  await app.waitFor("id:notice");
  expect(["lost", typed()]).toEqual(["lost", before]);
  expect(said(app)).toContain(en["fault.maybe_sent"]);
  server.loses = "nothing";

  // The same again: the server did it the first time, and the app says so.
  await send();
  await app.waitFor(`text:${en["write.repeated"]}`);
  expect(server.did.map((each) => each.name)).toEqual([write]);
}

describe("what was typed stays until it was done", () => {
  test("in the message box of a record", async () => {
    const at = await onRecord();
    const { app, server } = at;
    const box = "id:partners.partner:talk:text";
    await app.type(box, "Call back on Monday");
    await survives(at, "talk.write", () => app.press("id:partners.partner:talk:send"), () => app.value(box));
    expect(server.did[0]?.input["text"]).toBe("Call back on Monday");
    // Then the record is read again, once, and the box is empty.
    await app.waitUntil(() => (app.value(box) ?? "") === "");
    await app.wait(100);
    expect(asked(app, RECORD)).toBe(2);
  });

  test("in a row of a record that is corrected", async () => {
    const at = await onRecord();
    const { app, server } = at;
    const box = "id:partners.partner:details:edit:city";
    await app.press("id:partners.partner:details:value:city");
    await app.type(box, "Izmir");
    await survives(at, "partners.update", () => app.press("id:partners.partner:details:save:city"), () => app.value(box));
    expect(server.did[0]?.input["city"]).toBe("Izmir");
    await app.waitFor(box, { state: "gone" });
  });

  test("in a form of several pages that opens nothing after it", async () => {
    const at = await onForm([
      { component: "Wizard", submit: "partners.create", children: ["page"] },
      { id: "page", component: "Card", plain: true, children: ["name"] },
      NAME,
    ]);
    const { app, server } = at;
    const box = "id:partners.form:name";
    await app.type(box, "Harbor Tools");
    await survives(at, "partners.create", () => app.press("id:partners.form:root:next"), () => app.value(box));
    expect(server.did[0]?.input).toEqual({ name: "Harbor Tools" });
  });

  test("in the form a table draws for a board", async () => {
    const at = await onForm(
      [{ component: "Table", build: "dashboards.save", columns: LIST_COLUMNS, rows: { "@path": "/boards" } }],
      { boards: [] },
    );
    const { app, server } = at;
    await app.type("id:partners.form:root:build:name", "Sales");
    await app.type("id:partners.form:root:build:title", "This month");
    await app.press("id:partners.form:root:build:add");
    const card = "id:partners.form:root:build:card:0";
    await app.waitFor(card);
    await survives(at, "dashboards.save", () => app.press("id:partners.form:root:build:save"), () => [
      app.value("id:partners.form:root:build:name"),
      app.shows(card),
    ]);
    expect((server.did[0]?.input["cards"] as unknown[]).length).toBe(1);
    await app.waitFor("text:The boards");
  });

  test("in a form in a window of its own, and the window stays open", async () => {
    const at = await onForm([
      { component: "Form", submit: "partners.create", dialog: true, title: "partners.title.list", children: ["name"] },
      NAME,
    ]);
    const { app } = at;
    const box = "id:partners.form:name";
    await app.press("id:partners.form:root:open");
    await app.type(box, "Harbor Tools");
    await survives(at, "partners.create", () => app.press("id:partners.form:root:submit"), () => app.value(box));
    await app.waitFor(box, { state: "gone" });
  });
});

describe("what was typed beside a write that was done", () => {
  test("stays while the record is read again, the next message too", async () => {
    const { app, server } = await onRecord();
    const box = "id:partners.partner:talk:text";
    await app.type(box, "Call back on Monday");
    server.writes.set("partners.update", (input) => {
      Object.assign(server.rows[1] ?? {}, { city: input["city"] });
      return { id: "one-2" };
    });
    await app.press("id:partners.partner:details:value:city");
    await app.type("id:partners.partner:details:edit:city", "Izmir");
    await app.press("id:partners.partner:details:save:city");
    // The new value is drawn, and the message is where it was.
    await app.waitFor("label:City: Izmir");
    expect(app.value(box)).toBe("Call back on Monday");

    server.slow.set(RECORD, 800);
    await app.press("id:partners.partner:talk:send");
    await app.waitUntil(() => (app.value(box) ?? "") === "");
    await app.type(box, "And on Tuesday");
    await app.wait(1_000);
    expect(app.value(box)).toBe("And on Tuesday");
    expect(server.did.map((each) => each.name)).toEqual(["partners.update", "talk.write"]);
  });
});

describe("while a write is on its way", () => {
  const TALK = "id:partners.partner:talk:text";
  const CITY = "id:partners.partner:details:edit:city";
  const FIELDS: readonly Part[] = [
    { component: "Form", submit: "partners.create", children: ["name", "city"] },
    NAME,
    { id: "city", component: "Field", field: "city", label: "partners.field.city" },
  ];

  /** Types `text`, sends it slowly, and goes on typing before the answer is
   *  there: the part takes nothing, and says so to a screen reader. Refused, it
   *  is open again with what was typed, and what is added then is sent with it.
   *  The keys are a keyboard's: `app.type` would give the box the focus first. */
  async function closes(
    { app, server }: { app: App; server: FakeServer },
    write: string,
    send: string,
    box: string,
    text: string,
  ): Promise<void> {
    const sending = `label:${en["part.sending"]}`;
    server.slow.set(write, 1_000);
    server.fails.set(write, { status: 400, body: { code: "partners.title.list" } });
    await app.type(box, text);
    await app.keyboard.press("x");
    expect([app.enabled(box), app.value(box)]).toEqual([true, `${text}x`]);
    await app.press(send);
    await app.keyboard.press("y");
    expect([app.enabled(box), app.value(box)]).toEqual([false, `${text}x`]);
    const heard = app.accessibility(sending);
    expect([heard?.disabled, heard?.busy, heard?.children]).toEqual([true, true, []]);
    await app.waitFor("id:notice-text");
    expect([app.enabled(box), app.value(box), app.shows(sending)]).toEqual([true, `${text}x`, false]);

    server.fails.clear();
    await app.type(box, "z");
    await app.press(send);
    await app.keyboard.press("y");
    await app.waitUntil(() => server.did.length === 1);
    expect(Object.values(server.did[0]?.input ?? {})).toContain(`${text}xz`);
  }

  test("the message box is closed, and open again after it", async () => {
    const at = await onRecord();
    const { app } = at;
    await closes(at, "talk.write", "id:partners.partner:talk:send", TALK, "Call back on Monday");
    await app.waitUntil(() => (app.value(TALK) ?? "") === "" && app.enabled(TALK));
    await app.type(TALK, "And on Tuesday");
    expect(app.value(TALK)).toBe("And on Tuesday");
  });

  test("the row of a record that is corrected is closed, and the message box is not", async () => {
    const at = await onRecord();
    const { app, server } = at;
    await app.press("id:partners.partner:details:value:city");
    await closes(at, "partners.update", "id:partners.partner:details:save:city", CITY, "Izmir");
    await app.waitFor(CITY, { state: "gone" });
    server.slow.set("partners.update", 1_000);
    await app.press("id:partners.partner:details:value:city");
    await app.type(CITY, "Ankara");
    await app.press("id:partners.partner:details:save:city");
    await app.type(TALK, "Half a thought");
    await app.waitFor(CITY, { state: "gone" });
    expect(app.value(TALK)).toBe("Half a thought");
  });

  test("every field of a form is closed, and open again after it", async () => {
    const at = await onForm(FIELDS);
    const { app } = at;
    await app.type("id:partners.form:name", "Harbor Tools");
    await closes(at, "partners.create", "id:partners.form:root:submit", "id:partners.form:city", "Izmir");
    await app.waitUntil(() => app.enabled("id:partners.form:name"));
    expect(app.value("id:partners.form:name") ?? "").toBe("");
  });

  test("a form that is not drawn takes no room, and one that is does", async () => {
    const below = async (when: unknown): Promise<number> => {
      const { app } = await onForm(
        [
          { component: "Card", plain: true, children: ["above", "form", "below"] },
          { id: "above", component: "Text", text: "Above" },
          { id: "form", component: "Form", submit: "partners.create", when: { "@path": "/open" }, children: ["name"] },
          NAME,
          { id: "below", component: "Text", text: "Below" },
        ],
        { open: when },
      );
      expect(app.shows("id:partners.form:name")).toBe(Boolean(when));
      const [above, under] = [app.layout("text:Above"), app.layout("text:Below")];
      return (under?.y ?? 0) - (above?.y ?? 0) - (above?.height ?? 0);
    };
    const { app } = await onForm([
      { component: "Card", plain: true, children: ["above", "below"] },
      { id: "above", component: "Text", text: "Above" },
      { id: "below", component: "Text", text: "Below" },
    ]);
    const [above, under] = [app.layout("text:Above"), app.layout("text:Below")];
    const gap = (under?.y ?? 0) - (above?.y ?? 0) - (above?.height ?? 0);
    expect([await below(""), await below(false)]).toEqual([gap, gap]);
    expect((await below("yes")) > gap + 44).toBe(true);
  });

  test("the person can still leave the page", async () => {
    const { app, server } = await onForm(FIELDS);
    server.slow.set("partners.create", 1_000);
    await app.type("id:partners.form:name", "Harbor Tools");
    await app.press("id:partners.form:root:submit");
    expect(app.enabled("id:partners.form:name")).toBe(false);
    await app.back();
    await app.waitFor("text:Customer 1 of one");
  });
});

describe("an answer that comes late", () => {
  const BACK: readonly Part[] = [
    { component: "Form", submit: "partners.create", after: "back", children: ["name"] },
    NAME,
  ];
  const box = "id:partners.partner:talk:text";

  test("leaves the page that was opened meanwhile, and what was typed there", async () => {
    for (const refused of [false, true]) {
      const { app, server } = await onForm(BACK);
      server.slow.set("partners.create", 1_500);
      if (refused) server.fails.set("partners.create", { status: 502, body: "gone" });
      await app.type("id:partners.form:name", "Harbor Tools");
      await app.press("id:partners.form:root:submit");
      await app.back();
      await app.press("label:Customer 2 of one");
      await app.waitFor(box);
      await app.type(box, "Half a thought");
      await app.wait(1_700);
      expect(app.shows("text:customer2@one.example")).toBe(true);
      expect(app.value(box)).toBe("Half a thought");
      // The form is closed, so nobody is told that it still holds anything.
      expect(said(app).includes(en["fault.maybe_sent_gone"])).toBe(refused);
      expect(said(app)).not.toContain(en["fault.maybe_sent"]);
      await app.back();
      await app.waitFor("text:Customer 1 of one");
    }
  });

  test("reads the page it was sent from again where that lies, under the one on top", async () => {
    const { app, server } = await onForm([
      { component: "Card", children: ["form", "go"] },
      { id: "form", component: "Form", submit: "partners.create", children: ["name"] },
      NAME,
      { id: "go", component: "Button", action: RECORD, context: { id: "one-2" }, label: "action.save" },
    ]);
    server.slow.set("partners.create", 1_500);
    await app.type("id:partners.form:name", "Harbor Tools");
    await app.press("id:partners.form:form:submit");
    await app.press("id:partners.form:go");
    await app.waitFor(box);
    await app.type(box, "Half a thought");
    await app.waitUntil(() => asked(app, FORM) === 2);
    await app.wait(100);
    expect(app.value(box)).toBe("Half a thought");
    await app.back();
    await app.waitFor("id:partners.form:name");
    expect(app.value("id:partners.form:name") ?? "").toBe("");
  });

  test("does not hold up what is sent from another page, and the same page says that it waits", async () => {
    const { app, server } = await onRecord();
    const save = (field: string): Promise<void> => app.press(`id:partners.partner:details:save:${field}`);
    server.slow.set("partners.update", 1_500);
    await app.press("id:partners.partner:details:value:city");
    await app.type("id:partners.partner:details:edit:city", "Izmir");
    await save("city");
    await app.type(box, "Call back on Monday");
    await app.press("id:partners.partner:talk:send");
    expect(said(app)).toContain(en["fault.in_flight"]);
    expect(app.value(box)).toBe("Call back on Monday");
    await app.back();
    await app.press("label:Customer 3 of one");
    await app.waitFor("text:customer3@one.example");
    await app.type(box, "Hello");
    await app.press("id:partners.partner:talk:send");
    await app.waitUntil(() => server.did.some((each) => each.name === "talk.write"), { timeout: 1_000 });
    expect(server.did.map((each) => each.input["text"] ?? each.input["city"])).toEqual(["Izmir", "Hello"]);
  });

  test("to a page that was gone back from opens nothing over the one that is there", async () => {
    const { app, server } = await onForm([
      { component: "Form", submit: "partners.create", after: "screen:shell.boards", children: ["name"] },
      NAME,
    ]);
    server.slow.set("partners.create", 600);
    await app.type("id:partners.form:name", "Harbor Tools");
    await app.press("id:partners.form:root:submit");
    await app.back();
    await app.waitUntil(() => server.did.length === 1);
    await app.wait(800);
    expect(app.shows("text:Customer 1 of one")).toBe(true);
    expect(asked(app, "screen:shell.boards")).toBe(0);
  });
});

describe("a session that ended while something was typed", () => {
  const box = "id:partners.partner:talk:text";
  const OTHER = "kerem@example.com";

  /** A message whose sending the server refuses, as the session is over. */
  async function ended(): Promise<{ app: App; server: FakeServer }> {
    const at = await onRecord();
    const { app, server } = at;
    await app.type(box, "Call back on Monday");
    server.sessions.clear();
    await app.press("id:partners.partner:talk:send");
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(said(app)).toContain(en["screen.signed_out_typed"]);
    // Nobody gets back to it past the sign-in.
    await app.back().catch(() => undefined);
    expect(app.shows("id:auth.sign-in:root:submit")).toBe(true);
    expect(app.shows(box)).toBe(false);
    return at;
  }

  test("has it still there once the same person signed in, and it can be sent", async () => {
    const { app, server } = await ended();
    await signIn(app, PASSWORD, EMAIL);
    await app.waitFor(box);
    expect(app.value(box)).toBe("Call back on Monday");
    await app.press("id:partners.partner:talk:send");
    await app.waitUntil(() => server.did.length === 1);
    expect(server.did[0]?.input["text"]).toBe("Call back on Monday");
    await app.waitUntil(() => (app.value(box) ?? "") === "");
    await app.back();
    await app.waitFor("text:Customer 1 of one");
  });

  /** The same, after the server did it and its answer was lost. */
  async function endedAfterALostAnswer(): Promise<{ app: App; server: FakeServer; keys: () => unknown[] }> {
    const { app, server } = await onRecord();
    await app.type(box, "Call back on Monday");
    server.loses = "to a proxy";
    await app.press("id:partners.partner:talk:send");
    await app.waitFor("id:notice");
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    server.loses = "nothing";
    server.sessions.clear();
    await app.press("id:partners.partner:talk:send");
    await app.waitFor("id:auth.sign-in:root:submit");
    const keys = (): unknown[] =>
      app
        .requests()
        .filter((request) => request.body?.includes('"name":"talk.write"'))
        .map((request) => request.headers["idempotency-key"]);
    expect(server.did.length).toBe(1);
    return { app, server, keys };
  }

  test("after a lost answer sends the same again once the same person signed in, and it is done once", async () => {
    const { app, server, keys } = await endedAfterALostAnswer();
    await signIn(app, PASSWORD, EMAIL);
    await app.waitFor(box);
    await app.press("id:partners.partner:talk:send");
    await app.waitFor(`text:${en["write.repeated"]}`);
    expect(server.did.length).toBe(1);
    expect(keys().length).toBe(3);
    expect(new Set(keys()).size).toBe(1);
  });

  test("after a lost answer is another write when somebody else sends the same words", async () => {
    const { app, server } = await endedAfterALostAnswer();
    server.email = OTHER;
    await signIn(app, PASSWORD, OTHER);
    await app.waitFor("text:Customer 1 of one");
    await app.press("label:Customer 2 of one");
    await app.waitFor(box);
    expect(app.value(box) ?? "").toBe("");
    await app.type(box, "Call back on Monday");
    await app.press("id:partners.partner:talk:send");
    await app.waitUntil(() => server.did.length === 2);
    await app.waitUntil(() => (app.value(box) ?? "") === "");
    expect(said(app)).not.toContain(en["write.repeated"]);
  });

  test("whose it was the server never said has lost it, says so, and opens nothing for whoever is next", async () => {
    for (const how of ["sending", "opening"]) {
      const { app, server } = await signedIn((each) => {
        each.fails.set("shell.describe", { status: 503, body: { code: "db.busy" } });
      });
      if (how === "sending") {
        await app.press("label:Customer 2 of one");
        await app.waitFor(box);
        await app.type(box, "Call back on Monday");
      }
      server.sessions.clear();
      await app.press(how === "sending" ? "id:partners.partner:talk:send" : "label:Customer 2 of one");
      await app.waitFor("id:auth.sign-in:root:submit");
      expect([how, said(app).includes(en["screen.signed_out_lost"])]).toEqual([how, how === "sending"]);
      expect(said(app)).not.toContain(en["screen.signed_out_typed"]);
      const before = asked(app, RECORD);
      server.email = OTHER;
      await signIn(app, PASSWORD, OTHER);
      await app.waitFor("text:Customer 1 of one");
      await app.wait(100);
      expect([how, asked(app, RECORD)]).toEqual([how, before]);
      expect(app.shows(box)).toBe(false);
    }
  });

  test("shows somebody else who signs in nothing of it", async () => {
    const { app, server } = await ended();
    server.email = OTHER;
    await signIn(app, PASSWORD, OTHER);
    await app.waitFor("text:Customer 1 of one");
    await app.wait(100);
    expect(app.shows(box)).toBe(false);
    expect(said(app)).not.toContain("Call back on Monday");
    expect(server.did).toEqual([]);
  });
});
