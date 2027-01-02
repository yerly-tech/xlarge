import { expect, test, type Page, type Route } from "@playwright/test";
import { namesTheSeller, taxNumber } from "./filing";
import { labels, openEntry, signIn, unique } from "./session";

// A payment somebody saved and does not see is a payment they enter again. The
// answers are held or lost here in a chosen order, and the invoice itself is
// asked afterwards how many payments it has.

type Text = (code: string) => string;
type Call = (action: string, context: Record<string, unknown>) => Promise<any>;

/** An issued invoice of 1200, open on the screen. */
async function openInvoice(page: Page): Promise<{ id: string; text: Text; call: Call }> {
  const token = await signIn(page);
  const text = await labels(page);
  const call: Call = async (action, context) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
  const customer = `Customer ${unique()}`;
  await namesTheSeller(call);
  const partner = await call("partners.create", { name: customer, kind: "customer", taxNumber: taxNumber() });
  const draft = await call("invoice.create", { partner: partner.id, paymentDays: "30" });
  await call("invoice.add_line", {
    id: draft.id,
    description: "Analysis",
    qty: "2",
    unitPrice: "500",
    vatCode: "KDV20",
  });
  const now = await call("invoice.invoice", { id: draft.id });
  const issued = await call("invoice.issue", { id: draft.id, version: now.version });
  await openEntry(page, text("invoice.nav.receivables"));
  await page.getByRole("row").filter({ hasText: issued.number }).click();
  await expect(page.getByRole("heading", { name: customer })).toBeVisible();
  return { id: draft.id, text, call };
}

/** The payment form, opened and filled in: the same payment every time. */
async function fillPayment(page: Page, text: Text) {
  await page.getByRole("button", { name: text("invoice.action.record_payment"), exact: true }).click();
  const paying = page.getByRole("dialog");
  await paying
    .getByLabel(text("invoice.field.paid_on"), { exact: true })
    .fill(new Date().toISOString().slice(0, 10));
  await paying.getByLabel(text("invoice.field.amount"), { exact: true }).fill("400");
  await paying.getByLabel(text("invoice.field.reference"), { exact: true }).fill("Bank 4512");
  return paying.getByRole("button", { name: text("invoice.action.record_payment"), exact: true });
}

/** Answer the requests that name `action` with `how`, the others as they come. */
async function answering(page: Page, action: string, how: (route: Route) => Promise<void>) {
  await page.route("**/api/v1/action", async (route) => {
    const body = route.request().postDataJSON() as { action?: string | { name?: string } } | null;
    const name = typeof body?.action === "string" ? body.action : body?.action?.name;
    if (name === action) await how(route);
    else await route.fallback();
  });
}

test("a payment whose answer was lost is stored once when it is sent again", async ({ page }) => {
  const { id, text, call } = await openInvoice(page);
  let sent = 0;
  await answering(page, "invoice.record_payment", async (route) => {
    sent += 1;
    if (sent > 1) return route.continue();
    await route.fetch();
    await route.abort();
  });
  const save = await fillPayment(page, text);
  await save.click();
  await expect(page.getByText(text("shell.failed"))).toBeVisible();
  await save.click();
  await expect(page.getByRole("row").filter({ hasText: "Bank 4512" })).toHaveCount(1);
  expect(sent).toBe(2);
  expect((await call("invoice.invoice", { id })).payments).toHaveLength(1);
});

test("a payment closed while it was being saved is stored once when it is entered again", async ({ page }) => {
  const { id, text, call } = await openInvoice(page);
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  let stored!: () => void;
  const landed = new Promise<void>((resolve) => (stored = resolve));
  let sent = 0;
  await answering(page, "invoice.record_payment", async (route) => {
    sent += 1;
    if (sent > 1) return route.continue();
    const response = await route.fetch();
    stored();
    await held;
    await route.fulfill({ response });
  });
  await (await fillPayment(page, text)).click();
  await landed;
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await (await fillPayment(page, text)).click();
  await expect(page.getByRole("row").filter({ hasText: "Bank 4512" })).toHaveCount(1);
  release();
  expect(sent).toBe(2);
  expect((await call("invoice.invoice", { id })).payments).toHaveLength(1);
});

