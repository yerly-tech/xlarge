import { expect, test } from "nsh/test";
import de from "../client/i18n/de.json";
import en from "../client/i18n/en.json";
import tr from "../client/i18n/tr.json";
import { FakeServer, screen } from "./fake";
import { place, xl } from "./steps";

const ONE = "https://one.example.com";
const HOME = "screen:partners.list";

async function page(parts: Record<string, unknown>[], locale = "en-US") {
  const server = new FakeServer(ONE, { key: "one" });
  server.sessions.add("kept");
  server.screens.set(HOME, screen(HOME, parts, { hidden: true }));
  const app = await xl([server], {
    locale,
    storage: { place: place(ONE, "one"), [`session ${ONE} one`]: "kept" },
  });
  await app.waitFor(`id:scroll:${HOME}`);
  return app;
}

for (const [locale, words] of [["tr-TR", tr], ["en-US", en], ["de-DE", de]] as const) {
  test(`a line in place of each missing part in ${locale}, only where it would show`, async () => {
    const app = await page([
      { component: "Card", children: ["before", "first", "between", "second", "off", "hidden", "parent", "after"] },
      { id: "before", component: "Text", text: "Before" },
      { id: "first", component: "NewTable" },
      { id: "between", component: "Text", text: "Between" },
      { id: "second", component: "NewTable" },
      { id: "off", component: "NewTable", when: { "@path": "/enabled" } },
      { id: "hidden", component: "NewTable", unless: { "@path": "/hidden" } },
      { id: "parent", component: "Card", children: ["inside"], unless: { "@path": "/hidden" } },
      { id: "inside", component: "NewTable" },
      { id: "unused", component: "NewTable" },
      { id: "after", component: "Text", text: "After" },
    ], locale);
    const missing = words["part.missing"];
    const texts = app.texts();
    expect(texts.slice(texts.indexOf("Before"))).toEqual(["Before", missing, "Between", missing, "After"]);
    expect(app.shows("id:notice")).toBe(false);
  });
}

test("an unsupported root still explains what happened", async () => {
  const app = await page([{ component: "NewTable" }]);
  expect(app.texts()).toContain(en["part.missing"]);
});

test("two children the server never sent have a line each", async () => {
  const app = await page([{ component: "Card", children: ["absent", "another"] }]);
  expect(app.texts().filter((text) => text === en["part.missing"]).length).toBe(2);
});

test("a part from a different catalog leaves its neighbours alone", async () => {
  const app = await page([
    { component: "Card", children: ["new", "old"] },
    { id: "new", component: "Table", "@catalogId": "tech.yerly.xlarge/v2" },
    { id: "old", component: "Text", text: "After" },
  ]);
  expect(app.texts().slice(-2)).toEqual([en["part.missing"], "After"]);
});
