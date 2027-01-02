import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// The ledger's statements (spec 027). Every label comes from the dictionary
// the server sends. That they are worked out from the journal, balance and
// close at a partner's balance is proved in `accounting`'s tests; here a
// person writes an entry, opens the four statements, and takes each away as
// a spreadsheet and a printed page.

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

test("the four statements render and are taken away as XLSX and PDF", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const partner = await call("partners.create", { name: `Ledger Customer ${unique()}`, kind: "customer" });
  await call("accounting.add_simple_entry", {
    description: "Opening cash",
    debitAccount: "100",
    creditAccount: "500",
    amount: "250",
  });
  await call("accounting.add_simple_entry", {
    description: "Billed by hand",
    debitAccount: "120",
    creditAccount: "600",
    amount: "90",
    partner: partner.id,
  });
  const walked = `Walked amount ${unique()}`;
  await call("accounting.add_simple_entry", {
    description: walked,
    debitAccount: "100",
    creditAccount: "500",
    amount: "1234.50",
  });

  // The journal is money, so its amount keeps the currency's two places at
  // both widths, whatever the decimal's own text form dropped.
  for (const [width, height] of [
    [390, 844],
    [1280, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openEntry(page, text("accounting.nav.entries"));
    await expect(page.getByRole("heading", { name: text("accounting.title.entries") }).first()).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: walked })).toContainText("1.234,50");
  }

  await openEntry(page, text("accounting.nav.trial_balance"));
  await expect(page.getByRole("heading", { name: text("accounting.title.trial_balance") }).first()).toBeVisible();
  await expect(page.getByRole("row").filter({ hasText: "500" }).first()).toBeVisible();

  await openEntry(page, text("accounting.nav.balance_sheet"));
  await expect(page.getByRole("heading", { name: text("accounting.title.balance_sheet") }).first()).toBeVisible();

  await openEntry(page, text("accounting.nav.income_statement"));
  await expect(page.getByRole("heading", { name: text("accounting.title.income_statement") }).first()).toBeVisible();

  await openEntry(page, text("accounting.nav.partner_statement"));
  await expect(page.getByRole("heading", { name: text("accounting.title.partner_statement") }).first()).toBeVisible();

  for (const surface of [
    "accounting.trial_balance",
    "accounting.balance_sheet",
    "accounting.income_statement",
    "accounting.partner_statement",
  ]) {
    for (const [shape, type] of [
      ["xlsx", "spreadsheetml"],
      ["pdf", "application/pdf"],
    ]) {
      const file = await page.request.get(`/api/v1/export/${surface}?shape=${shape}&language=en`, {
        headers: { authorization: `Bearer ${token}` },
      });
      expect(file.ok(), `${surface} ${shape}: ${file.status()}`).toBeTruthy();
      expect(file.headers()["content-type"]).toContain(type);
      expect((await file.body()).length).toBeGreaterThan(100);
    }
  }
});

test("a journal amount shows the currency's places, not the decimal's text form", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const stamp = unique();
  const cases = [
    { description: `Currency places 1234.50 ${stamp}`, amount: "1234.50", shown: "1.234,50" },
    { description: `Currency places 1234 ${stamp}`, amount: "1234", shown: "1.234,00" },
    { description: `Currency places 0.05 ${stamp}`, amount: "0.05", shown: "0,05" },
  ];
  for (const one of cases) {
    await call("accounting.add_simple_entry", {
      description: one.description,
      debitAccount: "100",
      creditAccount: "500",
      amount: one.amount,
    });
  }

  for (const [width, height] of [
    [390, 844],
    [1280, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openEntry(page, text("accounting.nav.entries"));
    await expect(page.getByRole("heading", { name: text("accounting.title.entries") }).first()).toBeVisible();
    for (const one of cases) {
      await expect(page.getByRole("row").filter({ hasText: one.description })).toContainText(one.shown);
    }
  }
});

test("the trial balance says who makes the e-Defter file", async ({ page }) => {
  test.setTimeout(90_000);
  await signIn(page);
  const text = await labels(page);
  for (const [width, height] of [
    [390, 844],
    [1280, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openEntry(page, text("accounting.nav.trial_balance"));
    await expect(page.getByText(text("accounting.edefter_is_enterprise"))).toBeVisible();
  }
});

// The journal's filter stands before its list, so its header never stands aside
// for the empty state. Without the filter the list is the screen's first block,
// and the header has to know when the list stops offering the button itself.
test("an empty journal offers a new entry once, while a search runs and after it failed", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await page.route("**/api/v1/action", async (route) => {
    if (route.request().postDataJSON()?.action?.name !== "screen:accounting.entries") return route.continue();
    const response = await route.fetch();
    type Part = { id: string; children?: string[] };
    const messages = (await response.json()) as Record<string, { components?: Part[] }>[];
    for (const body of messages.flatMap((message) => Object.values(message))) {
      if (!Array.isArray(body?.components)) continue;
      body.components = body.components
        .filter((part) => part.id !== "filter" && part.id !== "ledger")
        .map((part) => (part.children ? { ...part, children: part.children.filter((id) => id !== "filter") } : part));
    }
    await route.fulfill({ response, json: messages });
  });
  await openEntry(page, text("accounting.nav.entries"));
  await expect(page.getByRole("heading", { name: text("accounting.title.entries") }).first()).toBeVisible();
  const add = page.getByRole("button", { name: text("accounting.action.add_entry"), exact: true });
  const empty = page.getByText(text("list.empty"), { exact: true });
  const box = page.getByRole("searchbox", { name: text("list.search") });
  await box.fill(`nothing ${unique()}`);
  await expect(empty).toBeVisible();
  await expect(add).toHaveCount(1);

  const held = `held ${unique()}`;
  let fail = () => {};
  const failing = new Promise<void>((resolve) => (fail = resolve));
  await page.route("**/api/v1/action", async (route) => {
    if (!route.request().postData()?.includes(held)) return route.fallback();
    await failing;
    await route.abort("timedout");
  });
  await box.fill(held);
  await expect(page.getByText(text("list.looking"), { exact: true })).toBeVisible();
  await expect(empty).toHaveCount(0);
  await expect(add).toHaveCount(1);
  fail();
  await expect(page.getByText(text("list.could_not_ask"), { exact: true })).toBeVisible();
  await expect(add).toHaveCount(1);
});