test("a payment that was saved but not shown is stored once when it is entered again", async ({ page }) => {
  const { id, text, call } = await openInvoice(page);
  let lost = 0;
  await answering(page, "screen:invoice.invoice", async (route) => {
    lost += 1;
    if (lost === 1) await route.abort();
    else await route.continue();
  });
  await (await fillPayment(page, text)).click();
  // Saved, and the page still shows the invoice as it was.
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(text("shell.saved_not_shown"))).toBeVisible();
  await expect(page.getByRole("row").filter({ hasText: "Bank 4512" })).toHaveCount(0);
  expect((await call("invoice.invoice", { id })).payments).toHaveLength(1);

  await (await fillPayment(page, text)).click();
  await expect(page.getByRole("row").filter({ hasText: "Bank 4512" })).toHaveCount(1);
  expect((await call("invoice.invoice", { id })).payments).toHaveLength(1);

  // Shown now, so the same payment entered once more is another payment.
  await (await fillPayment(page, text)).click();
  await expect(page.getByRole("row").filter({ hasText: "Bank 4512" })).toHaveCount(2);
  expect((await call("invoice.invoice", { id })).payments).toHaveLength(2);
});

test("a stored card keeps its charge key after the provider did not answer", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  // This server has no key of a card provider, so no card is kept and the form
  // is not offered. The screen is told of one; what follows is the page's own.
  const kept = (value: unknown): void => {
    if (typeof value !== "object" || value === null) return;
    if ("hasCards" in value) Object.assign(value, { hasCards: true, choices: [{ id: "test-card", name: "Test 4242" }] });
    Object.values(value).forEach(kept);
  };
  await page.route("**/api/v1/action", async route => {
    const answer = await route.fetch();
    const body = await answer.text();
    if (!body.includes('"hasCards"')) return route.fulfill({ response: answer, body });
    const json = JSON.parse(body);
    kept(json);
    await route.fulfill({ response: answer, json });
  });
  await openEntry(page, text("payment.nav.cards"));
  const charge = page.getByRole("button", { name: text("payment.action.charge_card"), exact: true });
  const form = page.locator("form").filter({ has: charge });
  await form.getByLabel(text("payment.field.card_id")).selectOption({ label: "Test 4242" });
  await form.getByLabel(text("payment.field.card_amount")).fill("12345");

  // The door refused the request but the provider may have taken the money.
  // A second press must reach the held claim even if the HTTP key changed.
  const keys: string[] = [];
  await answering(page, "payment.charge_card", async route => {
    keys.push(route.request().postDataJSON().action.context.idempotencyKey);
    const code = keys.length === 1 ? "egress.unreachable" : "payment.charge_in_flight";
    await route.fulfill({ status: 400, json: { code } });
  });
  for (const code of ["egress.unreachable", "payment.charge_in_flight"]) {
    await charge.click();
    await form.getByRole("button", { name: text("action.yes_go_ahead") }).click();
    await expect(page.getByRole("alert")).toContainText(text(code));
  }
  expect(keys[0]).toBeTruthy();
  expect(keys).toEqual([keys[0], keys[0]]);
  // An answer still on its way when the test ends would fail the next one.
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

for (const width of [390, 1366]) {
  test(`payment review sends the answer on its own row at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await signIn(page);
    const text = await labels(page);
    // Keep the real settings screen and supply only the two unresolved payments.
    await answering(page, "screen:payment.settings", async (route) => {
      const response = await route.fetch();
      const messages = await response.json();
      const shown = messages.find((message: any) => message.updateDataModel).updateDataModel.value.shown;
      shown.anyToLookAt = true;
      shown.lookAt = [
        { order: "A101", amount: "12", currency: "TRY", applyId: "late" },
        { order: "B202", amount: "24", currency: "TRY", reviewId: "card" },
      ];
      await route.fulfill({ response, json: messages });
    });
    let sent: unknown;
    await answering(page, "payment.resolve_advance", async (route) => {
      sent = route.request().postDataJSON().action.context;
      await route.fulfill({ json: { id: "card", same: false } });
    });
    await openEntry(page, text("payment.nav.payment"));
    const row = (code: string) => page.getByRole("row").filter({ hasText: code });
    await expect(row("A101").getByRole("button")).toHaveCount(1);
    await expect(row("B202").getByRole("button")).toHaveCount(2);
    const separate = row("B202").getByRole("button", { name: text("payment.action.other") });
    await separate.scrollIntoViewIfNeeded();
    await expect(separate).toBeInViewport({ ratio: 1 });
    await separate.click();
    await expect.poll(() => sent).toEqual({ id: "card", same: false });
  });
}
