import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// Being told no, in a sentence somebody can act on.
//
// The warehouse is where this product refuses people most often, so it is where
// a refusal has to be worth reading. "There is not that much here" is a
// sentence that starts a search; "STOCK holds 3, and this asks for 5" ends one.
//
// The numbers come out of the refusal's own parameters, which the database put
// there — `stock.would_go_negative` carries `place`, `available` and `asked`
// (ADR 0014, and the guard in `src/modules/stock/schema.surql`). The client
// never computes them and this test never writes them: it reads the dictionary,
// substitutes what the server sent, and looks for that.

/** Run one action the way a screen does, with the session the browser holds. */
async function act(page: import("@playwright/test").Page, token: string, action: string, context: unknown) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  return { status: answer.status(), body: await answer.json() };
}

/** A product with stock in it, made through the API: what is under test is the
 *  screen that gives it out, not the screens that put it there. */
async function aWarehouseWith(page: import("@playwright/test").Page, token: string, held: string) {
  const sku = `ACID-${unique()}`;
  expect((await act(page, token, "products.create", { sku, name: "Sulphuric acid", unit: "KG" })).status).toBe(200);
  for (const [code, kind] of [["STOCK", "internal"], ["SUPPLIER", "supplier"], ["LINE", "production"]]) {
    // Already there on a second run in the same workspace, which is not a
    // failure: the places are the workspace's, not this test's.
    await act(page, token, "stock.add_location", { code, name: code, kind });
  }
  const received = await act(page, token, "stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: held });
  expect(received.status, JSON.stringify(received.body)).toBe(200);
  return sku;
}

test("giving out more than there is, is refused and says how much is there", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const sku = await aWarehouseWith(page, token, "3");

  await openEntry(page, text("stock.nav.issue"));
  // A form draws its fields, not a heading of its own — the same shape as
  // `products.form`. Waiting for the first field is what makes the rest of this
  // deterministic.
  const product = page.getByLabel(text("stock.field.product"));
  await expect(product).toBeVisible();

  await product.selectOption({ label: sku });
  await page.getByLabel(text("stock.field.from")).selectOption({ value: "STOCK" });
  await page.getByLabel(text("stock.field.to")).selectOption({ value: "LINE" });
  const qty = page.getByLabel(text("stock.field.qty"));
  await qty.fill("5");
  await page.getByRole("button", { name: text("stock.action.issue") }).click();

  // The rendered sentence, built from the dictionary and the refusal's own
  // parameters. Never a literal: a test that spelled the sentence out would be
  // a second copy of the dictionary, and the two would drift.
  const sentence = text("stock.would_go_negative");
  const expected = sentence
    .replace("{place}", "STOCK")
    .replace("{available}", "3")
    .replace("{asked}", "5");
  // The substitution has to have done something. Without this, a dictionary
  // entry that said only "there is not that much here" would be looked for
  // verbatim, found, and the test would pass while the sentence carried none of
  // the numbers it exists to carry — which is what happened when this was
  // checked by putting the old wording back.
  expect(expected, `the sentence has no holes for the numbers: ${sentence}`).not.toBe(sentence);
  await expect(page.getByText(expected)).toBeVisible();

  // And it lands on the box that broke it, not at the top of the screen.
  await expect(qty).toHaveAttribute("aria-invalid", "true");
});

test("nothing moved: the shelf holds the same after the refusal", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const sku = await aWarehouseWith(page, token, "3");

  await openEntry(page, text("stock.nav.issue"));
  await page.getByLabel(text("stock.field.product")).selectOption({ label: sku });
  await page.getByLabel(text("stock.field.from")).selectOption({ value: "STOCK" });
  await page.getByLabel(text("stock.field.to")).selectOption({ value: "LINE" });
  await page.getByLabel(text("stock.field.qty")).fill("5");
  await page.getByRole("button", { name: text("stock.action.issue") }).click();
  await expect(page.getByLabel(text("stock.field.qty"))).toHaveAttribute("aria-invalid", "true");

  const onHand = await act(page, token, "stock.on_hand", { sku });
  const here = (onHand.body as { rows: { sku: string; location: string; qty: string }[] }).rows
    .filter((row) => row.sku === sku && row.location === "STOCK");
  expect(here, JSON.stringify(onHand.body)).toHaveLength(1);
  expect(String(here[0]?.qty)).toBe("3");
});

test("the same refusal reads correctly in the other language", async ({ page }) => {
  const token = await signIn(page);
  const sku = await aWarehouseWith(page, token, "3");

  // Both dictionaries, from the server. The refusal is one code and two
  // sentences, and a client that had the sentence would have only one.
  const dictionaryOf = async (language: string) => {
    const answer = await page.request.get(`/api/v1/i18n/${language}`);
    return (await answer.json()) as Record<string, string>;
  };
  const english = await dictionaryOf("en");
  const turkish = await dictionaryOf("tr");
  for (const dictionary of [english, turkish]) {
    const sentence = dictionary["stock.would_go_negative"];
    expect(sentence, "a refusal with no words in one of the languages").toBeTruthy();
    for (const hole of ["{place}", "{available}", "{asked}"]) {
      expect(sentence, `${hole} is missing, so the sentence cannot carry the numbers`).toContain(hole);
    }
  }
  expect(english["stock.would_go_negative"]).not.toBe(turkish["stock.would_go_negative"]);

  // And the refusal really carries them, through the door the screen uses.
  const refused = await act(page, token, "stock.issue", { sku, from: "STOCK", to: "LINE", qty: "5" });
  expect(refused.status).toBe(400);
  expect(refused.body).toMatchObject({
    code: "stock.would_go_negative",
    field: "qty",
    params: { place: "STOCK", available: "3", asked: "5" },
  });
});

