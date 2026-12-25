/** Pictures: from the server the person joined, through the app's own door. */

import { describe, expect, test, type App } from "nsh/test";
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

async function withPictures(src: unknown, label?: string): Promise<{ app: App; server: FakeServer }> {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  server.files.set(`${FILES}logo`, { headers: { "content-type": "image/png" }, body: "a picture" });
  server.files.set("/brand/sign.jpg", { headers: { "content-type": "image/jpeg" }, body: "a sign" });
  server.files.set(`${FILES}page`, { headers: { "content-type": "text/html" }, body: "<html></html>" });
  server.files.set(`${FILES}drawing`, { headers: { "content-type": "image/svg+xml" }, body: "<svg/>" });
  server.screens.set(
    PAGE,
    screen(PAGE, [{ component: "Image", src: { "@path": "/src" }, ...(label && { label }) }], { src }),
  );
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
    for (const src of [
      "https://tracker.example.net/seen.png",
      "//tracker.example.net/seen.png",
      "http://one.example.com/logo.png",
      "https://one.example.com:8443/logo.png",
      "https://one.example.com@tracker.example.net/logo.png",
      "https://me:secret@one.example.com/logo.png",
      "file:///etc/hosts",
      "asset:/icon.png",
      "data:text/html,hello",
    ]) {
      const { app } = await withPictures(src, "partners.title.list");
      await app.waitFor("id:partners.form:root");
      expect([src, drawn(app), askedFor(app)]).toEqual([src, 0, []]);
      expect(app.texts()).toContain("Partners");
      expect(app.accessibility("id:partners.form:root")?.label).toBe("Partners");
    }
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
