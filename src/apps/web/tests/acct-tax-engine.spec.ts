import { expect, test, type Page } from "@playwright/test";
import { taxNumber } from "./filing";
import { labels, openEntry, signIn, unique, valueBeside } from "./session";

// turkish-on-purpose: the Turkish e-despatch document is called by its own name.
// Tax engine and fiscal position (spec 178). A position maps a rate, the
// invoice uses it, and a price that includes tax shows the net and the VAT.
// The e-İrsaliye is written from a delivery on the e-document screen.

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

test("a fiscal position maps the rate on the invoice", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Fiscal ${tag}`;
  const sku = `FSC-${tag}`.slice(0, 24);
  const name = `Position ${tag}`;
  await call("partners.create", { name: customer, kind: "customer" });
  await call("products.create", { sku, name: "Fiscal goods", unit: "PCS" });

  await openEntry(page, text("invoice.nav.fiscal_positions"));
  await page.getByRole("button", { name: text("invoice.action.add_position"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByLabel(text("invoice.field.fiscal_name")).fill(name);
  await adding.getByRole("button", { name: text("action.save"), exact: true }).click();
  await expect(page.getByRole("heading", { name: text("invoice.title.fiscal_position") })).toBeVisible();
  const positionId = (await valueBeside(page, text("invoice.field.position_id")).textContent())?.trim() ?? "";
  expect(positionId.length).toBeGreaterThan(8);

  await page.getByRole("button", { name: text("invoice.action.map_tax"), exact: true }).click();
  const mapping = page.getByRole("dialog");
  await mapping.getByRole("combobox", { name: text("invoice.field.from_tax") }).selectOption({ label: "KDV20" });
  await mapping.getByRole("combobox", { name: text("invoice.field.to_tax") }).selectOption({ label: "KDV0" });
  await mapping.getByRole("button", { name: text("invoice.action.map_tax"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: "KDV20" })).toContainText("KDV0");

  await openEntry(page, text("partners.nav.partners"));
  const asRows = page.getByRole("button", { name: text("list.rows"), exact: true });
  if (await asRows.isVisible()) await asRows.click();
  await page.getByRole("row").filter({ hasText: customer }).click();
  const spot = valueBeside(page, text("invoice.field.fiscal_position"));
  await spot.getByRole("button").click();
  await spot.getByRole("textbox").fill(positionId);
  await page.keyboard.press("Enter");
  await expect(spot).toContainText(positionId);

  await openEntry(page, text("invoice.nav.invoices"));
  await page.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  const starting = page.getByRole("dialog");
  await starting.getByRole("combobox", { name: text("invoice.field.customer") }).selectOption({ label: customer });
  await starting.getByLabel(text("invoice.field.payment_days"), { exact: true }).fill("30");
  await starting.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  await expect(page.getByRole("heading", { name: customer })).toBeVisible();
  await page.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  const line = page.getByRole("dialog");
  await line.getByRole("combobox", { name: text("invoice.field.product") }).selectOption({ label: sku });
  await line.getByLabel(text("invoice.field.qty"), { exact: true }).fill("1");
  await line.getByLabel(text("invoice.field.unit_price"), { exact: true }).fill("100");
  await line.getByRole("combobox", { name: text("invoice.field.vat_code") }).selectOption({ label: "KDV20" });
  await line.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: sku })).toContainText("KDV0");
  await expect(valueBeside(page, text("invoice.field.net"))).toHaveText(/100,00/);
  await expect(valueBeside(page, text("invoice.field.vat"))).toHaveText(/0,00/);
});

test("a price that includes tax shows the net and the VAT", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Included ${tag}`;
  const sku = `INC-${tag}`.slice(0, 24);
  await call("partners.create", { name: customer, kind: "customer" });
  await call("products.create", { sku, name: "Included goods", unit: "PCS" });

  await openEntry(page, text("invoice.nav.tax_policy"));
  await expect(
    page.getByRole("heading", { name: text("invoice.title.tax_policy"), exact: true }),
  ).toBeVisible();
  await page.getByRole("checkbox", { name: text("invoice.field.price_included") }).check();
  await page
    .getByRole("combobox", { name: text("invoice.field.rounding") })
    .selectOption({ label: text("invoice.rounding.line") });
  await page.getByRole("button", { name: text("action.save"), exact: true }).click();
  await expect(valueBeside(page, text("invoice.field.price_included"))).toHaveText("✓");
  await expect(valueBeside(page, text("invoice.field.rounding"))).toHaveText(text("invoice.rounding.line"));

  await openEntry(page, text("invoice.nav.invoices"));
  await page.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  const starting = page.getByRole("dialog");
  await starting.getByRole("combobox", { name: text("invoice.field.customer") }).selectOption({ label: customer });
  await starting.getByLabel(text("invoice.field.payment_days"), { exact: true }).fill("30");
  await starting.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  await page.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  const line = page.getByRole("dialog");
  await line.getByRole("combobox", { name: text("invoice.field.product") }).selectOption({ label: sku });
  await line.getByLabel(text("invoice.field.qty"), { exact: true }).fill("1");
  await line.getByLabel(text("invoice.field.unit_price"), { exact: true }).fill("120");
  await line.getByRole("combobox", { name: text("invoice.field.vat_code") }).selectOption({ label: "KDV20" });
  await line.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  // 120 at 20% included is a net of 100 and VAT of 20.
  await expect(valueBeside(page, text("invoice.field.net"))).toHaveText(/100,00/);
  await expect(valueBeside(page, text("invoice.field.vat"))).toHaveText(/20,00/);

  // The walks share a workspace: leave the default policy for the next invoice.
  await call("invoice.set_tax_policy", { priceIncluded: false, rounding: "line" });
});

