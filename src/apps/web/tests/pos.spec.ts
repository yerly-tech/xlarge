import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unfold, unique } from "./session";

// The counter sale (spec 088), walked at a phone's width and a laptop's and
// photographed: a sale started at a till, a product added by its code, paid
// in cash, completed and numbered, with the day's takings shown. A shelf that
// cannot cover a sale, the books and a reversal are `pos/tests/rules.rs` and
// `just rehearse pos`.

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
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a sale is rung up at a till and paid in cash (${name})`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const sku = `PS-${unique()}`.slice(0, 20);
    const till = `Till ${unique()}`;
    const product = await call("products.create", { sku, name: `Paper ${sku}`, unit: "PCS" });
    await call("sales.set_price", { id: `product:${product.id}`, price: "100", vat: "KDV20" });
    await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
    const made = await call("pos.add_till", { name: till, shelf: "STOCK" });
    // A sale is rung up in the till's open session (spec 178).
    await call("pos.open_session", { till: made.id, openingCash: "0" });

    await menu(page, text("pos.nav.sales"));
    await expect(page.getByRole("heading", { level: 1, name: text("pos.title.sales"), exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("pos.action.open_sale"), exact: true }));
    await page.getByRole("combobox", { name: text("pos.field.till") }).selectOption({ label: till });
    await press(page.getByRole("button", { name: text("pos.action.open_sale"), exact: true }));

    // Its own screen: a product by its code, then the payment.
    // Headed by its till's name (spec 090 found the heading read nothing).
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(till) })).toBeVisible();
    await page.getByLabel(text("pos.field.product"), { exact: true }).fill(sku);
    await page.getByLabel(text("pos.field.qty"), { exact: true }).fill("2");
    await press(page.getByRole("button", { name: text("pos.action.add_line"), exact: true }));
    await expect(page.getByRole("row").filter({ hasText: `Paper ${sku}` })).toBeVisible();
    // The till reads its scale through the local device bridge (spec 192, H).
    await expect(await unfold(page.getByRole("button", { name: text("pos.action.scale"), exact: true }))).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await press(page.getByRole("button", { name: text("pos.action.tip"), exact: true }));
    const tipping = page.getByRole("dialog");
    const tip = tipping.getByLabel(text("pos.field.tip"), { exact: true });
    await tip.fill("1,500");
    await tipping.getByRole("button", { name: text("pos.action.tip"), exact: true }).click();
    await expect(tip).toHaveAccessibleDescription(/1,50.*1500/);
    await tipping.getByRole("button", { name: text("action.cancel"), exact: true }).click();
    await press(page.getByRole("button", { name: text("pos.action.complete"), exact: true }));
    const paying = page.getByRole("dialog");
    const payments = ["cash", "card", "transfer"].map(field =>
      paying.getByLabel(text("pos.field." + field), { exact: true }));
    for (const box of payments) await box.fill("1,500");
    await paying.getByRole("button", { name: text("pos.action.complete"), exact: true }).click();
    for (const box of payments) {
      await expect(box).toHaveAccessibleDescription(/1,50.*1500/);
      await box.clear();
    }
    await paying.getByLabel(text("pos.field.cash"), { exact: true }).fill("250");
    await paying.getByRole("button", { name: text("pos.action.complete"), exact: true }).click();
    await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    await expect(page.getByText(/^SAT-\d{4}-\d{4}$/)).toBeVisible();
    await expect(page.getByRole("heading").getByText(text("pos.state.completed"))).toBeVisible();
    await expect(await unfold(page.getByRole("button", { name: text("pos.action.receipt"), exact: true }))).toBeVisible();
    await expect(await unfold(page.getByRole("button", { name: text("pos.action.receipt_a4"), exact: true }))).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`pos-sale-${name}.png`), fullPage: true });

    // The day, with what was taken.
    await menu(page, text("pos.nav.sales"));
    await expect(page.getByText(text("pos.metric.gross"))).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`pos-day-${name}.png`), fullPage: true });
  });
}
