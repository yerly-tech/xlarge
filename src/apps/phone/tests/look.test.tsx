/** How it looks and reads: narrow, large, dark, in three languages, aloud. */

import { describe, expect, test, type App, type OpenOptions } from "nsh/test";
import de from "../client/i18n/de.json";
import en from "../client/i18n/en.json";
import tr from "../client/i18n/tr.json";
import manifest from "../xl/nsh.json";
import { FakeServer } from "./fake";
import { place, xl } from "./steps";

const ONE = "https://one.example.com";

type Node = ReturnType<App["layoutTree"]>[number];

/** Views wider than the screen, outside a part that moves sideways. */
function tooWide(app: App, width: number): string[] {
  const found: string[] = [];
  const visit = (nodes: readonly Node[]): void => {
    for (const node of nodes) {
      if (node.testID?.endsWith(":sideways") === true) continue;
      const { x, width: wide } = node.frame;
      if (!node.hidden && wide > 0 && (x < -0.5 || x + wide > width + 0.5)) {
        found.push(`${node.testID ?? node.type} at ${x} is ${wide} wide`);
      }
      visit(node.children);
    }
  };
  visit(app.layoutTree());
  return found;
}

async function list(options: Partial<OpenOptions> = {}): Promise<App> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  const app = await xl([server], {
    ...options,
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor("text:Customer 1 of one");
  return app;
}

describe("on a phone 320 points wide", () => {
  for (const fontScale of [1, 2]) {
    test(`nothing runs out of the screen at text size ${fontScale}`, async () => {
      const size = { width: 320, height: 568, fontScale };
      const first = await xl([], size);
      await first.waitFor("id:own");
      expect(tooWide(first, 320)).toEqual([]);
      await first.press("id:own");
      expect(tooWide(first, 320)).toEqual([]);

      const door = await xl([new FakeServer(ONE, { key: "one" })], {
        ...size,
        storage: { place: place(ONE, "one") },
      });
      await door.waitFor("id:auth.sign-in:root:submit");
      expect(tooWide(door, 320)).toEqual([]);

      const app = await list(size);
      expect(tooWide(app, 320)).toEqual([]);
      await app.press("label:Customer 1 of one");
      await app.waitFor("text:customer1@one.example");
      expect(tooWide(app, 320)).toEqual([]);
    });
  }

  test("a company's long name pushes nothing off the screen", async () => {
    const name = "Northern Lights Building Materials Trading and Logistics Limited Company";
    const server = new FakeServer(ONE, { key: "one" });
    server.sessions.add("kept");
    for (const row of server.rows) row["name"] = name;
    const app = await xl([server], {
      width: 320,
      height: 568,
      storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
    });
    await app.waitFor("text:C-1");
    expect(tooWide(app, 320)).toEqual([]);
    await app.press("id:partners.list:table:row:id:one-1");
    await app.waitFor("text:In use");
    expect(app.shows(`text:${name}`)).toBe(true);
    expect(tooWide(app, 320)).toEqual([]);
  });

  test("what is pressed is at least 44 points high", async () => {
    const app = await xl([], { width: 320, height: 568 });
    await app.waitFor("id:own");
    for (const id of ["account", "own"]) {
      expect(app.layout(`id:${id}`)?.height ?? 0).toBeGreaterThanOrEqual(44);
    }
    const customers = await list({ width: 320, height: 568 });
    expect(customers.layout("label:Customer 1 of one")?.height ?? 0).toBeGreaterThanOrEqual(44);
  });
});

describe("the bar at the top", () => {
  test("has a button that stays in it, at the largest text too", async () => {
    for (const fontScale of [1, 2, 3]) {
      const app = await list({ fontScale });
      // The system's bar is 44 points high and draws a button's shape itself.
      expect(app.layout("id:sign-out")?.height ?? 0).toBe(44);
      expect(app.viewStyle("id:sign-out")?.borderWidths).toBeUndefined();
    }
  });
});

describe("the look", () => {
  test("follows the phone into the dark, on the design's own colours", async () => {
    const { light, dark } = manifest.theme.cssVars;
    const app = await xl([]);
    await app.waitFor("id:connect");
    expect(app.viewStyle("id:connect")?.backgroundColor).toBe(`${light.background}ff`);
    await app.setColorScheme("dark");
    expect(app.viewStyle("id:connect")?.backgroundColor).toBe(`${dark.background}ff`);
  });

  test("speaks the phone's language, on its own screens and the server's", async () => {
    for (const [locale, own, title] of [
      ["tr-TR", tr, "Cariler"],
      ["en-GB", en, "Partners"],
      ["de-CH", de, "Partner"],
      // A language this app has not is read in English.
      ["fr-FR", en, null],
    ] as const) {
      const app = await xl([], { locale });
      await app.waitFor("id:own");
      expect(app.texts()).toContain(own["connect.own"]);
      if (title === null) continue;
      const customers = await list({ locale });
      expect(customers.texts()).toContain(title);
      expect(customers.texts()).toContain(own["bar.sign_out"]);
      const language = locale.slice(0, 2);
      expect(customers.requests().every((r) => r.headers["x-xl-language"] === language)).toBe(true);
    }
  });
});

describe("read aloud", () => {
  test("every box and button has a name, and a refusal is an alert", async () => {
    const unnamed: string[] = [];
    const visit = (node: ReturnType<App["accessibility"]>): void => {
      if (node === null) return;
      if (["button", "textbox", "switch", "checkbox"].includes(String(node.role)) && !node.label) {
        unnamed.push(JSON.stringify(node));
      }
      for (const child of node.children ?? []) visit(child);
    };
    const app = await xl([]);
    await app.waitFor("id:own");
    visit(app.accessibility());
    await app.press("id:own");
    visit(app.accessibility());
    await app.press("id:go");
    await app.waitFor("id:refused");
    expect(app.accessibility("id:refused")?.role).toBe("alert");

    const customers = await list();
    visit(customers.accessibility());
    await customers.press("label:Customer 1 of one");
    await customers.waitFor("text:customer1@one.example");
    visit(customers.accessibility());
    expect(unnamed).toEqual([]);
  });
});
