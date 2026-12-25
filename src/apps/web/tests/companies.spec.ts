import { expect, test, type Page } from "@playwright/test";
import { TAX_NUMBER, namesTheSeller } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// Companies (spec 189). The owner adds company B, switches to it, and issues
// an invoice there. Switching the header back to the first company does not
// hide that invoice: the wall is the companies the person belongs to, and
// adding a company keeps the owner in both. A person who belongs only to the
// first company is proved in the module tests. The door has no action that
// puts a second person in one company, so this walk does not pretend the
// header switch is that wall. The runner launches Chromium; this file does not.
// It runs with the company switcher, after every other walk: a second company
// ends the rule that a person with no membership still sees the only company.

async function caller(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    const refused = response.ok() ? "" : await response.text();
    expect(response.ok(), `${action}: ${refused}`).toBeTruthy();
    return response.json();
  };
}

test("an invoice issued in company B stays visible to its owner after switching back", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const stamp = unique();
  const id = `b${stamp}`;
  const called = `Branch ${stamp}`;
  const customer = `Branch customer ${stamp}`;
  const sku = `BRANCH-${stamp}`;

  const added = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: {
      surfaceId: "",
      action: "identity.add_company",
      context: { id, name: called },
    },
  });
  const refused = added.ok() ? "" : await added.text();
  expect(added.ok(), refused).toBeTruthy();

  const company = page.getByRole("combobox", { name: text("shell.company"), exact: true });
  await page.reload();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await expect(company).toBeVisible();

  const choose = async (value: string) => {
    if ((await company.inputValue()) === value) return;
    const saved = page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        (response.request().postData() ?? "").includes("shell.set_company") &&
        response.ok(),
    );
    await company.selectOption({ value });
    await saved;
    await expect(company).toHaveValue(value);
  };

  await choose(id);
  const working = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "shell.describe", context: {} },
  });
  const denied = working.ok() ? "" : await working.text();
  expect(working.ok(), denied).toBeTruthy();
  const there = (await working.json()) as { currentCompany?: string };
  expect(there.currentCompany).toBe(id);

  await namesTheSeller(call);
  await call("partners.create", { name: customer, kind: "customer", taxNumber: TAX_NUMBER });
  await call("products.create", { sku, name: "Branch visit", unit: "PCS" });

  await openEntry(page, text("invoice.nav.invoices"));
  const screen = page.getByRole("main");
  await expect(
    screen.getByRole("heading", { level: 1, name: text("invoice.title.invoices"), exact: true }),
  ).toBeVisible();
  await screen.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  const starting = page.getByRole("dialog", { name: text("invoice.action.new"), exact: true });
  await starting
    .getByRole("combobox", { name: text("invoice.field.customer"), exact: true })
    .selectOption({ label: customer });
  await starting.getByLabel(text("invoice.field.payment_days"), { exact: true }).fill("30");
  await starting.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  await expect(screen.getByRole("heading", { level: 1, name: customer, exact: true })).toBeVisible();

  await screen.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  const adding = page.getByRole("dialog", { name: text("invoice.action.add_line"), exact: true });
  await adding
    .getByRole("combobox", { name: text("invoice.field.product"), exact: true })
    .selectOption({ label: sku });
  await adding.getByLabel(text("invoice.field.qty"), { exact: true }).fill("1");
  await adding.getByLabel(text("invoice.field.unit_price"), { exact: true }).fill("100");
  await adding
    .getByRole("combobox", { name: text("invoice.field.vat_code"), exact: true })
    .selectOption({ label: "KDV20" });
  await adding.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  await expect(screen.getByRole("row").filter({ hasText: sku })).toBeVisible();

  await screen.getByRole("button", { name: text("invoice.action.issue"), exact: true }).click();
  await screen
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
  const number = screen.getByRole("definition").filter({ hasText: /^EAR\d{13}$/ });
  await expect(number).toBeVisible();
  const issued = (await number.textContent())?.trim() ?? "";

  await choose("the");
  const back = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "shell.describe", context: {} },
  });
  const homeDenied = back.ok() ? "" : await back.text();
  expect(back.ok(), homeDenied).toBeTruthy();
  const home = (await back.json()) as { currentCompany?: string };
  expect(home.currentCompany).toBe("the");

  await openEntry(page, text("invoice.nav.invoices"));
  await expect(
    screen.getByRole("heading", { level: 1, name: text("invoice.title.invoices"), exact: true }),
  ).toBeVisible();
  await screen.getByRole("combobox", { name: text("invoice.field.state"), exact: true }).selectOption({
    label: text("invoice.state.issued"),
  });
  await screen.getByRole("button", { name: text("invoice.action.filter"), exact: true }).click();
  // The owner is a member of both companies, so the list still shows the invoice.
  await expect(screen.getByRole("row").filter({ hasText: customer })).toContainText(issued);
});
