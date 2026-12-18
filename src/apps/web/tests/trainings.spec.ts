import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Trainings, certificates and badges (spec 120), walked at a phone's width and
// a laptop's and photographed: a forklift licence recorded for somebody with
// its expiry ten days on, found among those due; a badge added and awarded;
// both on the person's staff card. The twelve-month training, the bell to the
// person and their manager, corrections and two workspaces are
// `trainings/tests/rules.rs`.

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
  test(`a certificate due, a badge awarded, both on the card (${name})`, async ({ page }) => {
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
    const person = `Dora ${stamp}`;
    const card = await call("employees.create", { name: person });
    const day = (offset: number) => {
      const at = new Date(Date.now() + offset * 86_400_000);
      return `${at.getFullYear()}-${String(at.getMonth() + 1).padStart(2, "0")}-${String(at.getDate()).padStart(2, "0")}`;
    };
    const licence = `Forklift ${stamp}`;
    await call("trainings.add_record", {
      employee: card.id,
      title: licence,
      completedOn: day(-365),
      expiresOn: day(10),
    });

    // Among those due within thirty days.
    await menu(page, text("trainings.nav.records"));
    await page
      .getByRole("combobox", { name: text("trainings.field.standing"), exact: true })
      .selectOption({ label: text("trainings.standing.due") });
    await page.getByRole("button", { name: text("trainings.action.show"), exact: true }).click();
    const row = page.getByRole("row").filter({ hasText: licence });
    await expect(row.getByText(text("trainings.standing.due"), { exact: true })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`records-${name}.png`), fullPage: true });

    // A badge, awarded to Dora.
    const badge = `Helper ${stamp}`;
    await menu(page, text("trainings.nav.badges"));
    await page.getByRole("button", { name: text("trainings.action.add_badge"), exact: true }).click();
    const adding = page.getByRole("dialog");
    await adding.getByLabel(text("trainings.field.badge"), { exact: true }).fill(badge);
    await adding.getByRole("button", { name: text("trainings.action.add_badge"), exact: true }).click();
    await expect(page.getByRole("cell", { name: badge, exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("trainings.action.award"), exact: true }));
    const awarding = page.getByRole("dialog");
    await awarding
      .getByRole("combobox", { name: text("trainings.field.badge"), exact: true })
      .selectOption({ label: badge });
    await awarding
      .getByRole("combobox", { name: text("trainings.field.employee"), exact: true })
      .selectOption({ label: person });
    await awarding.getByRole("button", { name: text("trainings.action.award"), exact: true }).click();
    await fits();

    // Both on her card.
    await menu(page, text("employees.nav.employees"));
    await page.getByPlaceholder(text("list.search")).fill(person);
    await page.getByRole("cell", { name: person, exact: true }).first().click();
    await expect(page.getByRole("cell", { name: licence, exact: true }).first()).toBeVisible();
    await expect(page.getByRole("cell", { name: badge, exact: true }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`card-${name}.png`), fullPage: true });
  });
}
