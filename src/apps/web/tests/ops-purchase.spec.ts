import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique, valueBeside } from "./session";

// A supplier's price fills a purchase line, and the goods are received
// (spec 178). The figure typed on the line is not the one that sticks: the
// list's price for that quantity does. The workspace's first approval tier
// is raised past this order so it can be received.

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

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a supplier price fills the line, and the goods are received (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const tag = unique();
    const supplier = `Supplier ${tag}`;
    const sku = `BUF-${tag}`;
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await call("partners.create", { name: supplier, kind: "supplier" });
    await call("products.create", { sku, name: "pH 7 buffer", unit: "KG" });
    const tiers = (await call("approvals.policies", {})) as {
      rows?: { subject: string; fromAmount: string; id: string; version: number }[];
    };
    for (const tier of tiers.rows ?? []) {
      if (tier.subject === "purchase.order" && Number(tier.fromAmount) < 1_000_000) {
        await call("approvals.update_policy", { id: tier.id, version: tier.version, fromAmount: "1000000" });
      }
    }

    await menu(page, text("purchase.nav.supplier_prices"));
    await press(page.getByRole("button", { name: text("purchase.action.set_supplier_price"), exact: true }));
    const pricing = page.getByRole("dialog");
    await pricing.getByRole("combobox", { name: text("purchase.field.product") }).selectOption({ label: sku });
    await pricing.getByRole("combobox", { name: text("purchase.field.supplier") }).selectOption({ label: supplier });
    await pricing.getByLabel(text("purchase.field.min_qty"), { exact: true }).fill("1");
    await pricing.getByLabel(text("purchase.field.unit_price"), { exact: true }).fill("80");
    await pricing.getByRole("button", { name: text("purchase.action.set_supplier_price"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: sku })).toContainText("80");

    await menu(page, text("purchase.nav.orders"));
    await press(page.getByRole("button", { name: text("purchase.action.new_order"), exact: true }));
    const starting = page.getByRole("dialog");
    await starting.getByRole("combobox", { name: text("purchase.field.supplier") }).selectOption({ label: supplier });
    await starting.getByRole("button", { name: text("purchase.action.new_order"), exact: true }).click();
    await expect(page.getByRole("heading", { name: /^SAS-\d{4}-\d{4}\b/ })).toBeVisible();

    // Typed at 25. The list's 80 for this quantity is what the line keeps.
    await press(page.getByRole("button", { name: text("purchase.action.add_line"), exact: true }));
    const adding = page.getByRole("dialog");
    await adding.getByRole("combobox", { name: text("purchase.field.product") }).selectOption({ label: sku });
    await adding.getByLabel(text("purchase.field.qty"), { exact: true }).fill("4");
    await adding.getByLabel(text("purchase.field.unit_price"), { exact: true }).fill("25");
    await adding.getByRole("combobox", { name: text("purchase.field.vat") }).selectOption({ label: "KDV20A" });
    await adding.getByRole("button", { name: text("purchase.action.add_line"), exact: true }).click();
    const row = page.getByRole("row").filter({ hasText: sku });
    await expect(row).toContainText("320");
    await fits();
    await page.screenshot({ path: test.info().outputPath(`price-${name}.png`), fullPage: true });

    await press(page.getByRole("button", { name: text("purchase.action.submit"), exact: true }));
    await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    await expect(
      page.getByRole("definition").getByText(text("purchase.order_state.approved"), { exact: true }),
    ).toBeVisible();

    await row.click();
    await page.getByLabel(text("purchase.field.qty"), { exact: true }).fill("4");
    await page.getByRole("combobox", { name: text("purchase.field.place") }).selectOption({ value: "STOCK" });
    await press(page.getByRole("button", { name: text("purchase.action.receive"), exact: true }));
    // The line is fully received: nothing of it is still coming. The screen
    // has other noughts (no discount), so the walk names the one it means.
    await expect(valueBeside(page, text("purchase.field.left"))).toHaveText("0");
  });
}
