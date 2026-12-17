import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// The record picker, drawn.
//
// A `Field` with `input = "record"` names the action that lists what may be
// chosen and the field a person reads of each row. The server runs that action
// before the screen goes out and puts the rows where the owning module's own
// list would put them, so the dropdown is filled when somebody opens it rather
// than after — a picker filled afterwards is a picker that is empty at the
// moment it is used.
//
// This is what rule 9 asks for: a component enters the catalog with a renderer
// that draws it and a test that watches it being drawn. `record` was held out
// of the catalog until this screen existed.
//
// The expected text is never written here. A test that hardcodes a label is a
// second copy of the dictionary, and the two drift.

test("a product is added with a unit chosen from the module that owns units", { tag: "@path" }, async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await openEntry(page, text("products.nav.products"));
  await expect(page.getByRole("heading", { name: text("products.title.list") })).toBeVisible();
  await page.getByRole("button", { name: text("products.action.create") }).click();

  const unit = page.getByLabel(text("products.field.unit"));
  await expect(unit).toBeVisible();

  // The options came from `uom.list`, which belongs to another module. Nine
  // units are seeded when a workspace is granted uom, and KG is one of them.
  const options = await unit.locator("option").allTextContents();
  expect(options.length, `the picker offered ${options.join(", ")}`).toBeGreaterThan(1);
  expect(options).toContain("KG");

  const sku = `SKU-${unique()}`;
  await page.getByLabel(text("products.field.sku")).fill(sku);
  await page.getByLabel(text("products.field.name")).fill("Caustic soda");
  await unit.selectOption({ label: "KG" });
  await page.getByRole("button", { name: text("action.save") }).click();

  // Back on the list, with the new row, and the unit it was counted in.
  // The list is searched, the way a person would: other walks leave products,
  // and the new SKU is not on the first page.
  await expect(page.getByRole("heading", { name: text("products.title.list") })).toBeVisible();
  await page.getByRole("searchbox", { name: text("list.search") }).fill(sku);
  await expect(page.getByRole("cell", { name: sku })).toBeVisible();

  const token = await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"));
  const listed = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "products.list", context: { query: sku } },
  });
  const rows = ((await listed.json()) as { rows: { sku: string; unit: string }[] }).rows;
  expect(rows.find((row) => row.sku === sku)?.unit).toBe("KG");
});

test("a rule the schema keeps is shown on the field that broke it", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await openEntry(page, text("products.nav.products"));
  await page.getByRole("button", { name: text("products.action.create") }).click();

  // Twelve digits or nothing. The placeholder says so before the refusal does,
  // and the refusal lands on the field that broke the rule.
  const customs = page.getByLabel(text("products.field.customs_code"));
  await expect(customs).toHaveAttribute("placeholder", "123456789012");

  await page.getByLabel(text("products.field.sku")).fill(`SKU-${unique()}`);
  await page.getByLabel(text("products.field.name")).fill("Caustic soda");
  await page.getByLabel(text("products.field.unit")).selectOption({ label: "KG" });
  await customs.fill("1234");
  await page.getByRole("button", { name: text("action.save") }).click();

  await expect(customs).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText(text("db.invalid_value"))).toBeVisible();
});

/** The largest page the server will send anybody, `page::MAX_LIMIT`. */
const LARGEST_PAGE = 200;

/**
 * More products than fit in one page, and one that sorts after every other
 * product any test makes, so it can only be reached by asking for what comes
 * after the first page.
 *
 * Seeded through the same action a person's button calls, like the other bulk
 * seeding in this suite. The names begin at `ZZ` for the sake of the tests that
 * share this workspace: a list is ordered by its code, so rows seeded here sit
 * after everything they look for rather than pushing it off its first page.
 */
