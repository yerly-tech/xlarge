/** Run by run.mjs, against a real server: connecting, signing in, the list,
 *  its search and its pages, and one record. */

import { describe, expect, open, test, type App } from "nsh/test";

const origin = process.env["XL_PHONE_ORIGIN"] ?? "";
const tls = process.env["XL_PHONE_TLS"] ?? "";
const customers = Number(process.env["XL_PHONE_CUSTOMERS"] ?? "0");
const PASSWORD = "a-development-password-for-tests";

const start = (params: Record<string, string>): Promise<App> =>
  open("./App.tsx", { network: "live", locale: "en-US", host: { params } });

/** The rows drawn; one drawn twice is a page asked for twice. */
const rows = (app: App): number => {
  const found = new Set<string>();
  let twice = 0;
  const visit = (nodes: ReturnType<App["layoutTree"]>): void => {
    for (const node of nodes) {
      if (node.testID?.startsWith("partners.list:table:row:") === true) {
        if (found.has(node.testID)) twice += 1;
        found.add(node.testID);
      }
      visit(node.children);
    }
  };
  visit(app.layoutTree());
  expect(twice).toBe(0);
  return found.size;
};

describe("against a real server", () => {
  test("the key is told right from wrong, and a server without a good certificate", async () => {
    for (const [at, key, says] of [
      [origin, "dev", `text:found ${origin}`],
      [origin, "nobody", "text:refused key"],
      [tls, "dev", "text:refused certificate"],
      ["http://127.0.0.1:1", "dev", "text:refused off"],
    ] as const) {
      const app = await start({ origin: at, key, only: "check" });
      await app.waitFor(says, { timeout: 20_000 });
    }
  });

  test("a wrong password is refused in words and what was typed stays", async () => {
    const app = await start({ origin, key: "dev" });
    await app.waitFor("label:E-mail", { timeout: 20_000 });
    await app.type("label:E-mail", "dev@localhost");
    await app.type("label:Password", "not it");
    await app.press("id:auth.sign-in:root:submit");
    await app.waitFor("text:That e-mail and password do not go together.", { timeout: 20_000 });
    expect(app.value("label:E-mail")).toBe("dev@localhost");
    expect(app.storage()).toEqual({});
  });

  test("the list, every page of it, its search and a record", async () => {
    const app = await start({ origin, key: "dev" });
    await app.waitFor("label:E-mail", { timeout: 20_000 });
    await app.type("label:E-mail", "dev@localhost");
    await app.type("label:Password", PASSWORD);
    const pressed = Date.now();
    await app.press("id:auth.sign-in:root:submit");
    await app.waitFor("id:partners.list:table", { timeout: 60_000 });
    console.log(`signed in to the list drawn: ${Date.now() - pressed} ms`);

    const paging = Date.now();
    let pages = 1;
    while (app.shows("id:more")) {
      const had = rows(app);
      await app.press("id:more");
      await app.waitUntil(() => rows(app) > had, { timeout: 60_000 });
      pages += 1;
    }
    console.log(`${rows(app)} rows in ${pages} pages: ${Date.now() - paging} ms`);
    // The workspace has a partner of its own beside the ones made here.
    expect(rows(app)).toBe(customers + 1);
    expect(pages).toBe(Math.ceil((customers + 1) / 200));

    await app.type("id:partners.list:table:search", "Cobalt");
    await app.submit("id:partners.list:table:search");
    await app.waitUntil(() => rows(app) === 1, { timeout: 60_000 });
    await app.press("label:Cobalt Harbor Supply");
    await app.waitFor("text:finance@cobaltharbor.example", { timeout: 60_000 });
    expect(app.shows("text:Unable to render")).toBe(false);
    // Every page of a long list takes longer than a test's 30 s.
  }, 540_000);
});
