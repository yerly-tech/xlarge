import { expect, test, type Page } from "@playwright/test";
import { TAX_NUMBER, namesTheSeller } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// Banks and cheques (spec 028). Every label comes from the dictionary the
// server sends. That a line is kept once, suggested only within its currency
// and matched only once is proved in `bank`'s tests; here a person finds a
// statement line, sees the invoice it pays suggested on its screen, matches
// it, and the customer's statement shows the payment once the run has posted.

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

/** A Turkish IBAN of its own for each run: its mod-97 check digits worked out. */
function anIban(): string {
  const account = String(Date.now()).padStart(16, "0").slice(-16);
  const bban = `00010${"0"}${account}`;
  const digits = `${bban}TR00`.replace(/[A-Z]/g, (letter) => String(letter.charCodeAt(0) - 55));
  const check = 98n - (BigInt(digits) % 97n);
  return `TR${String(check).padStart(2, "0")}${bban}`;
}

test("a bank account opens on its detail screen", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const name = `Main ${unique()}`;
  await call("bank.add_account", {
    name,
    bank: "Ziraat",
    iban: anIban(),
    ledgerAccount: "102",
  });

  await openEntry(page, text("bank.nav.accounts"));
  const main = page.getByRole("main");
  await main.getByRole("row").filter({ hasText: name }).click();
  await expect(main.getByRole("heading", { name, level: 1, exact: true })).toBeVisible();
  await expect(main).toContainText(name);
});

test("a statement line matched to its invoice is posted and on the customer's statement", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const customer = `Bank Customer ${unique()}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: TAX_NUMBER });
  const draft = await call("invoice.create", { partner: partner.id });
  await call("invoice.add_line", {
    id: draft.id,
    description: "Analysis",
    qty: "1",
    unitPrice: "1000",
    vatCode: "KDV20",
  });
  const now = await call("invoice.invoice", { id: draft.id });
  const issued = await call("invoice.issue", { id: draft.id, version: now.version });
  const account = await call("bank.add_account", {
    name: `Main ${unique()}`,
    bank: "Ziraat",
    iban: anIban(),
    ledgerAccount: "102",
  });
  const bankId = `B-${unique()}`;
  const line = await call("bank.add_line", {
    account: account.id,
    bankId,
    day: new Date().toISOString().slice(0, 10),
    amount: "1200",
    counterparty: customer,
  });

  // The line on the bank's list, and the invoice it pays suggested on its screen.
  await openEntry(page, text("bank.nav.lines"));
  const row = page.getByRole("row").filter({ hasText: customer });
  await expect(row).toContainText(/1[.,]?200/);
  await row.click();
  await expect(page.getByRole("row").filter({ hasText: issued.number })).toContainText(customer);

  await call("bank.confirm", { id: line.id, version: line.version, invoice: draft.id });
  await call("accounting.post", {});
  const statement = await call("accounting.partner_statement", { id: partner.id });
  const rows = statement.rows as Array<{ kind: string; credit: string; balance: string }>;
  expect(rows.some((r) => r.kind === "movement" && Number(r.credit) === 1200)).toBeTruthy();
  expect(Number(rows.find((r) => r.kind === "closing")?.balance)).toBe(0);

  await openEntry(page, text("bank.nav.lines"));
  // Matched, it leaves the list of open lines.
  await expect(page.getByRole("row").filter({ hasText: customer })).toHaveCount(0);
});


test("a prenumbered batch prints in order with the account's leaf layout", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const name = `Cheques ${unique()}`;
  const account = await call("bank.add_account", {
    name,
    bank: "Ziraat",
    iban: anIban(),
    ledgerAccount: "102",
  });
  const partner = await call("partners.create", { name: `Payee ${unique()}`, kind: "supplier" });
  for (const amount of ["100", "200"]) {
    await call("bank.add_cheque", {
      kind: "issued",
      partner: partner.id,
      bank: "Ziraat",
      account: account.id,
      number: "",
      amount,
      dueOn: "2026-12-01",
      note: "Batch memo",
    });
  }

  await openEntry(page, text("bank.nav.accounts"));
  await page.getByRole("main").getByRole("row").filter({ hasText: name }).click();
  await page.getByRole("button", { name: text("bank.action.cheque_settings"), exact: true }).click();
  const settings = page.getByRole("dialog", { name: text("bank.action.cheque_settings") });
  await settings.getByLabel(text("bank.field.prenumbered_cheques"), { exact: true }).check();
  await settings.getByLabel(text("bank.field.next_cheque_number"), { exact: true }).fill("500");
  await settings.getByLabel(text("bank.field.cheque_date_top"), { exact: true }).fill("12");
  await settings.getByLabel(text("bank.field.cheque_date_left"), { exact: true }).fill("145");
  await settings.getByLabel(text("bank.field.cheque_print_stub"), { exact: true }).check();
  const saved = page.waitForResponse(
    (response) =>
      response.url().endsWith("/api/v1/action") &&
      response.request().postDataJSON()?.action?.name === "bank.change_cheque_settings",
  );
  await settings.getByRole("button", { name: text("action.save"), exact: true }).click();
  const savedResponse = await saved;
  expect(savedResponse.ok(), await savedResponse.text()).toBeTruthy();
  await expect(settings).toHaveCount(0);

  await page.getByRole("button", { name: text("bank.action.cheque_book"), exact: true }).click();
  await page.getByRole("button", { name: text("bank.action.print_prenumbered"), exact: true }).click();
  const printing = page.getByRole("dialog", { name: text("bank.action.print_prenumbered") });
  await printing.getByLabel(text("bank.field.first_cheque_number"), { exact: true }).fill("00500");
  await printing.getByRole("button", { name: text("bank.action.print_prenumbered"), exact: true }).click();
  await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();

  const leaves = page.locator("[data-cheque-leaf]");
  await expect(leaves).toHaveCount(2);
  await expect(leaves.nth(0).locator("[data-cheque-number]")).toHaveText("00500");
  await expect(leaves.nth(1).locator("[data-cheque-number]")).toHaveText("00501");
  await expect(leaves.nth(0).locator("[data-cheque-date]")).toHaveAttribute(
    "style",
    /top:\s*12mm;\s*left:\s*145mm/,
  );
  await expect(leaves.nth(0).locator("[data-cheque-memo]")).toHaveText("Batch memo");
  await expect(page.locator("[data-cheque-stub]")).toHaveCount(2);
});
