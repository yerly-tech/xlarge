import { expect, test, type Locator, type Page } from "@playwright/test";
import { namesTheSeller, taxNumber } from "./filing";
import { daysAfter, labels, openEntry, signIn, unique, workspaceToday } from "./session";

// A draft invoice opts in to posting on a chosen day (spec 196).

function formOf(screen: Locator, buttonName: string): Locator {
  return screen.getByRole("button", { name: buttonName, exact: true }).locator("xpath=ancestor::form[1]");
}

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

test("a draft invoice is set to post on a chosen day", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Autopost ${tag}`;
  const sku = `AUTO-${tag}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  await call("products.create", { sku, name: "Automatic visit", unit: "PCS" });
  const made = await call("invoice.create", { partner: partner.id, paymentDays: 30 });
  await call("invoice.add_line", {
    id: made.id,
    product: sku,
    qty: "1",
    unitPrice: "10",
    vatCode: "KDV20",
  });

  await openEntry(page, text("invoice.nav.invoices"));
  const screen = page.getByRole("main");
  await expect(
    screen.getByRole("heading", { level: 1, name: text("invoice.title.invoices"), exact: true }),
  ).toBeVisible();
  await screen.getByRole("cell", { name: customer, exact: true }).click();
  await expect(screen.getByRole("heading", { level: 1, name: customer, exact: true })).toBeVisible();

  const form = formOf(screen, text("invoice.action.set_autopost"));
  await form
    .getByRole("combobox", { name: text("invoice.field.auto_post"), exact: true })
    .selectOption({ label: text("invoice.autopost.at_date") });
  await form.getByLabel(text("invoice.field.post_on"), { exact: true }).fill(daysAfter(await workspaceToday(page, token), 30));
  await form.getByRole("button", { name: text("invoice.action.set_autopost"), exact: true }).click();
  await expect(
    form.getByRole("combobox", { name: text("invoice.field.auto_post"), exact: true }),
  ).toHaveValue("at_date");
});