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

// Both picker walks read the same catalogue. Import it once, through the
// product form, before either walk starts. The ZZ codes keep these rows after
// the products other walks look for on their first page.
async function moreProductsThanOnePage(page: Page): Promise<string> {
  const token = await signIn(page);
  const stamp = unique();
  const last = `ZZZ-LAST-${stamp}`;
  const rows: string[] = [];
  for (let n = 0; n < LARGEST_PAGE; n += 1) {
    rows.push(`ZZA-${stamp}-${String(n).padStart(4, "0")},Bulk product ${n},KG`);
  }
  rows.push(`${last},The one at the end,KG`);

  const call = async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
  // A job loads its rows serially. Split the catalogue into four independent
  // files, keeping the number of requests in flight small even on a cold run.
  const size = Math.ceil(rows.length / 4);
  const load = async (batch: string[]) => {
    const job = await call("imports.start", {
      action: "products.create",
      rows: ["sku,name,unit", ...batch].join("\n"),
    });
    expect(job).toMatchObject({ waiting: batch.length, failed: 0 });
    const loaded = await call("imports.commit", { id: job.id, limit: batch.length });
    expect(loaded).toMatchObject({ done: batch.length, waiting: 0, failed: 0, unknown: 0 });
  };
  await Promise.all(Array.from({ length: 4 }, (_, i) => load(rows.slice(i * size, (i + 1) * size))));
  return last;
}

// Importing a full catalogue has its own setup budget. The walks still have
// the same time to open the picker, page through it and choose a product.
const pickerTest = test.extend<{}, { last: string }>({
  last: [async ({ browser }, use, worker) => {
    const page = await browser.newPage({ baseURL: worker.project.use.baseURL, locale: worker.project.use.locale });
    const last = await moreProductsThanOnePage(page).finally(() => page.close());
    await use(last);
  }, { scope: "worker", timeout: 300_000 }],
});

pickerTest("a picker says where its list stopped, and the rest of it can be reached", async ({ page, last }) => {
  // The server fills a picker with the largest page there is and says where it
  // stopped. Nothing drew that: the dropdown ended at two hundred rows and
  // looked whole, so in a workspace with twenty thousand products a clerk
  // opening this screen could not choose the two-hundred-and-first — not by
  // scrolling, not by typing, not ever.
  await signIn(page);
  const text = await labels(page);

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

pickerTest("a picker can be typed into, and finds what is past its first page", async ({ page, last }) => {
  // Pressing "more" a hundred times is a way to the two-hundred-and-first row,
  // not a way anybody would use. The box beside the picker asks the list's own
  // action for what was typed, so the row is found wherever it sits.
  await signIn(page);
  const text = await labels(page);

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