test("an e-despatch UBL downloads from the delivery", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Despatch ${tag}`;
  const sku = `DSP-${tag}`.slice(0, 24);
  // What the tax authority asks of a despatch advice: who sends, who receives
  // and where, and who carries.
  await call("invoice.set_identity", {
    legalName: "ACME",
    taxNumber: "1234567890",
    address: "Ataturk Cad. 12",
    city: "Istanbul",
    district: "Kadikoy",
  });
  const partner = await call("partners.create", {
    name: customer,
    kind: "customer",
    taxNumber: taxNumber(),
    address: "Kordon 1",
    city: "Izmir",
    district: "Konak",
    zip: "35250",
  });
  await call("products.create", { sku, name: "Despatch goods", unit: "PCS" });
  await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
  const order = await call("sales.create_order", { partner: partner.id });
  await call("sales.add_order_line", {
    id: order.id,
    product: sku,
    qty: "2",
    unitPrice: "10",
    vatCode: "KDV20",
  });

  await openEntry(page, text("sales.nav.orders"));
  // An order list with a state opens as a board. The code is on the rows.
  await page.getByRole("button", { name: text("list.rows"), exact: true }).click();
  await page.getByPlaceholder(text("list.search")).fill(order.code);
  await page.getByRole("cell", { name: order.code, exact: true }).click();
  await page.getByRole("button", { name: text("sales.action.confirm_order"), exact: true }).click();
  await page.getByRole("button", { name: text("stock.action.ship_order"), exact: true }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
  const note = page.getByRole("cell", { name: /^IRS-\d{4}-\d{4}$/ });
  await expect(note).toBeVisible();
  const code = (await note.textContent())?.trim() ?? "";
  const listed = await call("stock.deliveries", { limit: 50 });
  const delivery = (listed.rows as { id: string; code: string }[]).find((row) => row.code === code);
  expect(delivery?.id, code).toBeTruthy();

  await openEntry(page, text("edocument.nav.despatch"));
  await expect(
    page.getByRole("heading", { name: text("edocument.title.despatch"), exact: true }),
  ).toBeVisible();
  await page.getByLabel(text("edocument.field.delivery")).fill(delivery?.id ?? "");
  await page.getByLabel(text("edocument.field.plate")).fill("34 ABC 34");
  await page.getByLabel(text("edocument.field.driver_first_name")).fill("Mehmet");
  await page.getByLabel(text("edocument.field.driver_family_name")).fill("Demir");
  await page.getByLabel(text("edocument.field.driver_number")).fill("10000000146");
  await page.getByRole("button", { name: text("edocument.action.write_despatch"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /EIR2026/ })).toBeVisible();

  const answered = page.waitForResponse((response) =>
    response.url().includes("/api/v1/export/edocument.despatch_file"),
  );
  const saving = page.waitForEvent("download");
  await page.getByRole("button", { name: text("edocument.action.download"), exact: true }).click();
  // The click turns the answer into a saved file, so the response body is
  // empty. The same export, read again, is the file.
  const route = await answered;
  expect(route.status()).toBe(200);
  expect(route.headers()["content-type"]).toContain("xml");
  // This machine's browser refuses to write the download it began; the file
  // is read from the same export below, as the walk already does.
  expect((await saving).suggestedFilename()).toMatch(/\.xml$/);
  const fetched = await page.request.get(route.url(), {
    headers: { authorization: `Bearer ${token}` },
  });
  const xml = await fetched.text();
  expect(fetched.ok(), xml).toBeTruthy();
  expect(xml).toContain("DespatchAdvice");
  expect(xml).toContain("TR1.2");
  // A Turkish plate is written without spaces.
  expect(xml).toContain('schemeID="PLAKA">34ABC34<');
});
