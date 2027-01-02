import { expect, test, type Page } from "@playwright/test";
import { labels, managerWhoSignedIn, press, revealEntry, signIn, unique } from "./session";

// Routes, a lot's expiry warning and a stock count (spec 178). Three delivery
// steps put a pick on the warehouse's routes; the steps are put back to one
// so the shared warehouse is left as it was sown. A product supplied by
// purchase confirms without a shelf chain. A lot inside the warning window
// is listed, and a shelf is counted and closed.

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

/** A calendar day this many days ahead, in the machine's own zone. */
function inDays(days: number): string {
  const now = new Date();
  now.setDate(now.getDate() + days);
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`routes, an expiring lot and a stock count (${name})`, async ({ page }) => {
    test.setTimeout(180_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    const lotSku = `ACID-${stamp}`;
    const lot = `LOT${stamp}`.slice(0, 20);
    await call("products.create", { sku: lotSku, name: `Acid ${stamp}`, unit: "KG" });
    await call("stock.find_or_create_lot", { sku: lotSku, code: lot, expiresOn: inDays(10) });
    await call("stock.receive", { sku: lotSku, lot, from: "SUPPLIER", to: "STOCK", qty: "4", value: "40" });
    await menu(page, text("stock.nav.on_hand"));
    await expect(page.getByRole("heading", { name: text("stock.title.expiring"), exact: true })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: lot }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`expiring-${name}.png`), fullPage: true });

    const counted = `SALT-${stamp}`;
    const shelf = `ROOM-${stamp}`;
    await call("products.create", { sku: counted, name: "Sodium chloride", unit: "KG" });
    await call("stock.add_location", { code: shelf, name: "Store room", kind: "internal" });
    await call("stock.receive", { sku: counted, from: "SUPPLIER", to: shelf, qty: "10" });
    // Somebody else who could decide the difference the count below asks for.
    await managerWhoSignedIn(page, token, "Counter");
    await menu(page, text("stock.nav.counts"));
    await press(page.getByRole("button", { name: text("stock.action.open_count"), exact: true }));
    const opening = page.getByRole("dialog");
    await opening.getByRole("combobox", { name: text("stock.field.place") }).selectOption({ value: shelf });
    await opening.getByRole("button", { name: text("stock.action.open_count"), exact: true }).click();
    await expect(page.getByRole("heading", { name: /^SAY-\d{4}-\d{4}\b/ })).toBeVisible();
    const line = page.getByRole("row").filter({ hasText: counted });
    await expect(line).toContainText("10");
    await press(page.getByRole("button", { name: text("stock.action.count_line"), exact: true }));
    const counting = page.getByRole("dialog");
    await counting.getByRole("combobox", { name: text("stock.field.product") }).selectOption({ label: counted });
    await counting.getByRole("combobox", { name: text("stock.field.place") }).selectOption({ value: shelf });
    await counting.getByLabel(text("stock.field.counted"), { exact: true }).fill("12");
    await counting.getByRole("button", { name: text("stock.action.count_line"), exact: true }).click();
    await expect(line).toContainText("12");
    await press(page.getByRole("button", { name: text("stock.action.close_count"), exact: true }));
    await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    await expect(
      page.getByRole("definition").getByText(text("stock.count_state.closed"), { exact: true }),
    ).toBeVisible();

    const made = `MTO-${stamp}`;
    await call("products.create", { sku: made, name: `Made ${stamp}`, unit: "PCS" });
    await menu(page, text("stock.nav.routes"));
    await expect(page.getByRole("heading", { name: text("stock.title.routes"), exact: true })).toBeVisible();
    try {
      await press(page.getByRole("button", { name: text("stock.action.set_flow"), exact: true }));
      const flow = page.getByRole("dialog");
      await flow.getByRole("combobox", { name: text("stock.field.warehouse") }).selectOption("ANA");
      await flow.getByLabel(text("stock.field.delivery_steps"), { exact: true }).fill("3");
      await flow.getByRole("button", { name: text("stock.action.set_flow"), exact: true }).click();
      await expect(page.getByRole("row").filter({ hasText: "pick" })).toBeVisible();
      await fits();
      await page.screenshot({ path: test.info().outputPath(`routes-${name}.png`), fullPage: true });
    } finally {
      await call("stock.set_warehouse_flow", { code: "ANA", receiptSteps: 1, deliverySteps: 1 });
    }

    await press(page.getByRole("button", { name: text("stock.action.set_supply"), exact: true }));
    const supply = page.getByRole("dialog");
    await supply.getByRole("combobox", { name: text("stock.field.sku"), exact: true }).selectOption({
      label: made,
    });
    await supply.getByRole("combobox", { name: text("stock.field.supply"), exact: true }).selectOption({
      label: text("stock.supply.purchase"),
    });
    await supply.getByRole("button", { name: text("stock.action.set_supply"), exact: true }).click();
    await expect(page.getByRole("heading", { name: text("stock.title.routes"), exact: true })).toBeVisible();

    const customer = `Buyer ${stamp}`;
    const partner = await call("partners.create", { name: customer });
    const sale = await call("sales.create_order", { partner: partner.id });
    await call("sales.add_order_line", {
      id: sale.id,
      product: made,
      qty: "2",
      unitPrice: "10",
      vatCode: "KDV20",
    });
    await menu(page, text("sales.nav.orders"));
    // The list groups by state, so it may open as a board; the walk reads a
    // row, and the toggle is only there once this screen has been drawn.
    await expect(
      page.getByRole("heading", { level: 1, name: text("sales.title.orders"), exact: true }),
    ).toBeVisible();
    const ordersList = page.getByRole("button", { name: text("list.rows"), exact: true });
    if (await ordersList.isVisible()) await ordersList.click();
    await page.getByPlaceholder(text("list.search")).fill(sale.code);
    await page.getByRole("cell", { name: sale.code, exact: true }).click();
    await press(page.getByRole("button", { name: text("sales.action.confirm_order"), exact: true }));
    await expect(page.getByRole("heading").getByText(text("sales.order_state.confirmed"))).toBeVisible();
    const pickings = await call("stock.pickings", { origin: sale.id });
    expect(Array.isArray(pickings) ? pickings : []).toEqual([]);
  });
}

