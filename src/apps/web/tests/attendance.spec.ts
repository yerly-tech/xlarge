import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_EMAIL, labels, press, revealEntry, signIn, unique, workspaceToday } from "./session";

// Attendance (spec 112), walked at a phone's width and a laptop's and
// photographed: a day on the clock, a leave request asked and approved, and
// a shift with somebody on it. Working days, overlaps, balances, handovers,
// corrections and the rehearsal of eight at once are
// `attendance/tests/rules.rs` and `just rehearse leave`.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name, year] of [
  [390, 844, "phone", "2031"],
  [1280, 800, "desktop", "2032"],
] as const) {
  test(`a day on the clock, leave asked and approved, a shift planned (${name})`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    const heading = (state: string) =>
      expect(page.getByRole("heading").getByText(text(`attendance.now.${state}`))).toBeVisible();

    // A day on the clock.
    await menu(page, text("attendance.nav.clock"));
    await press(page.getByRole("button", { name: text("attendance.action.clock_in"), exact: true }));
    await heading("in");
    await press(page.getByRole("button", { name: text("attendance.action.start_break"), exact: true }));
    await heading("on_break");
    await press(page.getByRole("button", { name: text("attendance.action.end_break"), exact: true }));
    await heading("in");
    await press(page.getByRole("button", { name: text("attendance.action.clock_out"), exact: true }));
    await heading("out");
    await expect(page.getByRole("cell", { name: text("attendance.line.break"), exact: true }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`clock-${name}.png`), fullPage: true });

    // Leave asked: Friday to Monday, two working days.
    await menu(page, text("attendance.nav.leave"));
    await press(page.getByRole("button", { name: text("attendance.action.ask_leave"), exact: true }));
    const asking = page.getByRole("dialog");
    // A leave request names its type (spec 178): one approval is enough for
    // sick leave, so the single approval below lands on "approved".
    await asking.getByRole("combobox", { name: text("attendance.field.leave_kind") }).selectOption("sick");
    await asking.getByLabel(text("attendance.field.from"), { exact: true }).fill(`${year}-03-07`);
    await asking.getByLabel(text("attendance.field.to"), { exact: true }).fill(`${year}-03-10`);
    await asking.getByRole("button", { name: text("attendance.action.ask_leave"), exact: true }).click();
    const asked = page.getByRole("row").filter({ hasText: text("attendance.state.asked") }).first();
    await expect(asked).toBeVisible();
    await fits();

    // Approved by a manager, on everybody's leave.
    await menu(page, text("attendance.nav.requests"));
    await page.getByRole("searchbox", { name: text("list.search") }).fill(DEVELOPER_EMAIL.split("@")[0] ?? "");
    await page
      .getByRole("row")
      .filter({ hasText: text("attendance.state.asked") })
      .first()
      .click();
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(DEVELOPER_EMAIL) })).toBeVisible();
    await press(page.getByRole("button", { name: text("attendance.action.approve"), exact: true }));
    await expect(page.getByRole("heading").getByText(text("attendance.state.approved"))).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`request-${name}.png`), fullPage: true });

    // A shift, and somebody on it.
    await menu(page, text("attendance.nav.roster"));
    await press(page.getByRole("button", { name: text("attendance.action.add_shift"), exact: true }));
    const shift = `Night ${stamp}`;
    const adding = page.getByRole("dialog");
    await adding.getByLabel(text("attendance.field.shift"), { exact: true }).fill(shift);
    await adding.getByLabel(text("attendance.field.starts"), { exact: true }).fill("22:00");
    await adding.getByLabel(text("attendance.field.ends"), { exact: true }).fill("06:00");
    await adding.getByRole("button", { name: text("attendance.action.add_shift"), exact: true }).click();
    await expect(page.getByRole("cell", { name: shift, exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("attendance.action.put_on"), exact: true }));
    const putting = page.getByRole("dialog");
    await putting
      .getByRole("combobox", { name: text("attendance.field.person"), exact: true })
      .selectOption({ label: DEVELOPER_EMAIL });
    const today = await workspaceToday(page, token);
    await putting.getByLabel(text("attendance.field.day"), { exact: true }).fill(today);
    await putting
      .getByRole("combobox", { name: text("attendance.field.shift"), exact: true })
      .selectOption({ label: shift });
    await putting.getByRole("button", { name: text("attendance.action.put_on"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: shift }).filter({ hasText: DEVELOPER_EMAIL }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`roster-${name}.png`), fullPage: true });
  });
}
