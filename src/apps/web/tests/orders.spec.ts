import { expect, test, type Locator } from "@playwright/test";
import { labels, openEntry, signIn, unique, valueBeside } from "./session";

// A sales order (spec 015): started for a customer from the list's form, a
// line of words added on its own screen, confirmed, and then as confirmed.
// The expected text is never written here: every label comes from the
// dictionary the server sends.

test("a sales order is written, confirmed and then left as it was confirmed", { tag: "@path" }, async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const customer = `Customer ${unique()}`;
  const made = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "partners.create", context: { name: customer } },
  });
  expect(made.ok(), await made.text()).toBeTruthy();

  // A click starts a write and then a separate read draws the order.
  // Check the write itself before checking the refreshed screen.
  const submit = async (button: Locator, action: string) => {
    const pending = page.waitForResponse((response) => {
      const request = response.request();
      return request.method() === "POST" && response.url().endsWith("/api/v1/action")
        && request.postDataJSON()?.action?.name === action;
    });
    await button.click();
    const answer = await pending;
    expect(answer.ok(), await answer.text()).toBeTruthy();
  };

  await openEntry(page, text("sales.nav.orders"));
  await expect(page.getByRole("heading", { name: text("sales.title.orders") })).toBeVisible();
  await page.getByRole("button", { name: text("sales.action.create_order"), exact: true }).click();
  await expect(page.getByRole("heading", { name: text("sales.title.new_order") })).toBeVisible();
  const partner = page.getByRole("combobox", { name: text("sales.field.partner") });
  await expect(partner).toBeVisible();
  await partner.selectOption({ label: customer });
  await submit(page.getByRole("button", { name: text("action.save"), exact: true }), "sales.create_order");

  // Its own screen, numbered and a draft.
  await expect(page.getByRole("heading", { name: /^SIP-\d{4}-\d{4}\b/ })).toBeVisible();
  await expect(page.getByRole("heading").getByText(text("sales.order_state.draft"))).toBeVisible();

  await page.getByRole("button", { name: text("sales.action.add_text"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(text("sales.field.description"), { exact: true }).fill("Calibration kit");
  await dialog.getByLabel(text("sales.field.qty"), { exact: true }).fill("3");
  await dialog.getByLabel(text("sales.field.unit_price"), { exact: true }).fill("100");
  await dialog.getByRole("combobox", { name: text("sales.field.vat"), exact: true }).selectOption({ label: "KDV20" });
  await submit(dialog.getByRole("button", { name: text("sales.action.add_text"), exact: true }), "sales.add_order_line");
  await expect(page.getByRole("cell", { name: "Calibration kit", exact: true })).toBeVisible();
  await expect(valueBeside(page, text("sales.field.gross"))).toHaveText(/360/);

  // Confirmed: no more lines go on it.
  await submit(page.getByRole("button", { name: text("sales.action.confirm_order"), exact: true }), "sales.confirm_order");
  await expect(page.getByRole("heading").getByText(text("sales.order_state.confirmed"))).toBeVisible();
  await expect(page.getByRole("button", { name: text("sales.action.add_text"), exact: true })).toHaveCount(0);
});

test("a confirmed order is reserved for, shipped with a delivery note, and the note opens", async ({ page }) => {
  // Spec 015: the stock card on the order's own screen.
  const token = await signIn(page);
  const text = await labels(page);
  const tag = unique();
  const customer = `Customer ${tag}`;
  const sku = `KIT-${tag}`;
  const call = async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
  const partner = await call("partners.create", { name: customer });
  await call("products.create", { sku, name: "Calibration kit", unit: "KG" });
  await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
  const order = await call("sales.create_order", { partner: partner.id });
  await call("sales.add_order_line", { id: order.id, product: sku, qty: "2", unitPrice: "10", vatCode: "KDV20" });

  await openEntry(page, text("sales.nav.orders"));
  await expect(page.getByRole("heading", { name: text("sales.title.orders") })).toBeVisible();
  await page.getByPlaceholder(text("list.search")).fill(order.code);
  await page.getByRole("cell", { name: order.code, exact: true }).click();
  await page.getByRole("button", { name: text("sales.action.confirm_order"), exact: true }).click();
  await expect(page.getByRole("heading").getByText(text("sales.order_state.confirmed"))).toBeVisible();

  // Shipped from the pick list, after saying so; the note is listed and opens.
  await page.getByRole("button", { name: text("stock.action.ship_order"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  const note = page.getByRole("cell", { name: /^IRS-\d{4}-\d{4}$/ });
  await expect(note).toBeVisible();
  await note.click();
  await expect(page.getByRole("heading", { name: /^IRS-\d{4}-\d{4}\b/ })).toBeVisible();
  await expect(page.getByRole("button", { name: text("stock.action.download"), exact: true })).toBeVisible();
  await expect(page.getByRole("cell", { name: /Calibration kit$/ })).toBeVisible();
});
