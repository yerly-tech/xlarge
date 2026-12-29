import { expect, test } from "@playwright/test";
import { namesTheSeller, taxNumber } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// The customer own page.
//
// The staff issue a customer a link on their own screen, where the link is
// shown once; a stranger browser opens it and sees that customer issued
// invoices and nobody else. That the portal session can call nothing but the
// portal, and that a replaced link opens nothing, is proved in
// `customer_portal` rule tests, through the registry.

test("a customer link opens their own invoices and nothing else", async ({ page, browser }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const stamp = unique();

  const call = async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };

  // Two customers, each with an issued invoice.
  const ours = `Portal A ${stamp}`;
  const theirs = `Portal B ${stamp}`;
  const invoiceFor = async (
    name: string,
  ): Promise<{ number: string; partner: { id: string } }> => {
    await namesTheSeller(call);
    const partner = await call("partners.create", { name, kind: "customer", taxNumber: taxNumber() });
    const draft = await call("invoice.create", { partner: partner.id, paymentDays: "30" });
    await call("invoice.add_line", {
      id: draft.id,
      description: `${name} service`,
      qty: "1",
      unitPrice: "100",
      vatCode: "KDV20",
    });
    const now = await call("invoice.invoice", { id: draft.id });
    const issued = await call("invoice.issue", { id: draft.id, version: now.version });
    return { number: String(issued.number), partner };
  };
  const oursInvoice = await invoiceFor(ours);
  const theirsInvoice = await invoiceFor(theirs);

  // The link, issued on the staff screen and shown there once.
  await openEntry(page, text("customer_portal.nav.links"));
  const issuing = page.locator("form").filter({
    has: page.getByRole("button", { name: text("customer_portal.action.issue") }),
  });
  await issuing.getByLabel(text("customer_portal.field.partner")).selectOption({ label: ours });
  await issuing.getByRole("button", { name: text("customer_portal.action.issue") }).click();
  const shown = issuing.locator("output");
  await expect(shown).toContainText("#portal=");
  const link = (await shown.textContent())?.trim() ?? "";

  // A stranger browser: no session, nothing but the link.
  const stranger = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const customer = await stranger.newPage();
  await customer.goto(link);
  await expect(
    customer.getByRole("heading", { name: text("customer_portal.title.home") }),
  ).toBeVisible({ timeout: 15_000 });
  // The secret left the address bar before anything else happened.
  expect(customer.url()).not.toContain("#portal=");
  await customer.getByRole("button", { name: text("customer_portal.nav.invoices"), exact: true }).click();
  await expect(
    customer.getByRole("heading", { name: text("customer_portal.title.invoices") }),
  ).toBeVisible();
  await expect(customer.getByRole("cell", { name: oursInvoice.number })).toBeVisible();
  await expect(customer.getByRole("cell", { name: theirsInvoice.number })).toHaveCount(0);
  await stranger.close();
});

test("a customer sees a customer account, never a staff account", async ({ page, browser }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok()).toBeTruthy();
    return response.json();
  };
  const partner = await call("partners.create", { name: `Portal ${unique()}` });
  const issued = await call("customer_portal.issue", { partner: partner.id });
  const stranger = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const customer = await stranger.newPage();
  await customer.goto(issued.secretLink);
  const account = customer.getByRole("button", { name: text("shell.account"), exact: true });
  await expect(account).toContainText(text("identity.role.customer"));
  await expect(account).not.toContainText(text("identity.role.staff"));
  await stranger.close();
});

test("a link that opens nothing says so, and does not offer the staff sign-in", async ({ page }) => {
  const text = await labels(page);
  await page.goto(`/#portal=${"0".repeat(64)}`);
  await expect(page.getByText(text("customer_portal.no_such_link"))).toBeVisible();
  await expect(page.getByLabel(text("auth.field.password"))).toHaveCount(0);
});