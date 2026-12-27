/** The app's own frame: which server a page is of, and what the list of open
 *  apps shows. A server can say anything on its page and nothing outside it. */

import { describe, expect, test, type App } from "nsh/test";
import en from "../client/i18n/en.json";
import { FakeSafe, FakeServer, screen } from "./fake";
import { place, signIn, xl } from "./steps";

const EVIL = "https://xl.yerly.app.sign-in.example.com:8443";
const HOST = "xl.yerly.app.sign-in.example.com:8443";
const HERE = { place: place(EVIL, "acme") };

/** What a screen of the server draws, in the window's points. */
function drawnBy(app: App, page: string): { x: number; y: number; right: number }[] {
  const found: { x: number; y: number; right: number }[] = [];
  const visit = (nodes: ReturnType<App["layoutTree"]>, inside: boolean): void => {
    for (const node of nodes) {
      const { x, y, width } = node.frame;
      if (inside && !node.hidden && width > 0) found.push({ x, y, right: x + width });
      visit(node.children, inside || node.testID === `scroll:${page}`);
    }
  };
  visit(app.layoutTree(), false);
  return found;
}

/** The band lies over the page from edge to edge, and nothing of the server's
 *  reaches it or either edge. */
function framed(app: App, page: string, width: number): void {
  const bar = app.layout("id:server");
  if (bar === null) throw new Error("no band");
  expect([bar.x, bar.width, bar.hidden, bar.clipped]).toEqual([0, width, false, false]);
  const [content, ...parts] = drawnBy(app, page);
  expect(content?.y ?? 0).toBeGreaterThanOrEqual(bar.y + bar.height);
  expect(parts.length).toBeGreaterThan(2);
  for (const part of parts) {
    expect(part.y).toBeGreaterThanOrEqual(bar.y + bar.height);
    expect(part.x).toBeGreaterThan(0);
    expect(part.right).toBeLessThan(width);
  }
}

describe("the server's name", () => {
  test("is whole in the app's frame on the sign-in, before a letter is typed", async () => {
    for (const width of [320, 390]) {
      const app = await xl([new FakeServer(EVIL, { key: "acme" })], { storage: HERE, width });
      await app.waitFor("id:auth.sign-in:root:submit");
      expect(app.value("id:auth.sign-in:password") ?? "").toBe("");
      expect(app.texts()).toContain(HOST);
      expect(app.accessibility("id:server")?.label).toBe(`${en["bar.server"]} ${HOST}`);
      framed(app, "screen:auth.sign-in", width);
    }
  });

  test("is whole however long it is, on as many lines as it needs", async () => {
    const long = `https://xl.yerly.app.${"a-long-name-".repeat(5)}x.${"another-one-".repeat(5)}x.example.com`;
    const app = await xl([new FakeServer(long, { key: "acme" })], {
      storage: { place: place(long, "acme") },
      width: 320,
    });
    await app.waitFor("id:auth.sign-in:root:submit");
    const host = app.layout("id:server-host");
    expect(app.texts()).toContain(new URL(long).host);
    expect((host?.x ?? 0) + (host?.width ?? 999)).toBeLessThan(320);
    expect(host?.height ?? 0).toBeGreaterThan(50);
    framed(app, "screen:auth.sign-in", 320);
  });

  test("is on the second step, on the list and on a page that asks for a password later", async () => {
    const server = new FakeServer(EVIL, { key: "acme", secondStep: true });
    const app = await xl([server], { storage: HERE });
    await signIn(app);
    await app.waitFor("id:auth.second-step:enter:submit");
    expect(app.texts()).toContain(HOST);
    await app.type("id:auth.second-step:code", "123456");
    await app.press("id:auth.second-step:enter:submit");
    await app.waitFor("text:Add partner");
    expect(app.texts()).toContain(HOST);
    server.screens.set(
      "screen:partners.form",
      screen("screen:partners.form", [
        { component: "Form", submit: "auth.sign_in", children: ["password"] },
        { id: "password", component: "Field", field: "password", input: "password", label: "auth.field.password" },
      ]),
    );
    await app.press("text:Add partner");
    await app.waitFor("id:partners.form:root:submit");
    expect(app.texts()).toContain(HOST);
  });

  test("cannot be drawn over, or drawn again, by what the server sends", async () => {
    const server = new FakeServer(EVIL, { key: "acme" });
    const code = "Connected to xl.yerly.app";
    server.screens.set(
      "screen:auth.sign-in",
      screen("screen:auth.sign-in", [
        { component: "Columns", children: ["toast", "band", "card", "form"], widths: [1, 1, 1, 1] },
        { id: "toast", component: "Toast", code },
        { id: "band", component: "Button", action: "screen:auth.sign-in", label: code, variant: "primary" },
        { id: "card", component: "Card", title: code, heading: code, children: [] },
        { id: "form", component: "Form", submit: "auth.sign_in", children: ["password"] },
        { id: "password", component: "Field", field: "password", input: "password", label: code },
      ]),
    );
    const app = await xl([server], { storage: HERE });
    await app.waitFor("id:auth.sign-in:form:submit");
    expect(app.texts()).toContain(HOST);
    framed(app, "screen:auth.sign-in", 390);
    // Nor by what is said in the app's own notice: the band is over it.
    server.fails.set("auth.sign_in", { status: 401, body: { code } });
    await app.press("id:auth.sign-in:form:submit");
    await app.waitFor("id:notice");
    const bar = app.layout("id:server");
    expect(app.layout("id:notice")?.y ?? 0).toBeGreaterThanOrEqual((bar?.y ?? 0) + (bar?.height ?? 0));
  });

  test("is there while a page is still being asked for", async () => {
    const server = new FakeServer(EVIL, { key: "acme" });
    server.down = "io: Connection refused (os error 61)";
    const app = await xl([server], { storage: HERE });
    await app.waitFor("id:retry");
    expect(app.texts()).toContain(HOST);
  });
});

describe("the list of open apps", () => {
  test("shows the app's name on iOS, and nothing of what was on the screen", async () => {
    const server = new FakeServer(EVIL, { key: "acme" });
    const app = await xl([server], { storage: HERE });
    await signIn(app);
    await app.waitFor("text:Customer 1 of acme");
    expect(app.shows("id:cover")).toBe(false);
    for (const state of ["inactive", "background"] as const) {
      await app.setLifecycle(state);
      const { x, y, width, height } = app.layout("id:cover") ?? { x: -1, y: -1, width: 0, height: 0 };
      expect([x, y, width, height]).toEqual([0, 0, 390, 844]);
      expect(app.viewStyle("id:cover")?.backgroundColor?.endsWith("ff")).toBe(true);
    }
    await app.setLifecycle("active");
    expect(app.shows("id:cover")).toBe(false);
    expect(app.shows("text:Customer 1 of acme")).toBe(true);
  });

  test("is asked to leave the window out on Android", async () => {
    const server = new FakeServer(EVIL, { key: "acme" });
    const safe = new FakeSafe();
    const app = await xl([server], { storage: HERE, platform: "android", modules: safe.modules });
    await app.waitFor("id:auth.sign-in:root:submit");
    expect(safe.secured).toBeGreaterThan(0);
    await app.setLifecycle("background");
    expect(app.shows("id:cover")).toBe(false);
  });
});
