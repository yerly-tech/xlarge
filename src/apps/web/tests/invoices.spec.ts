import { expect, test, type Page } from "@playwright/test";
import { namesTheSeller, saysWhyThereIsNoVat, taxNumber } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// Invoices (spec 020). Every label comes from the dictionary the server sends.
// The numbering, the freeze, the rate of a foreign-currency invoice and the
// export profile are proved in `invoice`'s tests; here a person writes an
// invoice by hand, issues it, and finds it on the list by its number.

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

test("an invoice is written by hand, issued with its number, and found on the list", { tag: "@path" }, async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Customer ${tag}`;
  const sku = `VISIT-${tag}`;
  await namesTheSeller(call);
  await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  await call("products.create", { sku, name: "Sampling visit", unit: "PCS" });

  await openEntry(page, text("invoice.nav.invoices"));
  await page.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  const starting = page.getByRole("dialog");
  await starting.getByRole("combobox", { name: text("invoice.field.customer") }).selectOption({ label: customer });
  await starting.getByLabel(text("invoice.field.payment_days"), { exact: true }).fill("30");
  await starting.getByRole("button", { name: text("invoice.action.new"), exact: true }).click();
  await expect(page.getByRole("heading", { name: customer })).toBeVisible();

  await page.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByRole("combobox", { name: text("invoice.field.product") }).selectOption({ label: sku });
  await adding.getByLabel(text("invoice.field.qty"), { exact: true }).fill("2");
  await adding.getByLabel(text("invoice.field.unit_price"), { exact: true }).fill("750");
  await adding.getByRole("combobox", { name: text("invoice.field.vat_code") }).selectOption({ label: "KDV20" });
  await adding.getByRole("button", { name: text("invoice.action.add_line"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: sku })).toContainText(/1[.,]?500/);

  // Issued after saying so: e-Archive, three letters, the year, nine digits.
  await page.getByRole("button", { name: text("invoice.action.issue"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  const number = page.getByRole("definition").filter({ hasText: /^EAR\d{13}$/ });
  await expect(number).toBeVisible();
  const issued = (await number.textContent())?.trim() ?? "";
  await expect(
    page.getByRole("definition").getByText(text("invoice.state.issued"), { exact: true }),
  ).toBeVisible();
  // Issued, it downloads as the printed PDF and as the UBL-TR file.
  const downloads: [string, string, string][] = [
    ["invoice.action.download_pdf", "invoice.sheet", "application/pdf"],
    ["invoice.action.download_ubl", "invoice.ubl", "application/xml; charset=utf-8"],
    ["invoice.action.download_peppol", "invoice.peppol", "application/xml; charset=utf-8"],
    ["invoice.action.download_cii", "invoice.cii", "application/xml; charset=utf-8"],
    ["invoice.action.download_xrechnung_ubl", "invoice.xrechnung_ubl", "application/xml; charset=utf-8"],
    ["invoice.action.download_xrechnung_cii", "invoice.xrechnung_cii", "application/xml; charset=utf-8"],
    ["invoice.action.download_facturx", "invoice.facturx", "application/xml; charset=utf-8"],
  ];
  for (const [button, surface, type] of downloads) {
    const answered = page.waitForResponse((response) => response.url().includes(`/api/v1/export/${surface}`));
    const saving = page.waitForEvent("download");
    await page.getByRole("button", { name: text(button), exact: true }).click();
    const file = await answered;
    expect(file.status(), `${surface}: ${await file.text()}`).toBe(200);
    expect(file.headers()["content-type"]).toBe(type);
    // A download the browser began, under the server's name. This machine's
    // headless browser refuses to write one (the path, not the page), so the
    // walk reads the export's answer above, as `report-requests` does.
    expect((await saving).suggestedFilename()).toMatch(surface === "invoice.sheet" ? /\.pdf$/ : /\.xml$/);
  }
  await expect(page.getByRole("button", { name: text("invoice.action.add_line"), exact: true })).toHaveCount(0);

  // An issued invoice sends itself by post (spec 192, group E): the form asks
  // for the PDF and the address, and the dispatch table is on the screen.
  await page.getByRole("button", { name: text("invoice.action.send_by_post"), exact: true }).click();
  const posting = page.getByRole("dialog");
  await expect(posting.getByLabel(text("documents.field.post_file"), { exact: true })).toBeVisible();
  await expect(posting.getByLabel(text("documents.field.post_city"), { exact: true })).toBeVisible();
  await expect(
    posting.getByRole("button", { name: text("invoice.action.send_by_post"), exact: true }),
  ).toBeVisible();
  await posting.getByRole("button", { name: text("action.cancel"), exact: true }).click();

  // A local comma could mean thousands. Ask before booking a payment.
  const pay = text("invoice.action.record_payment");
  await page.getByRole("button", { name: pay, exact: true }).click();
  const payment = page.getByRole("dialog");
  await payment.getByLabel(text("invoice.field.paid_on"), { exact: true }).fill(new Date().toISOString().slice(0, 10));
  const amount = payment.getByLabel(text("invoice.field.amount"), { exact: true });
  await amount.fill("1,500");
  await payment.getByRole("button", { name: pay, exact: true }).click();
  await expect(amount).toHaveAccessibleDescription(/1,50.*1500/);
  await payment.getByRole("button", { name: text("action.cancel"), exact: true }).click();

  await openEntry(page, text("invoice.nav.invoices"));
  await page.getByRole("combobox", { name: text("invoice.field.state") }).selectOption({
    label: text("invoice.state.issued"),
  });
  await page.getByRole("button", { name: text("invoice.action.filter"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: issued })).toContainText(customer);
});

test("an issued lira invoice shows the TR payment QR", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const customer = `QR Customer ${unique()}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  await call("invoice.set_identity", { legalName: "ACME", taxNumber: "1234567890", city: "ANKARA" });
  const draft = await call("invoice.create", { partner: partner.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    description: "Analysis",
    qty: "1",
    unitPrice: "100",
    vatCode: "KDV20",
  });
  const now = await call("invoice.invoice", { id: draft.id });
  expect(now.emvQr).toBeUndefined();
  const issued = await call("invoice.issue", { id: draft.id, version: now.version });
  const shown = await call("invoice.invoice", { id: draft.id });
  expect(String(shown.emvQr)).toContain("<svg");
  const peppol = await call("invoice.peppol", { id: draft.id });
  expect(String(peppol.printed.xml)).toContain("urn:fdc:peppol.eu:2017:poacc:billing:3.0");
  const facturx = await call("invoice.facturx_pdf", { id: draft.id });
  expect(String(facturx.pdf).startsWith("JVBER")).toBe(true);

  for (const [width, height] of [
    [390, 844],
    [1280, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openEntry(page, text("invoice.nav.invoices"));
    await page.getByRole("row").filter({ hasText: issued.number }).click();
    const qr = page.getByRole("img", { name: text("invoice.qr.emv") });
    await expect(qr).toBeVisible();
    await expect(qr).toHaveAttribute("src", /svg/);
  }
});

test("a dollar invoice keeps its own currency on the list, its card and its payment", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const customer = `Dollar Customer ${unique()}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  await saysWhyThereIsNoVat(call, partner.id);
  const draft = await call("invoice.create", {
    partner: partner.id,
    currency: "USD",
    paymentDays: "30",
  });
  await call("invoice.add_line", {
    id: draft.id,
    description: "Analysis",
    qty: "1",
    unitPrice: "1000",
    vatCode: "KDV0",
  });
  const now = await call("invoice.invoice", { id: draft.id });
  const issued = await call("invoice.issue", {
    id: draft.id,
    version: now.version,
    rate: "40.1234",
  });
  // The payment uses the latest published rate on or before its day.
  // The rate entered on the invoice belongs only to that invoice.
  const paymentDay = new Date();
  const today = paymentDay.toISOString().slice(0, 10);
  paymentDay.setUTCDate(paymentDay.getUTCDate() - 1);
  await call("currency.set_rate", {
    currency: "USD",
    day: paymentDay.toISOString().slice(0, 10),
    rate: "40.1234",
  });
  await call("invoice.record_payment", {
    id: draft.id,
    paidOn: today,
    amount: "250",
    method: "transfer",
    reference: "USD part",
  });

  // A figure in dollars is shown in dollars: the workspace's lira is neither
  // its symbol nor its places. The list, the card and the payment all say so.
  const dollar = /1\.000,00/;
  const code = /\$|USD/;
  for (const [width, height] of [
    [390, 844],
    [1280, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openEntry(page, text("invoice.nav.receivables"));
    const row = page.getByRole("row").filter({ hasText: issued.number });
    await expect(row).toContainText(dollar);
    await expect(row).toContainText(code);
    await expect(row).not.toContainText("₺");
    await row.click();

    await expect(page.getByRole("heading", { name: customer })).toBeVisible();
    const card = page.getByRole("definition").filter({ hasText: dollar });
    await expect(card.first()).toBeVisible();
    await expect(card.first()).toContainText(code);
    await expect(page.getByRole("main")).not.toContainText("₺");

    await page.getByRole("row").filter({ hasText: "USD part" }).click();
    await expect(page.getByRole("heading", { name: text("invoice.title.payment") })).toBeVisible();
    const paid = page.getByRole("definition").filter({ hasText: /250,00/ });
    await expect(paid.first()).toBeVisible();
    await expect(paid.first()).toContainText(code);
    await expect(page.getByRole("main")).not.toContainText("₺");
  }
});

test("the e-despatch switch ships off and the screen says nothing is sent", async ({ page }) => {
  test.setTimeout(90_000);
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const name = `Despatch ${unique()}`;
  await call("partners.create", { name, kind: "customer" });
  for (const [width, height] of [
    [390, 844],
    [1280, 800],
  ] as const) {
    await page.setViewportSize({ width, height });
    await openEntry(page, text("invoice.nav.identity"));
    await expect(page.getByRole("heading", { name: text("invoice.title.identity") }).first()).toBeVisible();
    await expect(page.getByText(text("invoice.e_despatch_hint"))).toBeVisible();
    await expect(page.getByText("EIR", { exact: true })).toBeVisible();
    await openEntry(page, text("partners.nav.partners"));
    await page.getByRole("row").filter({ hasText: name }).click();
    await expect(page.getByText(text("invoice.e_despatch_partner_hint"))).toBeVisible();
  }
});