async function moreProductsThanOnePage(page: Page, token: string): Promise<string> {
  const stamp = unique();
  const last = `ZZZ-LAST-${stamp}`;
  const create = (sku: string, name: string) =>
    page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: "products.create", context: { sku, name, unit: "KG" } },
    });
  const rows: [string, string][] = [];
  for (let n = 0; n < LARGEST_PAGE; n += 1) {
    rows.push([`ZZA-${stamp}-${String(n).padStart(4, "0")}`, `Bulk product ${n}`]);
  }
  rows.push([last, "The one at the end"]);
  // A few at a time. Two hundred opens at once fill the accept queue and the
  // proxy reports 502, which is not a short page.
  const refused = [];
  for (let start = 0; start < rows.length; start += 8) {
    const answers = await Promise.all(
      rows.slice(start, start + 8).map(([sku, name]) => create(sku, name)),
    );
    refused.push(...answers.filter((answer) => !answer.ok()));
  }
  // Every answer is looked at: a refused create shows up later as a picker that
  // is one row short, which reads like a paging bug and is not one.
  const first = refused[0];
  if (first) {
    throw new Error(
      `seeding ${rows.length} products: ${refused.length} refused, the first with ${first.status()} ${await first.text()}`,
    );
  }
  return last;
}

test("a picker says where its list stopped, and the rest of it can be reached", async ({ page }) => {
  // The server fills a picker with the largest page there is and says where it
  // stopped. Nothing drew that: the dropdown ended at two hundred rows and
  // looked whole, so in a workspace with twenty thousand products a clerk
  // opening this screen could not choose the two-hundred-and-first — not by
  // scrolling, not by typing, not ever.
  const token = await signIn(page);
  const text = await labels(page);
  const last = await moreProductsThanOnePage(page, token);

  await openEntry(page, text("stock.nav.issue"));
  const product = page.getByLabel(text("stock.field.product"));
  await expect(product).toBeVisible();

  // What arrived: one page, and the empty first option the picker starts on.
  const options = product.locator("option");
  await expect(options).toHaveCount(LARGEST_PAGE + 1);
  await expect(product.locator("option", { hasText: last })).toHaveCount(0);

  // The way to the rest, on the picker that stopped short rather than at the
  // bottom of the screen. The two pickers over places are complete, so they
  // have none.
  // The words name the dropdown. "More" sits in the same field, not inside
  // the label: a mark beside the words must not become the named control.
  const picker = product.locator("xpath=ancestor::div[contains(@class,'gap-1.5')][1]");
  const more = picker.getByRole("button", { name: text("list.more"), exact: true });
  await expect(more).toBeVisible();
  await expect(page.getByRole("button", { name: text("list.more"), exact: true })).toHaveCount(1);

  // Pressed until there is nothing left to ask for, which is when it goes.
  while (await more.isVisible()) {
    const before = await options.count();
    await more.click();
    await expect(options).not.toHaveCount(before);
  }

  // And the row that was out of reach is chosen, by the name a person reads.
  await product.selectOption({ label: last });
  await expect(product).toHaveValue(last);
});

test("a picker can be typed into, and finds what is past its first page", async ({ page }) => {
  // Pressing "more" a hundred times is a way to the two-hundred-and-first row,
  // not a way anybody would use. The box beside the picker asks the list's own
  // action for what was typed, so the row is found wherever it sits.
  const token = await signIn(page);
  const text = await labels(page);
  const last = await moreProductsThanOnePage(page, token);

  await openEntry(page, text("stock.nav.issue"));
  const product = page.getByLabel(text("stock.field.product"));
  const options = product.locator("option");
  await expect(options).toHaveCount(LARGEST_PAGE + 1);

  // A piece of it, in the wrong case: the list folds both sides.
  // The words name the dropdown. The search box sits in the same field.
  const picker = product.locator("xpath=ancestor::div[contains(@class,'gap-1.5')][1]");
  const search = picker.getByRole("searchbox", { name: text("picker.search") });
  await search.fill(last.slice(4).toLowerCase());
  await expect(options).toHaveCount(2);
  await product.selectOption({ label: last });
  await expect(product).toHaveValue(last);

  // Emptied, the box gives back the list the screen came with, and the row
  // that was chosen stays chosen — it is not on that first page, and a
  // dropdown that dropped it would say "—" while the form still sent it.
  await search.fill("");
  await expect(options).toHaveCount(LARGEST_PAGE + 2);
  await expect(product).toHaveValue(last);
});
