import { expect, test, type Page } from "@playwright/test";
import { daysAfter, labels, openEntry, signIn, unique, workspaceToday } from "./session";

// A supplier invoice dated ahead is held on the order (spec 196).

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

test("a future supplier invoice is held on the order", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const tag = unique();
  const supplier = `Hold mill ${tag}`;
  const sku = `HOLD-${tag}`;
  const number = `HOLD-${tag}`;
  const partner = await call("partners.create", { name: supplier, kind: "supplier" });
  const seen = await call("partners.get", { id: partner.id });
  await call("partners.set_auto_post", { id: partner.id, version: seen.version, autoPost: true });
  await call("products.create", { sku, name: "Held salt", unit: "KG" });
  const tiers = await call("approvals.policies", {});
  for (const tier of tiers.rows ?? []) {
    if (tier.subject === "purchase.order" && Number(tier.fromAmount) < 1_000_000) {
      await call("approvals.update_policy", {
        id: tier.id,
        version: tier.version,
        fromAmount: "1000000",
      });
    }
  }
  const made = await call("purchase.create_order", { partner: partner.id });
  await call("purchase.add_line", {
    id: made.id,
    product: sku,
    qty: "1",
    unitPrice: "25",
    vatCode: "KDV20A",
  });
  const now = await call("purchase.order", { id: made.id });
  await call("purchase.submit", { id: made.id, version: now.version });
  const approved = await call("purchase.order", { id: made.id });
  await call("purchase.receive", { id: approved.lines[0].id, qty: "1", place: "STOCK" });

  await openEntry(page, text("purchase.nav.orders"));
  const screen = page.getByRole("main");
  await expect(
    screen.getByRole("heading", { level: 1, name: text("purchase.title.orders"), exact: true }),
  ).toBeVisible();
  await screen.getByRole("cell", { name: supplier, exact: true }).click();
  await expect(
    screen.getByRole("heading", { level: 1, name: approved.code, exact: true }),
  ).toBeVisible();
  await screen.getByRole("button", { name: text("purchase.action.hold_bill"), exact: true }).click();
  const dialog = page.getByRole("dialog", { name: text("purchase.action.hold_bill"), exact: true });
  await dialog.getByLabel(text("purchase.field.invoice_number"), { exact: true }).fill(number);
  await dialog.getByLabel(text("purchase.field.invoice_day"), { exact: true }).fill(daysAfter(await workspaceToday(page, token), 30));
  await dialog.getByLabel(text("purchase.field.invoice_net"), { exact: true }).fill("25");
  await dialog.getByLabel(text("purchase.field.invoice_vat"), { exact: true }).fill("5");
  const saved = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      (response.request().postData() ?? "").includes("purchase.hold_bill"),
  );
  await dialog.getByRole("button", { name: text("purchase.action.hold_bill"), exact: true }).click();
  const response = await saved;
  expect(response.ok(), await response.text()).toBeTruthy();
  await expect(dialog).toBeHidden();
});
