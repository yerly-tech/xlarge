import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// Requests for quotation (spec 025). Every label comes from the dictionary the
// server sends. That only a supplier offers, one winner is kept and an order is
// raised once is proved in `purchase`'s tests; here a person opens a request,
// finds the cheaper of two offers marked, picks it, and raises its order.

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

test("the cheaper offer is picked and its purchase order raised", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const dear = `Dear Supplies ${unique()}`;
  const cheap = `Cheap Supplies ${unique()}`;
  const dearOne = await call("partners.create", { name: dear, kind: "supplier" });
  const cheapOne = await call("partners.create", { name: cheap, kind: "supplier" });
  const sku = `RFQ-${unique()}`;
  await call("products.create", { sku, name: "Buffer solution", unit: "KG" });
  const asked = await call("purchase.add_rfq", { product: sku, qty: "3" });
  await call("purchase.open_rfq", { id: asked.id, version: asked.version });
  await call("purchase.add_quote", { id: asked.id, partner: dearOne.id, unitPrice: "14" });
  await call("purchase.add_quote", { id: asked.id, partner: cheapOne.id, unitPrice: "9.5" });

  await openEntry(page, text("purchase.nav.rfqs"));
  await page.getByRole("row").filter({ hasText: asked.code }).click();
  await expect(page.getByRole("heading", { name: asked.code })).toBeVisible();
  await expect(page.getByRole("definition").getByText(cheap, { exact: true })).toBeVisible();

  await page.locator(`tr[data-opens="screen:purchase.rfq_quote"]`).filter({ hasText: cheap }).click();
  await page.getByRole("button", { name: text("purchase.action.award"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("purchase.action.award"), exact: true })).toHaveCount(0);

  await openEntry(page, text("purchase.nav.rfqs"));
  await page.getByRole("row").filter({ hasText: asked.code }).click();
  const vat = page.getByRole("combobox", { name: text("purchase.field.vat") });
  await expect(vat).toHaveValue("");
  await vat.selectOption({ label: "KDV20A" });
  await page.getByRole("button", { name: text("purchase.action.order_from_rfq"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /SAS-\d{4}-\d{4}/ })).toBeVisible();
  await expect(page.getByText(cheap).first()).toBeVisible();
});
