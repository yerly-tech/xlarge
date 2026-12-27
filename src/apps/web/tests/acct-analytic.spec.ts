import { expect, test, type Page } from "@playwright/test";
import { namesTheSeller, saysWhyThereIsNoVat, taxNumber } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// turkish-on-purpose: the lira's hundredth, the unit these amounts are written in, is named in Turkish.
// Analytic accounts (spec 178). A plan and an account are added on their
// screen, the invoice takes the whole line, and the report shows the posted
// credit as negative kuruş.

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
test("an invoice line is distributed to an analytic account and the report shows the kuruş", async ({
  page,
}) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const stamp = unique();
  const plan = `P${stamp}`.slice(0, 16).toUpperCase();
  const account = `A${stamp}`.slice(0, 16).toUpperCase();
  const customer = `Analytic ${stamp}`;
  const sku = `AN-${stamp}`.slice(0, 24);
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  await saysWhyThereIsNoVat(call, partner.id);
  await call("products.create", { sku, name: "Analytic goods", unit: "PCS" });
  const draft = await call("invoice.create", { partner: partner.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    product: sku,
    qty: "1",
    unitPrice: "100",
    vatCode: "KDV0",
  });
  const invoice = await call("invoice.invoice", { id: draft.id });
  await call("invoice.issue", { id: draft.id, version: invoice.version });

  await openEntry(page, text("accounting.nav.analytic"));
  await expect(page.getByRole("heading", { name: text("accounting.title.analytic") })).toBeVisible();
  await page.getByRole("button", { name: text("accounting.action.add_plan"), exact: true }).click();
  const planning = page.getByRole("dialog");
  await planning.getByLabel(text("accounting.field.code")).fill(plan);
  await planning.getByLabel(text("accounting.field.name")).fill(`Plan ${plan}`);
  await planning.getByRole("button", { name: text("accounting.action.add_plan"), exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await page.getByRole("button", { name: text("accounting.action.add_analytic_account"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByRole("combobox", { name: text("accounting.field.plan") }).selectOption({ label: plan });
  await adding.getByLabel(text("accounting.field.code")).fill(account);
  await adding.getByLabel(text("accounting.field.name")).fill(`Account ${account}`);
  await adding.getByRole("button", { name: text("accounting.action.add_analytic_account"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: account })).toBeVisible();

  await openEntry(page, text("invoice.nav.invoices"));
  // A list with a state opens as a board. The customer is on the rows.
  await page.getByRole("button", { name: text("list.rows"), exact: true }).click();
  await page.getByRole("row").filter({ hasText: customer }).click();
  await expect(page.getByRole("heading", { name: text("invoice.title.analytic") })).toBeVisible();
  await page.getByRole("combobox", { name: text("accounting.field.analytic_account") }).selectOption({ label: account });
  await page.getByLabel(text("accounting.field.base_kurus"), { exact: true }).fill("10000");
  const distributed = page.waitForResponse((response) =>
    response.url().endsWith("/api/v1/action") &&
    response.request().postDataJSON()?.action?.name === "accounting.set_distribution",
  );
  await page.getByRole("button", { name: text("accounting.action.distribute"), exact: true }).click();

  expect((await distributed).ok()).toBeTruthy();
  await openEntry(page, text("accounting.nav.profiles"));
  await page.getByRole("button", { name: text("accounting.action.post"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();

  await expect(page.getByRole("heading", { level: 1, name: text("accounting.title.entries"), exact: true })).toBeVisible();
  await openEntry(page, text("accounting.nav.analytic_report"));
  await expect(page.getByRole("heading", { name: text("accounting.title.analytic_report") })).toBeVisible();
  // turkish-on-purpose: the lira's hundredth, the unit these amounts are written in, is named in Turkish.
  // A 100 lira sale is a credit, so the portion is −10.000 kuruş.
  const row = page.getByRole("row").filter({ hasText: account });
  await expect(row).toContainText("-10.000");
});