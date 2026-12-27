/** What is said of a write whose answer did not come, and that pressing again
 *  makes one record. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { FakeServer, screen } from "./fake";
import { place, xl } from "./steps";

const ONE = "https://one.example.com";
const FORM = "screen:partners.form";
const SAVE = "id:partners.form:root:submit";

/** A person at the form for a new customer, with a name typed. */
async function atTheForm(options: { clock?: Record<string, never> } = {}): Promise<{ app: App; server: FakeServer }> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  server.screens.set(
    FORM,
    screen(FORM, [
      { component: "Form", submit: "partners.create", after: "screen:partners.list", children: ["name"] },
      { id: "name", component: "Field", field: "name", label: "partners.field.name" },
    ]),
  );
  server.writes.set("partners.create", (input) => {
    const row = { ...server.rows[0], id: `new-${server.rows.length}`, name: input["name"] };
    server.rows.push(row);
    return row;
  });
  const app = await xl([server], {
    ...options,
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor("text:Customer 1 of one");
  await app.press("text:Add partner");
  await app.waitFor(SAVE);
  await app.type("id:partners.form:name", "Harbor Tools");
  return { app, server };
}

const keys = (app: App, name: string): (string | undefined)[] =>
  app
    .requests()
    .filter((request) => request.body?.includes(`"name":"${name}"`))
    .map((request) => request.headers["idempotency-key"]);
const said = (app: App): string => app.texts().join(" ");

describe("a write", () => {
  test("that was done and answered by a proxy may have been done, and again makes one record", async () => {
    const { app, server } = await atTheForm();
    server.loses = "to a proxy";
    await app.press(SAVE);
    await app.waitFor("id:notice");
    expect(server.did.length).toBe(1);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    expect(said(app)).not.toContain(en["fault.not_sent"]);
    expect(app.value("id:partners.form:name")).toBe("Harbor Tools");

    server.loses = "nothing";
    await app.press(SAVE);
    await app.waitFor("text:Harbor Tools");
    expect(said(app)).toContain(en["write.repeated"]);
    expect(server.did.length).toBe(1);
    const [first, second] = keys(app, "partners.create");
    expect(first?.length).toBe(32);
    expect(second).toBe(first);
  });

  test("that waits for an approval is said to wait, and is no record", async () => {
    const { app, server } = await atTheForm();
    server.becomes = "waiting";
    await app.press(SAVE);
    await app.waitFor("id:notice");
    expect(said(app)).toContain(en["write.waiting"]);
    expect(said(app)).not.toContain(en["write.repeated"]);
    expect(said(app)).not.toContain("Harbor Tools");
    expect(server.did.length).toBe(0);
    // It was asked for, so the same typed again asks for another.
    await app.press("text:Add partner");
    await app.waitFor(SAVE);
    await app.type("id:partners.form:name", "Harbor Tools");
    await app.press(SAVE);
    await app.waitFor("id:notice");
    expect(new Set(keys(app, "partners.create")).size).toBe(2);
  });

  test("a repeat of one that waits, or was refused, never reads as done", async () => {
    for (const [becomes, word] of [
      ["waiting", "write.waiting"],
      ["refused", "write.refused"],
    ] as const) {
      const { app, server } = await atTheForm();
      server.becomes = becomes;
      server.loses = "to a proxy";
      await app.press(SAVE);
      await app.waitFor("id:notice");
      server.loses = "nothing";
      await app.press(SAVE);
      await app.waitFor(`text:${en[word]}`);
      expect(said(app)).not.toContain(en["write.repeated"]);
      expect(server.did.length).toBe(0);
      // What was typed for a refused one is still there.
      if (becomes === "refused") expect(app.value("id:partners.form:name")).toBe("Harbor Tools");
    }
  });

  test("whose answer does not say what became of it is asked about, and never taken for done", async () => {
    const { app, server } = await atTheForm();
    // Neither the answer nor the second one says: nobody knows.
    server.unsaid = 2;
    await app.press(SAVE);
    await app.waitFor(`text:${en["write.unknown"]}`);
    expect(app.value("id:partners.form:name")).toBe("Harbor Tools");
    expect(server.did.length).toBe(1);
    // Pressed again, the first answer does not say and the second one does.
    server.unsaid = 1;
    await app.press(SAVE);
    await app.waitFor("text:Harbor Tools");
    expect(said(app)).not.toContain(en["write.unknown"]);
    expect(server.did.length).toBe(1);
    expect(keys(app, "partners.create").length).toBe(4);
    expect(new Set(keys(app, "partners.create")).size).toBe(1);
  });

  test("that waits behind an answer that does not say so is learnt to wait", async () => {
    const { app, server } = await atTheForm();
    server.becomes = "waiting";
    server.unsaid = 1;
    await app.press(SAVE);
    await app.waitFor(`text:${en["write.waiting"]}`);
    expect(said(app)).not.toContain(en["write.repeated"]);
    expect(server.did.length).toBe(0);
  });

  test("that nobody ever answers may have been done, and again makes one record", async () => {
    const { app, server } = await atTheForm({ clock: {} });
    server.loses = "for good";
    await app.press(SAVE);
    expect(server.did.length).toBe(1);
    await app.clock?.runFor(31_000);
    await app.waitFor("id:notice");
    expect(said(app)).toContain(en["fault.off"]);
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    server.loses = "nothing";
    await app.press(SAVE);
    await app.waitFor("text:Harbor Tools");
    expect(server.did.length).toBe(1);
  });

  test("that never reached the server was not sent, and goes the next time", async () => {
    const { app, server } = await atTheForm();
    for (const down of [
      "io: Connection refused (os error 61)",
      "io: failed to lookup address information: nodename nor servname provided, or not known",
    ]) {
      server.down = down;
      await app.press(SAVE);
      await app.waitFor("id:notice");
      expect(said(app)).toContain(en["fault.not_sent"]);
      expect(said(app)).not.toContain(en["fault.maybe_sent"]);
      await app.press("id:dismiss");
    }
    server.down = "io: connection reset by peer";
    await app.press(SAVE);
    await app.waitFor("id:notice");
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    server.down = null;
    await app.press(SAVE);
    await app.waitFor("text:Harbor Tools");
    expect(server.did.length).toBe(1);
  });

  test("with another input, or after the first was answered, is another write", async () => {
    const { app, server } = await atTheForm();
    server.loses = "to a proxy";
    await app.press(SAVE);
    await app.waitFor("id:notice");
    await app.type("id:partners.form:name", " Ltd");
    server.loses = "nothing";
    await app.press(SAVE);
    await app.waitFor("text:Harbor Tools Ltd");
    expect(server.did.length).toBe(2);
    // The same input typed again, once the list was drawn: a second customer.
    await app.press("text:Add partner");
    await app.waitFor(SAVE);
    await app.type("id:partners.form:name", "Harbor Tools Ltd");
    await app.press(SAVE);
    await app.waitFor("id:partners.list:table");
    expect(server.did.length).toBe(3);
    expect(new Set(keys(app, "partners.create")).size).toBe(3);
  });

  test("the server failed at may have been done, and is said in the server's words too", async () => {
    const { app, server } = await atTheForm();
    const create = server.writes.get("partners.create");
    server.writes.delete("partners.create");
    server.fails.set("partners.create", { status: 500, body: { code: "partners.title.list" } });
    await app.press(SAVE);
    await app.waitFor("id:notice");
    expect(said(app)).toContain(`Partners ${en["fault.maybe_sent"]}`);
    server.fails.set("partners.create", { status: 409, body: { code: "once.in_flight" } });
    await app.press(SAVE);
    await app.waitFor(`text:${en["fault.in_flight"]}`);
    server.fails.clear();
    if (create !== undefined) server.writes.set("partners.create", create);
    await app.press(SAVE);
    await app.waitFor("text:Harbor Tools");
    expect(new Set(keys(app, "partners.create")).size).toBe(1);
  });

  test("sent without a name takes no retry key, and nobody is promised that it is done once", async () => {
    const { app, server } = await atTheForm();
    for (const name of ["feedback.suggest_unnamed", "feedback.answer_unnamed"]) {
      server.writes.set(name, () => ({ id: "said" }));
      server.screens.set(
        FORM,
        screen(FORM, [
          { component: "Form", submit: name, after: "screen:partners.list", children: ["name"] },
          { id: "name", component: "Field", field: "name", label: "partners.field.name" },
        ]),
      );
      await app.back();
      await app.press("text:Add partner");
      await app.waitFor(SAVE);
      await app.type("id:partners.form:name", "More light");
      server.loses = "to a proxy";
      await app.press(SAVE);
      await app.waitFor("id:notice");
      expect(said(app)).toContain(en["fault.maybe_sent_door"]);
      expect(said(app)).not.toContain(en["fault.maybe_sent"]);
      expect(app.value("id:partners.form:name")).toBe("More light");
      expect(keys(app, name)).toEqual([undefined]);
      server.loses = "nothing";
      await app.press("id:dismiss");
    }
  });

  test("on a record that was done all the same is not done a second time", async () => {
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("kept");
    const app = await xl([server], {
      storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
    });
    await app.waitFor("text:Customer 2 of one");
    await app.press("label:Customer 2 of one");
    await app.waitFor("id:partners.partner:archive");
    server.loses = "to a proxy";
    await app.press("id:partners.partner:archive");
    await app.press("id:partners.partner:archive:ask:yes");
    await app.waitFor("id:notice");
    expect(said(app)).toContain(en["fault.maybe_sent"]);
    server.loses = "nothing";
    await app.press("id:partners.partner:archive");
    await app.press("id:partners.partner:archive:ask:yes");
    await app.waitFor("id:partners.partner:restore");
    expect(server.did.length).toBe(1);
  });
});
