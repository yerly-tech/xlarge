import { expect, test, type Page } from "@playwright/test";
import { TAX_NUMBER, namesTheSeller } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// A debit note on an issued sale, dated by the person (spec 196).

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

test("an issued sale takes a debit note on a chosen day", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Debit ${tag}`;
  const sku = `DEBIT-${tag}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: TAX_NUMBER });
  await call("products.create", { sku, name: "Debit visit", unit: "PCS" });
  const made = await call("invoice.create", { partner: partner.id, paymentDays: 30 });
  await call("invoice.add_line", {
    id: made.id,
    product: sku,
    qty: "1",
    unitPrice: "40",
    vatCode: "KDV20",
  });
  const draft = await call("invoice.invoice", { id: made.id });
  await call("invoice.issue", { id: made.id, version: draft.version });

  await openEntry(page, text("invoice.nav.invoices"));
  const screen = page.getByRole("main");
  await expect(
    screen.getByRole("heading", { level: 1, name: text("invoice.title.invoices"), exact: true }),
  ).toBeVisible();
  await screen.getByRole("cell", { name: customer, exact: true }).click();
  await expect(screen.getByRole("heading", { level: 1, name: customer, exact: true })).toBeVisible();
  await screen.getByRole("button", { name: text("invoice.action.debit_note"), exact: true }).click();
  const dialog = page.getByRole("dialog", { name: text("invoice.action.debit_note"), exact: true });
  await dialog.getByLabel(text("invoice.field.debit_on"), { exact: true }).fill("2026-11-01");
  await dialog.getByLabel(text("invoice.field.note"), { exact: true }).fill(`Difference ${tag}`);
  const saved = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      (response.request().postData() ?? "").includes("invoice.debit_note"),
  );
  await dialog.getByRole("button", { name: text("invoice.action.debit_note"), exact: true }).click();
  const response = await saved;
  expect(response.ok(), await response.text()).toBeTruthy();
  const body = await response.json();
  expect(body.number).toMatch(/^DBT2026\d{9}$/);
  expect(body.issuedOn).toBe("2026-11-01");
  await expect(dialog).toBeHidden();
});
