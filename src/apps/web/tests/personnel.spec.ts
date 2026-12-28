import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique, workspaceToday } from "./session";

// The personnel card and the org chart (spec 118), walked at a phone's width
// and a laptop's and photographed: three levels of who reports to whom on the
// org chart; a staff card's personnel card with its work e-mail corrected in
// place and a school added; and the week's birthdays on the first screen.
// Who may read a personnel card, the blood group's health readers, erasure and
// four eyes before leaving are the modules' own tests and
// `personnel_walks.rs`.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`the org chart, a personnel card and the week's birthdays (${name})`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    const call = async (action: string, context: Record<string, unknown>) => {
      const response = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${token}` },
        data: { surfaceId: "", action, context },
      });
      expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
      return response.json();
    };

    // Three levels: Ada, Bob under her, Cem under him.
    const ada = await call("employees.create", { name: `Ada ${stamp}` });
    const bob = await call("employees.create", { name: `Bob ${stamp}`, manager: ada.id });
    await call("employees.create", { name: `Cem ${stamp}`, manager: bob.id });
    await menu(page, text("employees.nav.org_chart"));
    await expect(page.getByRole("heading", { level: 1, name: text("employees.title.org_chart") })).toBeVisible();
    await expect(page.getByRole("cell", { name: `Ada ${stamp}`, exact: true })).toBeVisible();
    await expect(page.getByRole("cell", { name: `· Bob ${stamp}`, exact: true })).toBeVisible();
    await expect(page.getByRole("cell", { name: `· · Cem ${stamp}`, exact: true })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`org-chart-${name}.png`), fullPage: true });

    // A leap year also admits a birthday on 29 February.
    const today = await workspaceToday(page, token);
    const month = today.slice(5, 7);
    const day = today.slice(8);
    const born = `1992-${month}-${day}`;
    await call("personnel.update", { id: ada.id, version: 0, birthDay: born });

    // Her card: the work e-mail corrected in place, a school added.
    await menu(page, text("employees.nav.employees"));
    await page.getByPlaceholder(text("list.search")).fill(`Ada ${stamp}`);
    // Bob's row names her as his manager: hers is the first.
    await page.getByRole("cell", { name: `Ada ${stamp}`, exact: true }).first().click();
    await expect(page.getByRole("heading", { name: `Ada ${stamp}` })).toBeVisible();
    await page
      .getByTitle(text("detail.correct").replace("{field}", text("personnel.field.work_email")), { exact: true })
      .click();
    const box = page.getByLabel(text("personnel.field.work_email"), { exact: true });
    await box.fill(`ada.${stamp}@example.com`);
    await box.press("Enter");
    await expect(page.getByText(`ada.${stamp}@example.com`, { exact: true })).toBeVisible();
    await page.getByRole("button", { name: text("personnel.action.add_school"), exact: true }).click();
    const adding = page.getByRole("dialog");
    await adding.getByLabel(text("personnel.field.school"), { exact: true }).fill("University of London");
    await adding.getByLabel(text("personnel.field.year"), { exact: true }).fill("2012");
    await adding.getByRole("button", { name: text("personnel.action.add_school"), exact: true }).click();
    await expect(page.getByRole("cell", { name: "University of London", exact: true })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`personnel-${name}.png`), fullPage: true });

    await menu(page, text("shell.nav.dashboard"));
    // The birthdays block alone. A search of the whole page for "1992" also
    // matched the name: its stamp is the millisecond clock, and on some
    // seconds that number contains those digits. The cell is the day and the
    // month, in Turkish, which is the language this walk's browser is set to.
    const week = page.locator("section").filter({
      has: page.getByRole("heading", { level: 2, name: text("personnel.title.birthdays"), exact: true }),
    });
    const row = week.getByRole("row").filter({
      has: page.getByRole("cell", { name: `Ada ${stamp}`, exact: true }),
    });
    await expect(row.getByRole("cell", { name: `${day}/${month}`, exact: true })).toBeVisible();
    await fits();
  });
}
