import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";

// The till shows the pay-link QR for the open sale where a customer can pay on
// a page, and says it takes no payment where none can.

test.describe.configure({ mode: "serial" });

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

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

type Call = (action: string, context: Record<string, unknown>) => Promise<any>;

/** One provider switched on or off, over the version it stands at. */
async function provider(call: Call, kind: string, context: Record<string, unknown>): Promise<void> {
  const { providers } = (await call("payment.settings", {})) as { providers: { kind: string; version: number }[] };
  const version = providers.find((row) => row.kind === kind)?.version ?? 0;
  await call("payment.save", { kind, version, ...context });
}

/** A till with an open drawer, and one line of goods on the sale on screen. */
async function saleOnScreen(page: Page, call: Call): Promise<void> {
  const text = await labels(page);
  const stamp = unique();
  const sku = `PL-${stamp}`.slice(0, 20);
  const till = `Till ${stamp}`;
  const product = await call("products.create", { sku, name: `Paper ${sku}`, unit: "PCS" });
  await call("sales.set_price", { id: `product:${product.id}`, price: "100", vat: "KDV20" });
  await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
  const made = await call("pos.add_till", { name: till, shelf: "STOCK", discountLimit: "100" });
  await call("pos.open_session", { till: made.id, openingCash: "0" });

  await menu(page, text("pos.nav.sales"));
  await page.getByRole("button", { name: text("pos.action.open_sale"), exact: true }).click();
  await page.getByRole("combobox", { name: text("pos.field.till") }).selectOption({ label: till });
  await page.getByRole("button", { name: text("pos.action.open_sale"), exact: true }).click();
  await page.getByLabel(text("pos.field.product"), { exact: true }).fill(sku);
  await page.getByLabel(text("pos.field.qty"), { exact: true }).fill("1");
  await page.getByRole("button", { name: text("pos.action.add_line"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: `Paper ${sku}` })).toBeVisible();
}

test("with only a bank transfer the till says it takes no payment and offers no QR", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  // A till cannot give bank instructions, and no screen of it finishes a
  // transfer that waits. The transfer is on, and still is not offered here.
  const iban = anIban();
  await call("bank.add_account", {
    name: `Till bank ${unique()}`,
    bank: "Ziraat",
    iban,
    ledgerAccount: "102",
  });
  await provider(call, "transfer", { enabled: true, iban, currency: "TRY" });

  await saleOnScreen(page, call);
  await expect(page.getByText(text("pos.pay_off"), { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: text("pos.action.open_pay_link"), exact: true })).toHaveCount(0);
  await expect(page.getByRole("img", { name: text("pos.field.pay_link") })).toHaveCount(0);
});

test("with a provider whose page a customer opens, the till shows the pay-link QR", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  // Made-up keys. The QR holds this workspace's own payer page, and PayTR is
  // asked for a page only when a customer opens that one, which nobody does
  // here: nothing leaves this machine.
  await provider(call, "paytr", {
    enabled: true,
    storeNumber: "100001",
    apiKey: "a-made-up-key",
    merchantSalt: "a-made-up-salt",
  });
  try {
    await saleOnScreen(page, call);
    await expect(page.getByText(text("pos.pay_off"), { exact: true })).toHaveCount(0);
    await page.getByRole("button", { name: text("pos.action.open_pay_link"), exact: true }).click();
    const qr = page.getByRole("img", { name: text("pos.field.pay_link") });
    await expect(qr).toBeVisible();
    await expect(qr).toHaveAttribute("src", /svg/);
  } finally {
    // The database is every walk's: the provider is left off, as it was.
    await provider(call, "paytr", { enabled: false });
  }
});

/** A Turkish IBAN of its own for this walk: its mod-97 check digits worked out. */
function anIban(): string {
  const account = String(Date.now()).padStart(16, "0").slice(-16);
  const bban = `00010${"0"}${account}`;
  const digits = `${bban}TR00`.replace(/[A-Z]/g, (letter) => String(letter.charCodeAt(0) - 55));
  return `TR${String(98n - (BigInt(digits) % 97n)).padStart(2, "0")}${bban}`;
}
