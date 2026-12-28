import { expect, test, type Page } from "@playwright/test";
import { labels, pickLanguage, revealEntry, signIn, unique, workspaceToday } from "./session";

// Spec 203 round 3: the accountant's complete accrued-order workflow in every
// product language, at phone and laptop widths. API calls only seed real orders.

test.describe.configure({ mode: "serial" });
test.setTimeout(120_000);

async function words(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const dictionary = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

async function openAccruedOrders(page: Page, text: (code: string) => string): Promise<void> {
  const entry = page.getByRole("button", { name: text("accounting.nav.accrued_orders"), exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, text("accounting.nav.accrued_orders"));
  await entry.click();
}

for (const language of ["tr", "en", "de"] as const) {
  for (const [width, height, viewport, direction] of [
    [390, 844, "phone", "sale"],
    [1280, 800, "laptop", "purchase"],
  ] as const) {
    test(`accrued ${direction} orders (${language}, ${viewport})`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      const token = await signIn(page);
      const turkish = await labels(page);
      if (language !== "tr") await pickLanguage(page, language, turkish("shell.settings"));
      const text = await words(page, language);
      const stamp = unique();
      const call = async (action: string, context: Record<string, unknown>) => {
        const response = await page.request.post("/api/v1/action", {
          headers: { authorization: `Bearer ${token}` },
          data: { surfaceId: "", action, context },
        });
        expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
        return response.json();
      };
      const partner = await call("partners.create", {
        name: `Accrual ${direction} ${stamp}`,
        kind: direction === "purchase" ? "supplier" : "customer",
      });
      const sku = `ACCR-${direction === "sale" ? "S" : "P"}-${stamp}`;
      await call("products.create", { sku, name: `Accrued product ${stamp}`, unit: "PCS" });
      let code: string;
      if (direction === "sale") {
        await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
        const order = await call("sales.create_order", { partner: partner.id });
        await call("sales.add_order_line", {
          id: order.id,
          product: sku,
          qty: "3",
          unitPrice: "12.50",
          vatCode: "KDV20",
        });
        const draft = await call("sales.order", { id: order.id });
        await call("sales.confirm_order", { id: order.id, version: draft.version });
        await call("stock.ship_order", { id: order.id });
        code = order.code;
      } else {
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
        const order = await call("purchase.create_order", { partner: partner.id });
        const line = await call("purchase.add_line", {
          id: order.id,
          product: sku,
          qty: "5",
          unitPrice: "8",
          vatCode: "KDV20A",
        });
        const draft = await call("purchase.order", { id: order.id });
        await call("purchase.submit", { id: order.id, version: draft.version });
        await call("purchase.receive", { id: line.id, qty: "3", place: "STOCK" });
        code = order.code;
      }

      await openAccruedOrders(page, text);
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.accrued_orders"), exact: true }),
      ).toBeVisible();
      const cutoff = page.getByLabel(text("accounting.field.cutoff"), { exact: true });
      await expect(cutoff).toHaveValue(/^\d{4}-\d{2}-\d{2}$/);
      await page
        .getByRole("combobox", { name: text("accounting.field.accrual_direction"), exact: true })
        .selectOption(direction);
      const today = await workspaceToday(page, token);
      await cutoff.fill(today);
      await page.getByRole("button", { name: text("accounting.action.choose_accrual_period"), exact: true }).click();

      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.accrual_orders"), exact: true }),
      ).toBeVisible();
      await expect(page.getByRole("row").filter({ hasText: code })).toBeVisible();
      await page
        .getByRole("listbox", { name: text("accounting.field.orders"), exact: true })
        .selectOption([{ label: code }]);
      await page.getByRole("button", { name: text("accounting.action.preview_accrual"), exact: true }).click();

      await expect(page.getByRole("heading", { level: 1, name: today, exact: true })).toBeVisible();
      const previewRow = page.getByRole("row").filter({ hasText: code });
      await expect(previewRow).toBeVisible();
      await expect(previewRow).toContainText(direction === "sale" ? /37[.,]50/ : /24[.,]00/);
      await page.getByRole("button", { name: text("accounting.action.post_accrual"), exact: true }).click();
      await page
        .getByRole("alertdialog")
        .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
        .click();

      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.accrual_pair"), exact: true }),
      ).toBeVisible();
      const accrual = page.getByRole("row").filter({ hasText: text("accounting.accrual_entry.accrual") });
      const reversal = page.getByRole("row").filter({ hasText: text("accounting.accrual_entry.reversal") });
      await expect(accrual).toBeVisible();
      await expect(reversal).toBeVisible();
      await accrual.getByRole("button").first().click();
      await expect(page.getByText(text("accounting.field.created_by"), { exact: true })).toBeVisible();
      await page.goBack();
      await expect(
        page.getByRole("heading", { level: 1, name: text("accounting.title.accrual_pair"), exact: true }),
      ).toBeVisible();
      await reversal.getByRole("button").first().click();
      await expect(page.getByText(text("accounting.field.created_by"), { exact: true })).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    });
  }
}
