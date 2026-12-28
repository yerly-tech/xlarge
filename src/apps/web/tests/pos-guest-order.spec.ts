import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";
import { walkPort } from "./web-walk";

// A guest orders from the table's QR menu. Staff accept it onto the sale.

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

test("staff confirm an order a guest sent from the QR menu", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const stamp = unique();
  const sku = `QR-${stamp}`.slice(0, 20);
  const till = `Till ${stamp}`;
  const table = `Table ${stamp}`;
  const product = await call("products.create", { sku, name: `Paper ${sku}`, unit: "PCS" });
  await call("sales.set_price", { id: `product:${product.id}`, price: "100", vat: "KDV20" });
  const made = await call("pos.add_till", { name: till, shelf: "STOCK", discountLimit: "100" });
  await call("pos.open_session", { till: made.id, openingCash: "0" });

  await menu(page, text("pos.nav.floor"));
  await page.getByRole("button", { name: text("pos.action.add_table"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByRole("combobox", { name: text("pos.field.floor") }).selectOption({ label: "Ground floor" });
  await adding.getByRole("combobox", { name: text("pos.field.till") }).selectOption({ label: till });
  await adding.getByLabel(text("pos.field.table"), { exact: true }).fill(table);
  await adding.getByRole("button", { name: text("pos.action.add_table"), exact: true }).click();
  const row = page.getByRole("row").filter({ hasText: table });
  await expect(row).toBeVisible();
  const cells = (await row.getByRole("cell").allInnerTexts()).map((cell) => cell.trim());
  const qr = cells.find((cell) => cell.length > 12 && !cell.includes(" "));
  expect(qr, `the floor shows the table's QR token: ${cells.join(" | ")}`).toBeTruthy();

  // The menu is on the server, not the web dev server, on the walk's port.
  const sent = await page.request.post(`http://127.0.0.1:${walkPort()}/menu/${qr}`, {
    form: { sku, qty: "1" },
  });
  expect(sent.ok(), await sent.text()).toBeTruthy();

  await menu(page, text("pos.nav.guest_orders"));
  // The list opens as a table; the row names the table, which is what a
  // cashier looks for. The floor's row has the same name, so wait until this
  // screen is the one showing.
  await expect(
    page.getByRole("heading", { level: 1, name: text("pos.title.guest_orders") }),
  ).toBeVisible();
  const waiting = page.getByRole("row").filter({ hasText: table });
  await expect(waiting).toBeVisible();
  await waiting.click();
  await expect(page.getByRole("row").filter({ hasText: `Paper ${sku}` })).toBeVisible();
  await page.getByRole("button", { name: text("pos.action.accept_guest_order"), exact: true }).click();
  await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(page.getByRole("heading", { level: 1, name: new RegExp(till) })).toBeVisible();
  await expect(page.getByRole("row").filter({ hasText: `Paper ${sku}` })).toBeVisible();

  // The sale supplies a default, but the clerk can clear it to enter another till.
  await page.context().setOffline(true);
  const offlineTill = page.locator(".offline-queue").getByLabel(text("pos.field.till"), { exact: true });
  await expect(offlineTill).toHaveValue(made.id);
  await offlineTill.fill("");
  await expect(offlineTill).toHaveValue("");
});
