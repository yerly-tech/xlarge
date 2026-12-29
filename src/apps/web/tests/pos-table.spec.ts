import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";

// A table's order, sent to the kitchen, then split onto a second bill.

test.describe.configure({ mode: "serial" });

async function caller(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
}

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

test("a table's order goes to the kitchen and the bill splits", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const stamp = unique();
  const first = `T1-${stamp}`.slice(0, 20);
  const second = `T2-${stamp}`.slice(0, 20);
  const till = `Till ${stamp}`;
  const table = `Table ${stamp}`;
  for (const sku of [first, second]) {
    const product = await call("products.create", { sku, name: `Dish ${sku}`, unit: "PCS" });
    await call("sales.set_price", { id: `product:${product.id}`, price: "100", vat: "KDV20" });
    await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
  }
  const made = await call("pos.add_till", { name: till, shelf: "STOCK", discountLimit: "100" });
  await call("pos.open_session", { till: made.id, openingCash: "0" });

  await menu(page, text("pos.nav.floor"));
  await page.getByRole("button", { name: text("pos.action.add_table"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByRole("combobox", { name: text("pos.field.floor") }).selectOption({ label: "Ground floor" });
  await adding.getByRole("combobox", { name: text("pos.field.till") }).selectOption({ label: till });
  await adding.getByLabel(text("pos.field.table"), { exact: true }).fill(table);
  await adding.getByRole("button", { name: text("pos.action.add_table"), exact: true }).click();
  await page.getByRole("row").filter({ hasText: table }).click();
  await expect(page.getByRole("heading", { level: 1, name: new RegExp(till) })).toBeVisible();

  for (const sku of [first, second]) {
    await page.getByLabel(text("pos.field.product"), { exact: true }).fill(sku);
    await page.getByLabel(text("pos.field.qty"), { exact: true }).fill("1");
    await page.getByRole("button", { name: text("pos.action.add_line"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: `Dish ${sku}` })).toBeVisible();
  }
  await page.getByRole("button", { name: text("pos.action.send_to_kitchen"), exact: true }).click();

  await menu(page, text("pos.nav.kitchen"));
  await expect(page.getByRole("row").filter({ hasText: `Dish ${first}` })).toBeVisible();
  await expect(page.getByRole("row").filter({ hasText: `Dish ${second}` })).toBeVisible();

  await menu(page, text("pos.nav.floor"));
  // The kitchen ticket also names the table while the floor is loading.
  await expect(page.getByRole("heading", { level: 1, name: text("pos.title.floor"), exact: true })).toBeVisible();
  await page.getByRole("row").filter({ hasText: table }).click();
  await page.getByRole("button", { name: text("pos.action.split_bill"), exact: true }).click();
  const splitting = page.getByRole("dialog");
  await splitting.getByLabel(text("pos.field.positions"), { exact: true }).fill("1");
  await splitting.getByRole("button", { name: text("pos.action.split_bill"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: `Dish ${second}` })).toBeVisible();
  await expect(page.getByRole("row").filter({ hasText: `Dish ${first}` })).toHaveCount(0);
});
