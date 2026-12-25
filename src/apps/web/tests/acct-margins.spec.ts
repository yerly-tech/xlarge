import { expect, test, type Page } from "@playwright/test";
import { TAX_NUMBER, namesTheSeller, saysWhyThereIsNoVat } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// turkish-on-purpose: the lira's hundredth, the unit these amounts are written in, is named in Turkish.
// Product margins (spec 178). Sales and purchases are seeded the way the
// other walks seed, then the report is read on its screen: sold beside the
// purchase total and the average purchase price, in whole kuruş.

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

// turkish-on-purpose: the lira's hundredth, the unit these amounts are written in, is named in Turkish.
test("the margin report shows the purchase total beside the sales margin, in kuruş", async ({
  page,
}) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const sku = `MRG-${tag}`.slice(0, 24);
  await namesTheSeller(call);
  const customer = await call("partners.create", { name: `Buyer ${tag}`, kind: "customer", taxNumber: TAX_NUMBER });
  await saysWhyThereIsNoVat(call, customer.id);
  const supplier = await call("partners.create", { name: `Seller ${tag}`, kind: "supplier" });
  await call("products.create", { sku, name: "Margin goods", unit: "PCS" });

  const draft = await call("invoice.create", { partner: customer.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    product: sku,
    qty: "2",
    unitPrice: "100",
    vatCode: "KDV0",
  });
  const invoice = await call("invoice.invoice", { id: draft.id });
  await call("invoice.issue", { id: draft.id, version: invoice.version });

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
  const order = await call("purchase.create_order", { partner: supplier.id });
  await call("purchase.add_line", {
    id: order.id,
    product: sku,
    qty: "3",
    unitPrice: "25",
    vatCode: "KDV20A",
  });
  const placed = await call("purchase.order", { id: order.id });
  await call("purchase.submit", { id: order.id, version: placed.version });
  await call("purchase.receive", { id: placed.lines[0].id, qty: "3", place: "STOCK" });

  await openEntry(page, text("invoice.nav.margins"));
  await expect(page.getByRole("heading", { name: text("invoice.title.margins") })).toBeVisible();
  await page.getByRole("button", { name: text("invoice.action.show"), exact: true }).click();

  // turkish-on-purpose: the lira's hundredth, the unit these amounts are written in, is named in Turkish.
  // 2 × 100 lira sold is 20.000 kuruş. 3 × 25 lira bought, net of VAT, is
  // 7.500 kuruş, so the average purchase price is 2.500 kuruş.
  const row = page.getByRole("row").filter({ hasText: sku });
  await expect(row).toContainText("20.000");
  await expect(row).toContainText("7.500");
  await expect(row).toContainText("2.500");
});
