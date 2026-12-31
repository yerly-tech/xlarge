import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Payroll (spec 130), walked at a phone's width and a laptop's and
// photographed: the year's file of Turkey's rates loaded and accepted, a pay
// card of the minimum wage, a month worked out to its sources' net, its
// payslip opened, reviewed and the month closed. The cents on a test's own
// rates, a bracket crossed, a month cut by a rate changing inside it, the
// journal's four lines and a person's own payslips are
// `payroll/tests/rules.rs`.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

/** The confirmation the action asks for. */
async function yes(page: Page): Promise<void> {
  const text = await labels(page);
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: text("action.yes_go_ahead"), exact: true })
    .click();
}

for (const [width, height, name, month] of [
  [390, 844, "phone", "2026-01"],
  [1280, 800, "desktop", "2026-02"],
] as const) {
  test(`the year's rates accepted and a month of the minimum wage closed (${name})`, async ({ page }) => {
    test.setTimeout(150_000);
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    // The rates: loaded from the year's file, then accepted by the owner.
    await menu(page, text("payroll.nav.rates"));
    await expect(page.getByText(text("payroll.text.rates"))).toBeVisible();
    await press(page.getByRole("button", { name: text("payroll.action.load_file"), exact: true }));
    await page.getByRole("dialog").getByRole("button", { name: text("payroll.action.load_file"), exact: true }).click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await press(page.getByRole("button", { name: text("payroll.action.accept"), exact: true }));
    const accepting = page.getByRole("dialog");
    await accepting.getByLabel(text("payroll.field.from"), { exact: true }).fill("2026-01-01");
    await accepting.getByLabel(text("payroll.field.until"), { exact: true }).fill("2026-12-31");
    await accepting.getByRole("button", { name: text("payroll.action.accept"), exact: true }).click();
    await yes(page);
    // The list opens on the year it is today; the file's rates are 2026's.
    await page.getByLabel(text("payroll.field.year"), { exact: true }).fill(month.slice(0, 4));
    await press(page.getByRole("button", { name: text("payroll.action.show"), exact: true }));
    await expect(page.getByRole("cell", { name: text("payroll.key.min_wage_monthly") })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`rates-${name}.png`), fullPage: true });

    // A person, and their pay card of the minimum wage.
    const person = `Pay ${stamp}`;
    await menu(page, text("employees.nav.employees"));
    await press(page.getByRole("button", { name: text("employees.action.create") }));
    await page.getByLabel(text("employees.field.name")).fill(person);
    await page.getByRole("button", { name: text("action.save") }).click();
    await expect(page.getByRole("cell", { name: person })).toBeVisible();
    await menu(page, text("payroll.nav.runs"));
    await press(page.getByRole("button", { name: text("payroll.action.cards"), exact: true }));
    await press(page.getByRole("button", { name: text("payroll.action.add_card"), exact: true }));
    const carding = page.getByRole("dialog");
    // A dropdown's label holds its options' words too, so it is found by a
    // part of its name.
    await carding.getByLabel(text("payroll.field.employee")).selectOption({ label: person });
    await carding.getByLabel(text("payroll.field.from_on"), { exact: true }).fill("2026-01-01");
    await carding.getByLabel(text("payroll.field.gross_monthly"), { exact: true }).fill("33030");
    await carding.getByRole("button", { name: text("payroll.action.add_card"), exact: true }).click();
    await expect(page.getByRole("heading", { name: person })).toBeVisible();

    // A month, worked out: the minimum wage nets what its sources print.
    await menu(page, text("payroll.nav.runs"));
    await expect(page.getByText(text("payroll.text.check_with_accountant"))).toBeVisible();
    await press(page.getByRole("button", { name: text("payroll.action.create_run"), exact: true }));
    await page.getByRole("dialog").getByLabel(text("payroll.field.month"), { exact: true }).fill(month);
    await page.getByRole("dialog").getByRole("button", { name: text("payroll.action.create_run"), exact: true }).click();
    await expect(page.getByRole("heading", { name: month })).toBeVisible();
    await press(page.getByRole("button", { name: text("payroll.action.work_out"), exact: true }));
    await expect(page.getByRole("cell", { name: person })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`run-${name}.png`), fullPage: true });
    await page.getByRole("cell", { name: person }).click();
    await expect(page.getByRole("heading", { name: person })).toBeVisible();
    await expect(page.getByText(/28[.,]075[.,]50/).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`payslip-${name}.png`), fullPage: true });

    // Reviewed and closed.
    await page.goBack();
    await expect(page.getByRole("heading", { name: month })).toBeVisible();
    await press(page.getByRole("button", { name: text("payroll.action.review"), exact: true }));
    await press(page.getByRole("button", { name: text("payroll.action.close"), exact: true }));
    await yes(page);
    await expect(page.getByText(text("payroll.state.closed")).first()).toBeVisible();
    await expect(page.getByRole("button", { name: text("payroll.action.work_out"), exact: true })).toBeHidden();
    await fits();
  });
}
