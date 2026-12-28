import { expect, test, type Page } from "@playwright/test";
import { namesTheSeller, taxNumber } from "./filing";
import { labels, openEntry, signIn, unique, valueBeside } from "./session";

// Payments and returns (spec 026). Every label comes from the dictionary the
// server sends. What may never be paid, returned or cancelled is proved in
// `invoice`'s tests; here a person records a payment and a return on an issued
// invoice and finds what is still open on the receivables screen.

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

test("a payment and a return lower what is open on an issued invoice", { tag: "@path" }, async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const customer = `Customer ${unique()}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  const draft = await call("invoice.create", { partner: partner.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    description: "Analysis",
    qty: "2",
    unitPrice: "500",
    vatCode: "KDV20",
  });
  const now = await call("invoice.invoice", { id: draft.id });
  const issued = await call("invoice.issue", { id: draft.id, version: now.version });
  const today = new Date().toISOString().slice(0, 10);

  await openEntry(page, text("invoice.nav.receivables"));
  const row = page.getByRole("row").filter({ hasText: issued.number });
  await expect(row).toContainText(customer);
  await row.click();
  await expect(page.getByRole("heading", { name: customer })).toBeVisible();

  // Part of it paid by bank transfer.
  await page.getByRole("button", { name: text("invoice.action.record_payment"), exact: true }).click();
  const paying = page.getByRole("dialog");
  await paying.getByLabel(text("invoice.field.paid_on"), { exact: true }).fill(today);
  await paying.getByLabel(text("invoice.field.amount"), { exact: true }).fill("400");
  await paying.getByLabel(text("invoice.field.reference"), { exact: true }).fill("Bank 4512");
  await paying.getByRole("button", { name: text("invoice.action.record_payment"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: "Bank 4512" })).toBeVisible();
  await expect(
    page.getByRole("definition").getByText(text("invoice.payment_state.partly_paid"), { exact: true }),
  ).toBeVisible();

  // One of the two returned, on the workspace's own return form.
  await page.getByRole("button", { name: text("invoice.action.start_return"), exact: true }).click();
  const returning = page.getByRole("dialog");
  await returning.getByRole("combobox", { name: text("invoice.field.document_kind") }).selectOption({
    label: text("invoice.document_kind.return_form"),
  });
  await returning.getByLabel(text("invoice.field.document_on"), { exact: true }).fill(today);
  await returning.getByRole("button", { name: text("invoice.action.start_return"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /^IAF-\d{4}-\d{4}$/ })).toBeVisible();
  await page.getByRole("button", { name: text("invoice.action.add_return_line"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByLabel(text("invoice.field.position"), { exact: true }).fill("1");
  await adding.getByLabel(text("invoice.field.qty"), { exact: true }).fill("1");
  await adding.getByRole("button", { name: text("invoice.action.add_return_line"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: "Analysis" }).last()).toContainText(/600/);

  // 1200 less 400 paid and 600 returned: 200 still open.
  await openEntry(page, text("invoice.nav.receivables"));
  await expect(page.getByRole("row").filter({ hasText: issued.number })).toContainText(/200[.,]00/);

  // Settling the balance leaves neither debt nor a negative zero credit.
  await row.click();
  await page.getByRole("button", { name: text("invoice.action.record_payment"), exact: true }).click();
  await paying.getByLabel(text("invoice.field.paid_on"), { exact: true }).fill(today);
  await paying.getByLabel(text("invoice.field.amount"), { exact: true }).fill("200");
  await paying.getByRole("button", { name: text("invoice.action.record_payment"), exact: true }).click();
  await expect(valueBeside(page, text("invoice.field.open"))).toHaveText("₺0,00");
  await expect(valueBeside(page, text("invoice.field.credit"))).toHaveText("₺0,00");
});
