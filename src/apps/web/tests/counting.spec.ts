import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, press, signIn, unique } from "./session";

// Stocktakes and transfers between shelves (spec 017): a shelf counted line by
// line and closed into a difference somebody else decides; a transfer sent,
// lying in transit, and received. Every label comes from the dictionary the
// server sends.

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

test("a shelf is counted and its difference is asked for", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const sku = `SALT-${tag}`;
  const shelf = `ROOM-${tag}`;
  await call("products.create", { sku, name: "Sodium chloride", unit: "KG" });
  await call("stock.add_location", { code: shelf, name: "Store room", kind: "internal" });
  await call("stock.receive", { sku, from: "SUPPLIER", to: shelf, qty: "10" });
  // A second manager, who decides a difference the first one asks for: one
  // person never decides their own.
  await call("identity.invite", { email: `counter-${tag}@example.com`, name: "Counter", role: "manager" });

  // Opened for the shelf: its own screen opens, listing what the books hold.
  await openEntry(page, text("stock.nav.counts"));
  await press(page.getByRole("button", { name: text("stock.action.open_count"), exact: true }));
  const opening = page.getByRole("dialog");
  await opening.getByRole("combobox", { name: text("stock.field.place") }).selectOption({ value: shelf });
  await opening.getByRole("button", { name: text("stock.action.open_count"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /^SAY-\d{4}-\d{4}\b/ })).toBeVisible();
  const line = page.getByRole("row").filter({ hasText: sku });
  await expect(line).toContainText("10");

  // Twelve on the shelf where the books say ten.
  await press(page.getByRole("button", { name: text("stock.action.count_line"), exact: true }));
  const counting = page.getByRole("dialog");
  await counting.getByRole("combobox", { name: text("stock.field.product") }).selectOption({ label: sku });
  await counting.getByRole("combobox", { name: text("stock.field.place") }).selectOption({ value: shelf });
  await counting.getByLabel(text("stock.field.counted"), { exact: true }).fill("12");
  await counting.getByRole("button", { name: text("stock.action.count_line"), exact: true }).click();
  await expect(line).toContainText("12");

  // Closed after saying so: the difference is asked for, and the count stays.
  await press(page.getByRole("button", { name: text("stock.action.close_count"), exact: true }));
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("stock.action.close_count"), exact: true })).toHaveCount(0);
  await expect(page.getByRole("definition").getByText(text("stock.count_state.closed"), { exact: true })).toBeVisible();
});

test("a transfer is sent, lies in transit, and is received", { tag: "@path" }, async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const sku = `SUGAR-${tag}`;
  const [first, second] = [`FROM-${tag}`, `TO-${tag}`];
  await call("products.create", { sku, name: "Sucrose", unit: "KG" });
  for (const code of [first, second]) {
    await call("stock.add_location", { code, name: "Store room", kind: "internal" });
  }
  await call("stock.receive", { sku, from: "SUPPLIER", to: first, qty: "6" });

  // A draft from one shelf to the other; its own screen opens.
  await openEntry(page, text("stock.nav.transfers"));
  await press(page.getByRole("button", { name: text("stock.action.new_transfer"), exact: true }));
  const starting = page.getByRole("dialog");
  await starting.getByRole("combobox", { name: text("stock.field.from") }).selectOption({ value: first });
  await starting.getByRole("combobox", { name: text("stock.field.to") }).selectOption({ value: second });
  await starting.getByRole("button", { name: text("stock.action.new_transfer"), exact: true }).click();
  await expect(page.getByRole("heading", { name: /^TRF-\d{4}-\d{4}\b/ })).toBeVisible();

  await press(page.getByRole("button", { name: text("stock.action.add_transfer_line"), exact: true }));
  const adding = page.getByRole("dialog");
  await adding.getByRole("combobox", { name: text("stock.field.product") }).selectOption({ label: sku });
  await adding.getByLabel(text("stock.field.qty"), { exact: true }).fill("4");
  await adding.getByRole("button", { name: text("stock.action.add_transfer_line"), exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: sku })).toContainText("4");

  // Sent, after saying so: on its way. Received: there.
  for (const [action, state] of [
    ["stock.action.send_transfer", "stock.transfer_state.sent"],
    ["stock.action.receive_transfer", "stock.transfer_state.received"],
  ] as const) {
    await press(page.getByRole("button", { name: text(action), exact: true }));
    await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    await expect(page.getByRole("definition").getByText(text(state), { exact: true })).toBeVisible();
  }
  await expect(page.getByRole("button", { name: text("stock.action.receive_transfer"), exact: true })).toHaveCount(0);
});
