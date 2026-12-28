import { expect, test } from "@playwright/test";
import { labels, openEntry, revealEntry, signIn } from "./session";

// Import from another ERP, the way the owner does it (spec 164).
//
// The screen calls the same dry run and the same commit. A phone width and
// a laptop width share one workspace, so the second load leaves the rows
// the first one created.

function fixture(name: string): string {
  return decodeURIComponent(
    new URL(`../../server/tests/fixtures/erp_import/${name}`, import.meta.url).pathname,
  );
}

test("the owner dry-runs an export from another ERP and then loads it", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("erp_import.nav.load"));
  await expect(page.getByRole("heading", { name: text("erp_import.title.load") }).first()).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  );

  await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
  const bubble = page.getByRole("dialog", { name: text("helper.title") });
  await expect(bubble.getByRole("button", { name: text("erp_import.nav.load") })).toBeVisible();
  await bubble.getByRole("button", { name: text("erp_import.nav.load") }).click();
  await expect(bubble.getByRole("heading", { name: text("erp_import.nav.load") })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(bubble).toHaveCount(0);

  // The file goes up as soon as it is chosen, and the form sends the
  // attachment id only once that name is beside the box. Choosing the
  // next file before this one has arrived would dry-run a short list.
  const attach = async (field: string, name: string) => {
    await page.getByLabel(text(field), { exact: true }).setInputFiles(fixture(name));
    await expect(page.getByText(name, { exact: true })).toBeVisible();
  };
  await attach("erp_import.field.partners", "partners.csv");
  await attach("erp_import.field.products", "products.csv");
  await attach("erp_import.field.accounts", "accounts.csv");
  await attach("erp_import.field.invoices", "invoices.csv");
  await attach("erp_import.field.opening", "opening.csv");
  await page.getByLabel(text("erp_import.field.day"), { exact: true }).fill("2026-01-31");
  await page.getByRole("button", { name: text("erp_import.action.preview"), exact: true }).click();

  // Opening differences also identify the partner by its external id.
  // Only one row in the partners file should create this record.
  const partner = page.getByRole("row")
    .filter({ has: page.getByRole("cell", { name: text("erp_import.role.partners"), exact: true }) })
    .filter({ has: page.getByRole("cell", { name: "partner_acme", exact: true }) });
  await expect(partner.getByRole("cell", { name: "partner_acme", exact: true })).toBeVisible();
  await expect(partner.getByRole("cell", { name: text("erp_import.outcome.create"), exact: true })).toBeVisible();
  await expect(page.getByRole("cell", { name: text("erp_import.credit_note"), exact: true })).toBeVisible();
  await expect(page.getByRole("cell", { name: text("accounting.bad_code"), exact: true })).toBeVisible();
  await expect(page.getByRole("cell", { name: "2026-01-31", exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  );

  await page.getByRole("button", { name: text("erp_import.action.commit"), exact: true }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
  await expect(partner.getByRole("cell", { name: text("erp_import.outcome.created"), exact: true })).toBeVisible();

  // The partners file box is also named Cariler, so the menu entry has
  // to be the one inside the menu.
  const menu = page.getByRole("navigation", { name: text("shell.menu") });
  const partners = menu.getByRole("button", { name: text("partners.nav.partners"), exact: true });
  await revealEntry(page, partners);
  await partners.click();
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  // The list is the newest page of a workspace the other walks have filled,
  // so the imported partner is asked for by name.
  await page.getByRole("searchbox", { name: text("list.search"), exact: true }).fill("Acme");
  await expect(page.getByRole("cell", { name: "Acme", exact: true }).first()).toBeVisible();

  await page.setViewportSize({ width: 1280, height: 800 });
  await openEntry(page, text("erp_import.nav.load"));
  await attach("erp_import.field.partners", "partners.csv");
  await attach("erp_import.field.products", "products.csv");
  await attach("erp_import.field.accounts", "accounts.csv");
  await attach("erp_import.field.invoices", "invoices.csv");
  await attach("erp_import.field.opening", "opening.csv");
  await page.getByLabel(text("erp_import.field.day"), { exact: true }).fill("2026-01-31");
  await page.getByRole("button", { name: text("erp_import.action.preview"), exact: true }).click();
  await expect(partner.getByRole("cell", { name: text("erp_import.outcome.leave"), exact: true })).toBeVisible();

  await page.getByRole("button", { name: text("erp_import.action.commit"), exact: true }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
  await expect(partner.getByRole("cell", { name: text("erp_import.outcome.left"), exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  );
});
