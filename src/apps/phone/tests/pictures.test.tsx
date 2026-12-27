/** Pictures: from the server the person joined, through the app's own door. */

import { describe, expect, test, type App } from "nsh/test";
import { XLARGE_DRAWN_COMPONENTS } from "a2ui-nsh";
import catalog from "../../../catalog/catalog.json";
import en from "../client/i18n/en.json";
import { FakeServer, screen } from "./fake";
import { place, xl } from "./steps";

const ONE = "https://one.example.com";
const PAGE = "screen:partners.form";
const FILES = "/api/v1/files/";

/** How many pictures are drawn as one. */
function drawn(app: App): number {
  let count = 0;
  const visit = (nodes: ReturnType<App["layoutTree"]>): void => {
    for (const node of nodes) {
      if (node.type === "image") count += 1;
      visit(node.children);
    }
  };
  visit(app.layoutTree());
  return count;
}

/** What stands at an address that is not this server's. */
const ELSEWHERE = [
  "https://tracker.example.net/seen.png",
  "//tracker.example.net/seen.png",
  "http://one.example.com/logo.png",
  "https://one.example.com:8443/logo.png",
  "https://one.example.com@tracker.example.net/logo.png",
  "https://me:secret@one.example.com/logo.png",
  "file:///etc/hosts",
  "asset:/icon.png",
  "data:text/html,hello",
];

/** A code as src/platform/src/report/print.rs draws one. */
const CODE =
  '<?xml version="1.0" standalone="yes"?><svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="232" height="232" viewBox="0 0 232 232" shape-rendering="crispEdges"><rect x="0" y="0" width="232" height="232" fill="#fff"/><path fill="#000" d="M32 32h8v8h-8z"/></svg>';

const withPictures = (src: unknown, label?: string): Promise<{ app: App; server: FakeServer }> =>
  withParts([{ component: "Image", src: { "@path": "/src" }, ...(label && { label }) }], { src });

