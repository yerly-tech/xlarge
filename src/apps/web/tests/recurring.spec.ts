import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_EMAIL, labels, openEntry, showFullMenu, signIn, unique, workspaceToday } from "./session";

// Subscriptions, a salesperson's month and the customer's answer in the portal
// (spec 018). Every label comes from the dictionary the server sends. That a
// code decides a quote once, locks after five wrong tries and is not sent too
// often is proved in `customer_portal`'s tests, through a portal session.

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

test("a subscription is started and writes its next order now", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const customer = `Abone ${tag}`;
  const sku = `CARE-${tag}`;
  await call("partners.create", { name: customer, kind: "customer" });
  await call("products.create", { sku, name: "Monthly sampling", unit: "PCS", kind: "service" });

  await openEntry(page, text("sales.nav.subscriptions"));
  await page.getByRole("button", { name: text("sales.action.new_subscription"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("combobox", { name: text("sales.field.partner") }).selectOption({ label: customer });
  await dialog.getByRole("combobox", { name: text("sales.field.product") }).selectOption({ label: sku });
  await dialog.getByLabel(text("sales.field.qty"), { exact: true }).fill("2");
  await dialog.getByLabel(text("sales.field.unit_price"), { exact: true }).fill("500");
  await dialog.getByRole("combobox", { name: text("sales.field.vat") }).selectOption({ label: "KDV20" });
  await dialog.getByRole("button", { name: text("sales.action.new_subscription"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /^ABO-\d{4}-\d{4}\b/ })).toBeVisible();

  // Started after saying so, and its next order written now: a draft order.
  for (const action of ["sales.action.activate_subscription", "sales.action.write_subscription_order"]) {
    await page.getByRole("button", { name: text(action), exact: true }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  }
  await expect(page.getByRole("definition").getByText(text("sales.subscription_state.active"), { exact: true })).toBeVisible();
  // The orders below carry a state, so they open as a board (spec 178). This
  // walk reads a row, one click away; the screen redraws once more after the
  // write, so the list is opened again until the row is there.
  await expect(async () => {
    for (const rows of await page.getByRole("button", { name: text("list.rows"), exact: true }).all()) {
      await rows.click();
    }
    await expect(page.getByRole("cell", { name: /^SIP-\d{4}-\d{4}$/ })).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
});

test("a target is set and the month shows it", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const month = (await workspaceToday(page, token)).slice(0, 7);
  await openEntry(page, text("sales.nav.performance"));
  await page.getByRole("button", { name: text("sales.action.set_target"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("combobox", { name: text("sales.field.salesperson") }).selectOption({ label: DEVELOPER_EMAIL });
  await dialog.getByLabel(text("sales.field.month"), { exact: true }).fill(month);
  await dialog.getByLabel(text("sales.field.target"), { exact: true }).fill("123456");
  await dialog.getByLabel(text("sales.field.commission_rate"), { exact: true }).fill("5");
  await dialog.getByRole("button", { name: text("sales.action.set_target"), exact: true }).click();
  // On the month's orders, and on the card below of what was invoiced (spec 026).
  await expect(page.getByRole("row").filter({ hasText: "123" })).toHaveCount(2);
});

test("a customer sees a sent quote in the portal and a wrong code is refused", async ({ page, browser }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const sku = `OFFER-${tag}`;
  const partner = await call("partners.create", {
    name: `Teklif ${tag}`,
    kind: "customer",
    email: `buyer-${tag}@example.com`,
  });
  await call("products.create", { sku, name: "Sampling visit", unit: "PCS", kind: "service" });
  const quote = await call("sales.create_quote", { partner: partner.id, validUntil: "2099-12-31" });
  await call("sales.add_line", { id: quote.id, product: sku, qty: "1", unitPrice: "750", vatCode: "KDV20" });
  const now = await call("sales.quote", { id: quote.id });
  await call("sales.send", { id: quote.id, version: now.version });
  const issued = await call("customer_portal.issue", { partner: partner.id });

  const stranger = await browser.newContext();
  const customer = await stranger.newPage();
  await customer.goto(issued.secretLink);
  await expect(customer.getByRole("heading", { name: text("customer_portal.title.home") })).toBeVisible({
    timeout: 15_000,
  });
  await showFullMenu(customer);
  await customer.getByRole("button", { name: text("customer_portal.nav.quotes"), exact: true }).click();
  // The quotes carry a state, so they open as a board (spec 178); the rows are
  // one click away and this walk reads a row.
  await expect(async () => {
    for (const rows of await customer.getByRole("button", { name: text("list.rows"), exact: true }).all()) {
      await rows.click();
    }
    await expect(customer.getByRole("cell", { name: quote.label })).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 15_000 });
  await customer.getByRole("cell", { name: quote.label }).click();
  await expect(customer.getByRole("heading", { name: quote.label })).toBeVisible();

  // A customer can only try the mailed code once the request has succeeded.
  const sent = customer.waitForResponse((response) => {
    if (!response.url().endsWith("/api/v1/action")) return false;
    const action = response.request().postDataJSON()?.action;
    return action?.name === "customer_portal.request_quote_code";
  });
  await customer.getByRole("button", { name: text("customer_portal.action.send_code"), exact: true }).click();
  expect((await sent).ok()).toBeTruthy();
  await customer.getByLabel(text("customer_portal.field.code"), { exact: true }).fill("000000");
  await customer.getByRole("button", { name: text("customer_portal.action.decide"), exact: true }).click();
  await customer.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  // The code we sent is six random digits; nought six times is wrong but for
  // one chance in a million, and then this says the quote was accepted.
  await expect(
    customer.getByText(text("customer_portal.wrong_code").replace("{left}", "4")),
  ).toBeVisible();
  await stranger.close();
});
