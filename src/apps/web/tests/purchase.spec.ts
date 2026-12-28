import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, press, revealEntry, signIn, unique } from "./session";

// Purchase orders and material requests (spec 019). Every label comes from the
// dictionary the server sends. Who must approve an order, and that an approved
// order whose cost moved is approved again, is proved in `purchase`'s tests;
// here the workspace's first tier is raised past what these orders cost, so
// they are approved as they are sent and their goods can be received.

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

test("a purchase order is written, sent and its goods received onto a shelf", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const supplier = `Supplier ${tag}`;
  const sku = `BUF-${tag}`;
  await call("partners.create", { name: supplier, kind: "supplier" });
  await call("products.create", { sku, name: "pH 7 buffer", unit: "KG" });
  const tiers = await call("approvals.policies", {});
  for (const tier of tiers.rows ?? []) {
    if (tier.subject === "purchase.order" && Number(tier.fromAmount) < 1_000_000) {
      await call("approvals.update_policy", { id: tier.id, version: tier.version, fromAmount: "1000000" });
    }
  }

  await openEntry(page, text("purchase.nav.orders"));
  await page.getByRole("button", { name: text("purchase.action.new_order"), exact: true }).click();
  const starting = page.getByRole("dialog");
  await starting.getByRole("combobox", { name: text("purchase.field.supplier") }).selectOption({ label: supplier });
  await starting.getByRole("button", { name: text("purchase.action.new_order"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /^SAS-\d{4}-\d{4}\b/ })).toBeVisible();

  await press(page.getByRole("button", { name: text("purchase.action.add_line"), exact: true }));
  const adding = page.getByRole("dialog");
  await adding.getByRole("combobox", { name: text("purchase.field.product") }).selectOption({ label: sku });
  await adding.getByLabel(text("purchase.field.qty"), { exact: true }).fill("4");
  await adding.getByLabel(text("purchase.field.unit_price"), { exact: true }).fill("25");
  await adding.getByRole("combobox", { name: text("purchase.field.vat") }).selectOption({ label: "KDV20A" });
  await adding.getByRole("button", { name: text("purchase.action.add_line"), exact: true }).click();
  const row = page.getByRole("row").filter({ hasText: sku });
  await expect(row).toContainText("100");

  // Sent after saying so, and approved as it is sent: below every tier.
  await page.getByRole("button", { name: text("purchase.action.submit"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(page.getByRole("definition").getByText(text("purchase.order_state.approved"), { exact: true })).toBeVisible();

  // The line, and three of its four received onto the warehouse shelf.
  await row.click();
  await page.getByLabel(text("purchase.field.qty"), { exact: true }).fill("3");
  await page.getByRole("combobox", { name: text("purchase.field.place") }).selectOption({ value: "STOCK" });
  await page.getByRole("button", { name: text("purchase.action.receive"), exact: true }).click();
  await expect(page.getByRole("definition").filter({ hasText: /^1$/ })).toBeVisible();
});

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

// A payment on the supplier's invoice (spec 142), at a phone's width and a
// laptop's. What may never be paid is proved in `purchase`'s tests; here a
// person records one and opens it.
for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a payment is recorded on the supplier's invoice (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const tag = unique();
    const supplier = `Mill ${tag}`;
    const sku = `SALT-${tag}`;
    const number = `SUP-${tag}`;
    const reference = `EFT ${tag}`;
    const today = new Date().toISOString().slice(0, 10);
    const partner = await call("partners.create", { name: supplier, kind: "supplier" });
    await call("products.create", { sku, name: "Coarse salt", unit: "KG" });
    const tiers = await call("approvals.policies", {});
    for (const tier of tiers.rows ?? []) {
      if (tier.subject === "purchase.order" && Number(tier.fromAmount) < 1_000_000) {
        await call("approvals.update_policy", {
          id: tier.id,
          version: tier.version,
          fromAmount: "1000000",
        });
      }
    }
    const made = await call("purchase.create_order", { partner: partner.id });
    await call("purchase.add_line", {
      id: made.id,
      product: sku,
      qty: "4",
      unitPrice: "25",
      vatCode: "KDV20A",
    });
    const now = await call("purchase.order", { id: made.id });
    await call("purchase.submit", { id: made.id, version: now.version });
    await call("purchase.receive", {
      id: now.lines[0].id,
      qty: "4",
      place: "STOCK",
    });
    await call("purchase.enter_invoice", { id: made.id, number, day: today });

    await menu(page, text("purchase.nav.orders"));
    await expect(page.getByRole("heading", { name: text("purchase.title.orders") })).toBeVisible();
    await page.getByRole("row").filter({ hasText: supplier }).click();
    await expect(page.getByRole("heading", { name: /^SAS-\d{4}-\d{4}\b/ })).toBeVisible();
    await page.getByRole("row").filter({ hasText: number }).click();
    await expect(page.getByRole("heading", { name: number, exact: true })).toBeVisible();

    await page.getByRole("button", { name: text("purchase.action.record_payment"), exact: true }).click();
    const paying = page.getByRole("dialog");
    await paying.getByLabel(text("purchase.field.paid_on"), { exact: true }).fill(today);
    await paying.getByLabel(text("purchase.field.amount"), { exact: true }).fill("40");
    await paying.getByLabel(text("purchase.field.reference"), { exact: true }).fill(reference);
    await paying.getByRole("button", { name: text("purchase.action.record_payment"), exact: true }).click();
    const paid = page.getByRole("row").filter({ hasText: reference });
    await expect(paid).toBeVisible();
    await paid.click();
    await expect(page.getByRole("heading", { name: number, exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: text("purchase.action.void_payment"), exact: true })).toBeVisible();
    await expect(page.getByText(reference, { exact: true })).toBeVisible();
    await expect(
      page.getByRole("definition").getByText(text("purchase.method.transfer"), { exact: true }),
    ).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`supplier-payment-${name}.png`), fullPage: true });
  });
}

test("a material request is raised and found among those waiting", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const sku = `GLOVE-${tag}`;
  await call("products.create", { sku, name: "Nitrile gloves", unit: "PCS" });

  await openEntry(page, text("purchase.nav.requests"));
  await page.getByRole("button", { name: text("purchase.action.raise_request"), exact: true }).click();
  const raising = page.getByRole("dialog");
  await raising.getByRole("combobox", { name: text("purchase.field.product") }).selectOption({ label: sku });
  await raising.getByLabel(text("purchase.field.qty"), { exact: true }).fill("2");
  await raising.getByRole("button", { name: text("purchase.action.raise_request"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /^TAL-\d{4}-\d{4}\b/ })).toBeVisible();
  await expect(
    page.getByRole("definition").getByText(text("purchase.request_state.pending"), { exact: true }),
  ).toBeVisible();

  await openEntry(page, text("purchase.nav.requests"));
  await expect(page.getByRole("heading", { name: text("purchase.title.requests") })).toBeVisible();
  await page.getByRole("combobox", { name: text("purchase.field.state") }).selectOption({
    label: text("purchase.request_state.pending"),
  });
  await page.getByRole("button", { name: text("purchase.action.filter"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: "Nitrile gloves" })).toBeVisible();
});
