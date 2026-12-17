import { expect, test, type Locator, type Page } from "@playwright/test";
import { labels, press, openEntry, signIn, unique } from "./session";

// A grid of one product's two attributes, typed once, becomes lines on a
// sales order and on a purchase order (spec 187). The prices, the empty
// grid and a product with one attribute are `sales/tests/matrix.rs` and
// `purchase/tests/matrix.rs`.

type Call = (action: string, context: Record<string, unknown>) => Promise<Record<string, any>>;

function valueId(attribute: Record<string, any>, label: string): string {
  const values = attribute.values as { id?: string; value?: string }[] | undefined;
  const found = values?.find((row) => row.value === label && typeof row.id === "string");
  if (!found?.id) throw new Error(`no value ${label}`);
  return found.id;
}

async function caller(page: Page, token: string): Promise<Call> {
  return async (action, context) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
}

/** A record dropdown. A long list is searched; a short one is already open. */
async function choose(
  box: Locator,
  text: (code: string) => string,
  label: string,
): Promise<void> {
  const picker = box.locator("xpath=ancestor::div[contains(@class,'gap-1.5')][1]");
  const search = picker.getByRole("searchbox", { name: text("picker.search") });
  if (await search.isVisible()) {
    await search.fill(label);
    // A closed native option is not visible. The row only has to be in the list.
    await expect(box.locator("option", { hasText: label }).first()).toBeAttached();
  }
  await box.selectOption({ label });
}

for (const [width, height, size] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a matrix fills a sales order and a purchase order (${size})`, async ({ page }) => {
    test.setTimeout(150_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const stamp = unique();
    const name = `Shirt ${stamp}`;
    const sku = `W${stamp}`.slice(0, 24);
    const customer = `Customer ${stamp}`;
    const supplierName = `Supplier ${stamp}`;

    const product = await call("products.create", { sku, name, unit: "PCS" });
    const sizeAttr = await call("products.add_attribute", {
      name: `Sz${stamp}`.slice(0, 40),
      values: ["M", "L"],
    });
    const colour = await call("products.add_attribute", {
      name: `Co${stamp}`.slice(0, 40),
      values: ["Red", "Blue"],
    });
    await call("products.set_attributes", {
      id: product.id,
      version: product.version,
      attributes: [sizeAttr.id, colour.id],
    });
    // M + Red already costs 15.00 extra. L + Blue is written when the grid uses it.
    await call("products.add_variant", {
      product: product.id,
      values: [valueId(sizeAttr, "M"), valueId(colour, "Red")],
      priceExtra: 1500,
    });
    await call("sales.set_price", {
      id: `product:${product.id}`,
      price: "100",
      vat: "KDV20",
    });
    const supplier = await call("partners.create", { name: supplierName, kind: "supplier" });
    await call("purchase.set_supplier_price", {
      product: sku,
      partner: supplier.id,
      minQty: "1",
      unitPrice: "100",
    });
    await call("partners.create", { name: customer });

    await openEntry(page, text("sales.nav.orders"));
    await page.getByRole("button", { name: text("sales.action.create_order"), exact: true }).click();
    await choose(page.getByRole("combobox", { name: text("sales.field.partner") }), text, customer);
    await page.getByRole("button", { name: text("action.save"), exact: true }).click();
    await expect(page.getByRole("heading", { name: /^SIP-\d{4}-\d{4}\b/ })).toBeVisible();

    await page.getByRole("button", { name: text("sales.action.matrix"), exact: true }).click();
    const selling = page.getByRole("dialog");
    await choose(selling.getByRole("combobox", { name: text("sales.field.product") }), text, name);
    await expect(selling.getByRole("textbox", { name: "M Red" })).toBeVisible({ timeout: 15_000 });
    await selling.getByRole("textbox", { name: "M Red" }).fill("2");
    await selling.getByRole("textbox", { name: "L Blue" }).fill("1");
    await selling.getByRole("button", { name: text("sales.action.matrix"), exact: true }).click();
    await expect(selling).toBeHidden();
    await expect(page.getByRole("cell", { name: new RegExp(name) })).toHaveCount(2);
    await expect(page.getByRole("cell", { name: /^115([.,]\d+)?$/ })).toBeVisible();
    await expect(page.getByRole("cell", { name: /^100([.,]\d+)?$/ }).first()).toBeVisible();

    await openEntry(page, text("purchase.nav.orders"));
    await page.getByRole("button", { name: text("purchase.action.new_order"), exact: true }).click();
    const starting = page.getByRole("dialog");
    await choose(starting.getByRole("combobox", { name: text("purchase.field.supplier") }), text, supplierName);
    await starting.getByRole("button", { name: text("purchase.action.new_order"), exact: true }).click();
    await expect(page.getByRole("heading", { name: /^SAS-\d{4}-\d{4}\b/ })).toBeVisible();

    await press(page.getByRole("button", { name: text("purchase.action.matrix"), exact: true }));
    const buying = page.getByRole("dialog");
    await choose(buying.getByRole("combobox", { name: text("purchase.field.product") }), text, sku);
    await expect(buying.getByRole("textbox", { name: "M Red" })).toBeVisible({ timeout: 15_000 });
    await buying.getByRole("textbox", { name: "M Red" }).fill("2");
    await buying.getByRole("textbox", { name: "L Blue" }).fill("1");
    await choose(buying.getByRole("combobox", { name: text("purchase.field.vat") }), text, "KDV20A");
    await buying.getByRole("button", { name: text("purchase.action.matrix"), exact: true }).click();
    await expect(buying).toBeHidden();
    await expect(page.getByRole("cell", { name: new RegExp(name) })).toHaveCount(2);
    await expect(page.getByRole("cell", { name: /^115([.,]\d+)?$/ })).toBeVisible();
    await expect(page.getByRole("cell", { name: /^100([.,]\d+)?$/ }).first()).toBeVisible();
  });
}