test("a make-to-order request is listed on a screen and handed on", async ({ page }) => {
  test.setTimeout(120_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const stamp = unique();
  const sku = `MTO-${stamp}`;

  await call("products.create", { sku, name: `Made ${stamp}`, unit: "PCS" });
  await call("stock.set_supply", { sku, supply: "purchase" });
  await call("stock.set_warehouse_flow", { code: "ANA", receiptSteps: 1, deliverySteps: 1 });
  const partner = await call("partners.create", { name: `Buyer ${stamp}` });
  const sale = await call("sales.create_order", { partner: partner.id });
  await call("sales.add_order_line", {
    id: sale.id,
    product: sku,
    qty: "2",
    unitPrice: "10",
    vatCode: "KDV20",
  });
  const draft = await call("sales.order", { id: sale.id });
  const confirmed = await call("sales.confirm_order", { id: sale.id, version: draft.version });
  expect(confirmed.state).toBe("confirmed");
  // The walks before this one share the database and have confirmed sales of
  // their own; this asks for the one this sale raised.
  const asks = (await call("stock.procurements", {})) as { id: string; originCode: string }[];
  const mine = asks.filter((ask) => ask.originCode === confirmed.code);
  expect(mine.length).toBe(1);

  await menu(page, text("stock.nav.procurements"));
  await expect(page.getByRole("heading", { name: text("stock.title.procurements"), exact: true })).toBeVisible();
  await page.getByRole("button", { name: text("list.rows"), exact: true }).click();
  const row = page.getByRole("row").filter({ hasText: `Made ${stamp}` });
  await expect(row).toContainText("2");
  // Since spec 178's sale-to-purchase (2026-11-12) the confirmed sale hands
  // its request on at once: it is listed done, with the purchase order made.
  await expect(row).toContainText(text("stock.procurement_state.done"));
  await expect(row).toContainText(confirmed.code);
  await expect(row).toContainText(/SIP-\d{4}-\d{4}/);

  await row.getByRole("cell", { name: `Made ${stamp}`, exact: true }).click();
  await expect(page.getByRole("heading", { level: 1 }).filter({ hasText: sku })).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 }).filter({ hasText: text("stock.procurement_state.done") })).toBeVisible();
  await expect(page.getByRole("button", { name: text("stock.action.fulfil_procurement"), exact: true })).toHaveCount(0);
});
