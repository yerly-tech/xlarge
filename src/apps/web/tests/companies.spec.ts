import { expect, test, type Page } from "@playwright/test";
import { namesTheSeller, taxNumber } from "./filing";
import { DEVELOPER_EMAIL, DEVELOPER_PASSWORD, labels, openEntry, signIn, unique } from "./session";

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
  await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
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

test.describe("Balance sheet", () => {
  let token: string;
  let page: Page;
  let other: Page;
  let south: string;
  let north: string;

  test.beforeAll(async ({ browser }) => {
    const stamp = unique();
    south = `south${stamp}`;
    north = `north${stamp}`;
    const page = await browser.newPage();
    const signed = await page.request.post("/api/v1/action", {
      data: { surfaceId: "", action: "auth.sign_in", context: { email: DEVELOPER_EMAIL, password: DEVELOPER_PASSWORD } },
    });
    expect(signed.ok()).toBeTruthy();
    token = (await signed.json()).token;
    const call = await caller(page, token);
    for (const id of [south, north]) await call("identity.add_company", { id, name: id });
    await call("shell.set_company", { company: south });
    await call("accounting.balance_sheet", { firstMonth: "07" });
    const debitAccount = `100.${stamp.slice(-6)}`;
    const creditAccount = `500.${stamp.slice(-6)}`;
    await call("accounting.add_account", { code: debitAccount, name: south, kind: "asset" });
    await call("accounting.add_account", { code: creditAccount, name: north, kind: "equity" });
    await call("accounting.add_simple_entry", {
      description: south, day: "2025-07-01", yearEnd: "opening", debitAccount, creditAccount, amount: "123.45",
    });
    await page.close();
  });

  test.beforeAll(async ({ browser }) => {
    const context = await browser.newContext();
    page = await context.newPage();
    // Share the session just as a duplicated tab does.
    await context.addInitScript((session) => sessionStorage.setItem("xlarge.session", session), token);
    other = await context.newPage();

    await Promise.all([page.goto("/"), other.goto("/")]);
    await Promise.all([page, other].map((tab) => tab.locator("main h1").waitFor()));
  });

  test.afterAll(async () => page?.context().close());

  test("Show keeps the sheet's company and refreshes the opening warning", async () => {
    const call = await caller(page, token);
    const text = await labels(page);
    await openEntry(page, text("accounting.nav.balance_sheet"), text);
    const month = page.getByRole("combobox", { name: text("accounting.field.first_month"), exact: true });
    await expect(month).toHaveValue("07");
    const warning = page.getByText(text("accounting.correct_opening"), { exact: false }).filter({ hasText: south });
    await expect(warning).toBeVisible();

    const company = other.getByRole("combobox", { name: text("shell.company"), exact: true });
    await expect(company).toHaveValue(south);
    const switched = other.waitForResponse((r) => !!r.request().postData()?.includes("shell.set_company") && r.ok());
    await company.selectOption(north);
    await switched;
    await openEntry(other, text("accounting.nav.balance_sheet"));
    await expect(other.getByLabel(text("accounting.field.first_month"), { exact: true })).toHaveValue("01");

    const show = async (day: string, edit?: string) => {
      await page.getByLabel(text("accounting.field.at"), { exact: true }).fill(day);
      const response = page.waitForResponse((r) => r.request().postDataJSON()?.action?.name === "accounting.balance_sheet");
      await page.getByRole("button", { name: text("accounting.action.show_sheet"), exact: true }).click();
      const answer = await response;
      expect(answer.ok()).toBeTruthy();
      const sent = answer.request().postDataJSON().action.context;
      expect(sent.company).toBe(south);
      expect(sent.firstMonth).toBe(edit);
    };
    await show("2025-06-30");
    await expect(warning).toHaveCount(0);
    await month.selectOption("01");
    await show("2025-07-01", "01");
    await expect(warning).toBeVisible();
    await month.selectOption("04");
    await show("2025-07-01", "04");
    await show("2025-07-01");
    expect((await call("accounting.balance_sheet", { company: south })).firstMonth).toBe("04");
    expect((await call("accounting.balance_sheet", { company: north })).firstMonth).toBe("01");
  });
});

test("the income statement's first day follows the last one until somebody types it", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const id = `july${unique()}`;
  await call("identity.add_company", { id, name: id });
  await call("shell.set_company", { company: id });
  await call("accounting.balance_sheet", { company: id, firstMonth: "07" });
  const now = (await call("accounting.income_statement", {})).from as string;
  expect(now).toMatch(/-07-01$/);
  await page.reload();

  const title = page.getByRole("heading", { level: 1, name: text("accounting.title.income_statement") });
  const first = page.getByLabel(text("accounting.field.first_day"), { exact: true });
  const last = page.getByLabel(text("accounting.field.last_day"), { exact: true });
  const show = async (day: string) => {
    await last.fill(day);
    const response = page.waitForResponse((r) => r.request().postDataJSON()?.action?.name === "accounting.income_statement");
    await page.getByRole("button", { name: text("accounting.action.show"), exact: true }).click();
    const answer = await response;
    expect(answer.ok()).toBeTruthy();
    return answer.request().postDataJSON().action.context.from;
  };
  await openEntry(page, text("accounting.nav.income_statement"), text);
  await expect(title).toBeVisible();
  await expect(first).toHaveValue(now);

  // Back, forward, back again, and with no last day at all.
  for (const [day, start] of [
    ["2026-03-31", "2025-07-01"],
    ["2026-08-31", "2026-07-01"],
    ["2026-06-30", "2025-07-01"],
    ["", now],
  ] as const) {
    expect(await show(day), day).toBeUndefined();
    await expect(first).toHaveValue(start);
  }

  // A day somebody typed stays, and is sent, until they empty it.
  await first.fill("2026-02-01");
  for (const day of ["2026-08-31", "2026-03-31"]) {
    expect(await show(day)).toBe("2026-02-01");
    await expect(first).toHaveValue("2026-02-01");
  }
  await first.fill("");
  expect(await show("2026-03-31")).toBeUndefined();
  await expect(first).toHaveValue("2025-07-01");

  // A screen opened again starts anew.
  await first.fill("2026-02-01");
  await show("2026-08-31");
  await openEntry(page, text("accounting.nav.trial_balance"), text);
  await expect(page.getByRole("heading", { level: 1, name: text("accounting.title.trial_balance") })).toBeVisible();
  await openEntry(page, text("accounting.nav.income_statement"), text);
  await expect(title).toBeVisible();
  await expect(first).toHaveValue(now);
  expect(await show("2026-03-31")).toBeUndefined();
  await expect(first).toHaveValue("2025-07-01");
});