test("the batch list shows the batches", async ({ page }) => {
  // It did not, from the day it was written: its table read its rows from a
  // place the server never filled, and an empty list looks like an empty
  // warehouse. The catalog now refuses that binding; this watches it drawn.
  const token = await signIn(page);
  const text = await labels(page);
  const sku = await aWarehouseWith(page, token, "1");
  const code = `LOT-${unique()}`;
  const made = await act(page, token, "stock.find_or_create_lot", { sku, code });
  expect(made.status, JSON.stringify(made.body)).toBe(200);

  await openEntry(page, text("stock.nav.stock"));
  await expect(page.getByRole("heading", { name: text("stock.title.list") })).toBeVisible();
  await expect(page.getByRole("cell", { name: code })).toBeVisible();
});

test("a receipt and an issue each leave the completed form", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const sku = `WIRE-${unique()}`;
  await openEntry(page, text("products.nav.products"));
  await page.getByRole("button", { name: text("products.action.create") }).click();
  await page.getByLabel(text("products.field.sku")).fill(sku);
  await page.getByLabel(text("products.field.name")).fill(sku);
  await page.getByLabel(text("products.field.unit")).selectOption({ label: "KG" });
  await page.getByRole("button", { name: text("action.save") }).click();
  await expect(page.getByRole("heading", { name: text("products.title.list") })).toBeVisible();

  for (const [move, from, to, qty] of [
    ["receive", "SUPPLIER", "STOCK", "2,5"],
    ["issue", "STOCK", "PRODUCTION", "1,5"],
  ] as const) {
    await openEntry(page, text(`stock.nav.${move}`));
    await page.getByLabel(text("stock.field.product")).selectOption({ label: sku });
    await page.getByLabel(text("stock.field.from")).selectOption({ value: from });
    await page.getByLabel(text("stock.field.to")).selectOption({ value: to });
    const quantity = page.getByLabel(text("stock.field.qty"));
    await expect(quantity).toHaveAttribute("placeholder", "2,5");
    await quantity.fill(qty);
    if (move === "receive") await page.getByLabel(text("stock.field.value")).fill("62,50");
    await page.getByRole("button", { name: text(`stock.action.${move}`), exact: true }).click();
    await expect(page.getByRole("heading", { name: text("stock.title.on_hand"), exact: true })).toBeVisible();
  }
});

for (const width of [1280, 390]) {
  test(`places show the local name beside the printed code (${width})`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await signIn(page);
    const text = await labels(page);
    await openEntry(page, text("stock.nav.receive"));
    const option = page.getByLabel(text("stock.field.from")).locator('option[value="SUPPLIER"]');
    await expect(option).toContainText("SUPPLIER");
    await expect(option).toContainText(text("stock.location_kind.supplier"));
    await openEntry(page, text("stock.nav.places"));
    await expect(page.getByRole("row").filter({ hasText: "SUPPLIER" })).toContainText(text("stock.location_kind.supplier"));
  });

  test(`unbatched moves open only the moved product on hand (${width})`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    const token = await signIn(page);
    const text = await labels(page);
    const other = await aWarehouseWith(page, token, "4");
    const sku = await aWarehouseWith(page, token, "3");
    for (const [action, from, to] of [["receive", "SUPPLIER", "STOCK"], ["issue", "STOCK", "PRODUCTION"]] as const) {
      await openEntry(page, text(`stock.nav.${action}`));
      await page.getByLabel(text("stock.field.product")).selectOption(sku);
      await page.getByLabel(text("stock.field.from")).selectOption(from);
      await page.getByLabel(text("stock.field.to")).selectOption(to);
      await page.getByLabel(text("stock.field.qty")).fill("1");
      await page.getByRole("button", { name: text(`stock.action.${action}`), exact: true }).click();
      await expect(page.getByRole("heading", { name: text("stock.title.on_hand"), exact: true })).toBeVisible();
      await expect(page.getByText(sku, { exact: true }).first()).toBeVisible();
      await expect(page.getByText(other, { exact: true })).toHaveCount(0);
    }
  });
}

test("the ledger decides where receipts, issues and transfers lead", async ({ page }) => {
  const token = await signIn(page);
  const shelf = `STORE-${unique()}`;
  const added = await act(page, token, "stock.add_location", { code: shelf, name: "Store room", kind: "internal" });
  expect(added.status, JSON.stringify(added.body)).toBe(200);
  for (const lot of [undefined, `LOT-${unique()}`]) {
    const sku = `WIRE-${unique()}`;
    const product = await act(page, token, "products.create", { sku, name: "Wire", unit: "KG" });
    expect(product.status, JSON.stringify(product.body)).toBe(200);
    if (lot) {
      const made = await act(page, token, "stock.find_or_create_lot", { sku, code: lot });
      expect(made.status, JSON.stringify(made.body)).toBe(200);
    }
    for (const [move, from, to] of [
      ["receive", "SUPPLIER", "STOCK"],
      ["transfer", "STOCK", shelf],
      ["issue", shelf, "PRODUCTION"],
    ]) {
      const result = await act(page, token, `stock.${move}`, { sku, lot, from, to, qty: "1" });
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      const next = lot ? { screen: "screen:stock.list" } : { screen: "screen:stock.on_hand", about: { sku } };
      expect(result.body[0]).toMatchObject({ sku, next });
    }
  }
});
