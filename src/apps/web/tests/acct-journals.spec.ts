import { expect, test, type Page } from "@playwright/test";
import { namesTheSeller, saysWhyThereIsNoVat, taxNumber } from "./filing";
import { labels, openEntry, signIn, unique, workspaceToday } from "./session";

// Journals (spec 178). A sale, a purchase and a bank payment are posted, and
// each entry shows its own series and its journal on the list.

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

test("a sale, a purchase and a bank payment each post in their own journal", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const sku = `JRN-${tag}`.slice(0, 24);
  await namesTheSeller(call);
  const customer = await call("partners.create", { name: `Buyer ${tag}`, kind: "customer", taxNumber: taxNumber() });
  await saysWhyThereIsNoVat(call, customer.id);
  const supplier = await call("partners.create", { name: `Seller ${tag}`, kind: "supplier" });
  await call("products.create", { sku, name: "Journal goods", unit: "PCS" });

  const draft = await call("invoice.create", { partner: customer.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    product: sku,
    qty: "1",
    unitPrice: "100",
    vatCode: "KDV0",
  });
  const invoice = await call("invoice.invoice", { id: draft.id });
  const issued = await call("invoice.issue", { id: draft.id, version: invoice.version });
  // A number belongs to the year of its document, so all three are of today.
  const today = await workspaceToday(page, token);
  const paid = `BNK${tag}`.slice(0, 20);
  await call("invoice.record_payment", {
    id: draft.id,
    paidOn: today,
    amount: "100",
    method: "transfer",
    reference: paid,
  });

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
    qty: "1",
    unitPrice: "40",
    vatCode: "KDV20A",
  });
  const placed = await call("purchase.order", { id: order.id });
  await call("purchase.submit", { id: order.id, version: placed.version });
  await call("purchase.receive", { id: placed.lines[0].id, qty: "1", place: "STOCK" });
  // The receipt is an outbox event. The books keep it on the next pass.
  await page.waitForTimeout(18_000);

  await openEntry(page, text("accounting.nav.profiles"));
  await page.getByRole("button", { name: text("accounting.action.post"), exact: true }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
  await expect(page.getByRole("heading", { name: text("accounting.title.entries") })).toBeVisible();

  const search = page.getByPlaceholder(text("list.search"));
  const expectJournal = async (reference: string, series: string, journal: string) => {
    await search.fill("");
    await search.fill(reference);
    const row = page.getByRole("row").filter({ hasText: reference });
    await expect(row).toContainText(series);
    await expect(row).toContainText(text(journal));
  };
  const year = today.slice(0, 4);
  await expectJournal(issued.number, `SAT-${year}-`, "accounting.journal.sales");
  await expectJournal(order.code, `ALS-${year}-`, "accounting.journal.purchase");
  await expectJournal(paid, `BNK-${year}-`, "accounting.journal.bank");
});