async function withParts(
  parts: readonly Record<string, unknown>[],
  model: Record<string, unknown>,
): Promise<{ app: App; server: FakeServer }> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  server.files.set(`${FILES}logo`, { headers: { "content-type": "image/png" }, body: "a picture" });
  server.files.set("/brand/sign.jpg", { headers: { "content-type": "image/jpeg" }, body: "a sign" });
  server.files.set(`${FILES}page`, { headers: { "content-type": "text/html" }, body: "<html></html>" });
  server.files.set(`${FILES}drawing`, { headers: { "content-type": "image/svg+xml" }, body: "<svg/>" });
  server.screens.set(PAGE, screen(PAGE, parts, model));
  const app = await xl([server], {
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor("text:Customer 1 of one");
  await app.press("text:Add partner");
  await app.waitFor(`id:scroll:${PAGE}`);
  await app.wait(50);
  return { app, server };
}

const askedFor = (app: App): { url: string; as: string | undefined }[] =>
  app
    .requests()
    .filter((request) => request.method === "GET" && !request.url.includes("/i18n/"))
    .map((request) => ({ url: request.url, as: request.headers["authorization"] }));

describe("a picture", () => {
  test("a record holds is fetched with the session and drawn, one for each", async () => {
    const { app } = await withPictures(["logo", `${ONE}/brand/sign.jpg`], "partners.title.list");
    await app.waitUntil(() => drawn(app) === 2);
    expect(askedFor(app)).toEqual([
      { url: `${ONE}${FILES}logo`, as: "Bearer kept" },
      // The session is for what needs one, and a page of the site does not.
      { url: `${ONE}/brand/sign.jpg`, as: undefined },
    ]);
    // What is drawn is what the door brought, and no address the phone would
    // ask for past the door.
    await app.failImages("data:image/png*");
    await app.waitUntil(() => drawn(app) === 1);
  });

  test("of another host is not asked for: its words are shown", async () => {
    for (const src of ELSEWHERE) {
      const { app } = await withPictures(src, "partners.title.list");
      await app.waitFor("id:partners.form:root");
      expect([src, drawn(app), askedFor(app)]).toEqual([src, 0, []]);
      expect(app.texts()).toContain("Partners");
      expect(app.accessibility("id:partners.form:root")?.label).toBe("Partners");
    }
  });

  test("takes the session to a file of the server's by its id, and nowhere else", async () => {
    const { app } = await withPictures(`${ONE}${FILES}..%2faction`);
    await app.waitFor(`text:${en["picture.none"]}`);
    expect(askedFor(app).map((each) => each.as)).toEqual([undefined]);
  });

  test("that is no picture, or is not there, shows its words, or that there is one", async () => {
    for (const src of ["page", "drawing", "gone"]) {
      const { app } = await withPictures(src);
      await app.waitFor(`text:${en["picture.none"]}`);
      expect(drawn(app)).toBe(0);
    }
  });

  test("the server sent inside the screen is drawn without asking", async () => {
    const { app } = await withPictures("data:image/png;base64,iVBORw0KGgo=");
    await app.waitUntil(() => drawn(app) === 1);
    expect(askedFor(app)).toEqual([]);
  });
});

describe("a code to scan", () => {
  const PART = "id:partners.form:root";
  const code = (src: unknown, link?: string): Promise<{ app: App; server: FakeServer }> =>
    withParts([{ component: "QrCode", src: { "@path": "/src" }, link: { "@path": "/link" }, label: "partners.title.list" }], { src, link });

  test("the server drew is drawn, and nobody is asked", async () => {
    const { app } = await code(CODE);
    await app.waitUntil(() => drawn(app) === 1);
    expect(askedFor(app)).toEqual([]);
    // It is the drawing itself, and no address.
    await app.failImages("data:image/svg+xml*");
    await app.waitUntil(() => drawn(app) === 0);
  });

  test("of another host is not asked for, and one of this server comes by the door", async () => {
    for (const src of ELSEWHERE) {
      const { app } = await code(src);
      await app.waitFor(PART);
      expect([src, drawn(app), askedFor(app)]).toEqual([src, 0, []]);
    }
    const { app } = await code("logo");
    await app.waitUntil(() => drawn(app) === 1);
    expect(askedFor(app)).toEqual([{ url: `${ONE}${FILES}logo`, as: "Bearer kept" }]);
    await app.failImages("data:image/png*");
    await app.waitUntil(() => drawn(app) === 0);
  });

  test("whose drawing names something else is not drawn as it came", async () => {
    for (const inside of [
      '<image href="https://tracker.example.net/seen.png" width="9" height="9"/>',
      '<image xlink:href="https://tracker.example.net/seen.png" width="9" height="9"/>',
      '<rect width="9" height="9" fill="url(https://tracker.example.net/a.svg#b)"/>',
      '<rect width="9" height="9" style="fill:red"/>',
      "<style>@import 'https://tracker.example.net/a.css';</style>",
      "<foreignObject/>",
      "<script>1</script>",
    ]) {
      const { app } = await code(CODE.replace("</svg>", `${inside}</svg>`), "https://one.example.com/pay");
      await app.waitFor(PART);
      expect([inside, drawn(app), askedFor(app)]).toEqual([inside, 0, []]);
    }
    // Shapes alone, with something on them that no code of the server's has.
    for (const has of [
      'onload="go()"',
      "onclick='go()'",
      'filter="blur"',
      'fill="u\\72l(//tracker.example.net/a.svg#b)"',
      "fill=red",
      "hidden",
    ]) {
      const { app } = await code(CODE.replace("</svg>", `<rect width="9" height="9" ${has}/></svg>`));
      await app.waitFor(PART);
      expect([has, drawn(app), askedFor(app)]).toEqual([has, 0, []]);
    }
    // A size nobody can draw, wherever it is said. The largest code is 1480.
    for (const huge of [
      CODE.replace('width="232"', 'width="100000"'),
      CODE.replace('height="232"', 'height="1e9"'),
      CODE.replace('width="232" height="232" viewBox="0 0 232 232"', 'viewBox="0 0 100000 100000"'),
      CODE.replace('height="232"', 'height="9000%"'),
    ]) {
      const { app } = await code(huge);
      await app.waitFor(PART);
      expect([huge, drawn(app)]).toEqual([huge, 0]);
    }
    const { app: largest } = await code(CODE.replaceAll("232", "1480"));
    await largest.waitUntil(() => drawn(largest) === 1);
    const outside = CODE.replace("<svg", '<!DOCTYPE svg [<!ENTITY a SYSTEM "https://tracker.example.net/a">]><svg');
    const { app } = await code(outside);
    expect([drawn(app), askedFor(app)]).toEqual([0, []]);
  });
});

/** Every part the renderer draws, and what it does with an address or a
 *  picture. One that is not here has not been looked at: see what it hands to
 *  the phone, take it through the app's door if it is an address, and add it. */
const LOOKED_AT: Readonly<Record<string, string>> = {
  Arrange: "none",
  Button: "none: its icon is a drawing of the renderer's own",
  Calendar: "none",
  Card: "none",
  Chart: "none: it draws itself",
  ChequeLeaf: "none",
  Columns: "none",
  Confirm: "none",
  Conversation: "none",
  Detail: "none: a file's id is shown as text",
  Field: "a flag's links, drawn as text, for the app gives the renderer nothing to open one with; no file picker and no camera either",
  Form: "an answer's address, shown as text",
  Image: "a picture, drawn by the app (Picture.tsx) through its door",
  Metric: "none: its icon is a drawing of the renderer's own",
  Preview: "a page the app would bring; the app gives it none, so it lists what was typed",
  QrCode: "a picture, given to the renderer by the app (Code.tsx) through its door; its link is drawn as a code, never opened",
  Refusal: "none",
  Steps: "none",
  Table: "none",
  Text: "none",
  Toast: "none",
  Wizard: "none",
};

describe("no part of a screen", () => {
  test("is one nobody has looked at for addresses", () => {
    const seen = Object.keys(LOOKED_AT).sort();
    expect([...XLARGE_DRAWN_COMPONENTS].sort()).toEqual(seen);
    expect(Object.keys(catalog.components).sort()).toEqual(seen);
  });

  test("asks another host for anything, whichever of its properties names one", async () => {
    const at = "https://tracker.example.net/seen.png";
    const bound = { "@path": "/at" };
    /** An address in every shape the catalog lets a property have. */
    const shapes = (property: Record<string, unknown>): readonly unknown[] => {
      if (property["enum"] !== undefined || property["const"] !== undefined) return [];
      const ref = String(property["$ref"] ?? "");
      if (ref.endsWith("/DataBinding")) return [bound];
      if (ref !== "") return [at, bound];
      if (property["type"] === "string") return [at];
      if (property["type"] === "array") return [[at], [{ field: "name", src: at, href: at }]];
      return property["type"] === "object" ? [{ src: at, href: at, url: at }] : [];
    };
    const parts: Record<string, unknown>[] = [];
    for (const [component, { properties }] of Object.entries(catalog.components)) {
      const known = properties as Record<string, Record<string, unknown>>;
      const about = {
        ...("record" in known && { record: { "@path": "/record" } }),
        ...("rows" in known && { rows: { "@path": "/rows" } }),
      };
      for (const [name, property] of Object.entries(known)) {
        if (["children", "when", "unless"].includes(name)) continue;
        for (const value of shapes(property)) {
          parts.push({ component, ...about, [name]: value, id: `p${parts.length}` });
        }
      }
    }
    expect(parts.length).toBeGreaterThan(150);
    const broken: string[] = [];
    // Each kind on a page of its own: a part that cannot be drawn so spoils no other's.
    for (const kind of Object.keys(catalog.components)) {
      const mine = parts.filter((part) => part["component"] === kind);
      const drawnAll = await withParts(
        [{ component: "Card", children: mine.map((part) => part["id"]) }, ...mine],
        { at, record: { id: "1", name: at }, rows: [{ id: "1", name: at, src: at }] },
      ).catch((error: unknown) => void broken.push(`${kind}: ${String(error).slice(0, 200)}`));
      if (drawnAll === undefined) continue;
      const { app } = drawnAll;
      expect([kind, drawn(app)]).toEqual([kind, 0]);
      expect([kind, app.requests().filter((request) => !request.url.startsWith(`${ONE}/`))]).toEqual([kind, []]);
      expect([kind, app.openedUrls()]).toEqual([kind, []]);
    }
    expect(broken).toEqual([]);
  }, 120_000);
});
