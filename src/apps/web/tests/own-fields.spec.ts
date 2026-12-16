import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Fields of your own and rule tables (spec 134), walked at a phone's width
// and a laptop's and photographed: a sector choice on partners, and a rule
// table that answers who approves by amount. What each one does is proved by
// the server's walks (`own_fields_walks.rs`).

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`own fields and a rule table (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    // A field of your own on partners: a sector choice found by the list.
    const fieldLabel = `Sector ${stamp}`;
    const fieldKey = `sector_${stamp.slice(-8)}`;
    await menu(page, text("fields.nav.list"));
    await expect(page.getByRole("heading", { name: text("fields.title.list") })).toBeVisible();
    await page.getByRole("button", { name: text("fields.title.form"), exact: true }).click();
    const fieldForm = page.getByRole("dialog");
    await fieldForm
      .getByRole("combobox", { name: text("fields.field.kind"), exact: true })
      .selectOption({ label: text("audit.kind.partner") });
    await fieldForm.getByLabel(text("fields.field.label"), { exact: true }).fill(fieldLabel);
    await fieldForm.getByLabel(text("fields.field.key"), { exact: true }).fill(fieldKey);
    await fieldForm
      .getByRole("combobox", { name: text("fields.field.type"), exact: true })
      .selectOption({ label: text("fields.type.choice") });
    await fieldForm
      .getByLabel(text("fields.field.choices"), { exact: true })
      .fill("Food, Textile, Automotive");
    await fieldForm.getByLabel(text("fields.field.searched"), { exact: true }).check();
    await fieldForm.getByRole("button", { name: text("fields.action.add"), exact: true }).click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByRole("cell", { name: fieldLabel })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`own-fields-${name}.png`), fullPage: true });

    // A rule table: who approves by amount.
    const tableName = `Kim onaylar ${stamp}`;
    const tableKey = `who_approves_${stamp.slice(-8)}`;
    await menu(page, text("rules.nav.list"));
    await expect(page.getByRole("heading", { name: text("rules.title.list") })).toBeVisible();
    await page.getByRole("button", { name: text("rules.title.form"), exact: true }).click();
    const tableForm = page.getByRole("dialog");
    await tableForm.getByLabel(text("rules.field.name"), { exact: true }).fill(tableName);
    await tableForm.getByLabel(text("rules.field.key"), { exact: true }).fill(tableKey);
    await tableForm.getByLabel(text("rules.field.inputs"), { exact: true }).fill("amount");
    await tableForm.getByLabel(text("rules.field.default"), { exact: true }).fill("manager");
    await tableForm.getByRole("button", { name: text("rules.action.add_table"), exact: true }).click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByRole("cell", { name: tableName })).toBeVisible();
    await page.getByRole("cell", { name: tableName }).click();
    await expect(page.getByRole("heading", { name: tableName })).toBeVisible();
    await press(page.getByRole("button", { name: text("rules.title.row_form"), exact: true }));
    const rowForm = page.getByRole("dialog");
    await rowForm.getByLabel(text("rules.field.when"), { exact: true }).fill("amount between 0 and 99");
    await rowForm.getByLabel(text("rules.field.answer"), { exact: true }).fill("manager");
    await rowForm.getByRole("button", { name: text("rules.action.add_row"), exact: true }).click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByText("amount between 0 and 99")).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`rule-table-${name}.png`), fullPage: true });
  });
}
