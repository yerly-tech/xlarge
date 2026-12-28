import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_EMAIL, labels, press, revealEntry, signIn, unique } from "./session";

// Meetings (spec 124), walked at a phone's width and a laptop's and
// photographed: a meeting planned, somebody invited, an action item decided
// and the meeting held with its minutes; the item on one's own list, overdue,
// closed and reopened. Moves from a stale version, a deletion twice, the
// bell on the clock and two workspaces are `meetings/tests/rules.rs`.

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
  test(`a meeting held with its minutes and an action item closed (${name})`, async ({ page }) => {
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
    const ada = `ada-${stamp}@example.com`;
    await call("identity.invite", { email: ada, name: `Ada ${stamp}`, role: "staff" });
    const yes = () =>
      page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();

    // A meeting planned.
    const title = `Quality review ${stamp}`;
    await menu(page, text("meetings.nav.meetings"));
    await press(page.getByRole("button", { name: text("meetings.action.create"), exact: true }));
    const planning = page.getByRole("dialog");
    await planning.getByLabel(text("meetings.field.title"), { exact: true }).fill(title);
    await planning.getByLabel(text("meetings.field.starts_at"), { exact: true }).fill("2030-03-10T09:30");
    await planning.getByLabel(text("meetings.field.place"), { exact: true }).fill("Room 2");
    await planning.getByLabel(text("meetings.field.agenda"), { exact: true }).fill("The audit plan");
    await planning.getByRole("button", { name: text("meetings.action.create"), exact: true }).click();
    await expect(page.getByRole("heading", { name: title })).toBeVisible();

    // Ada invited; an action item for the one writing, due long ago.
    await press(page.getByRole("button", { name: text("meetings.action.invite"), exact: true }));
    const inviting = page.getByRole("dialog");
    await inviting
      .getByRole("combobox", { name: text("meetings.field.person"), exact: true })
      .selectOption({ label: ada });
    await inviting.getByRole("button", { name: text("meetings.action.invite"), exact: true }).click();
    await expect(page.getByRole("cell", { name: ada, exact: true })).toBeVisible();
    const item = `Send the audit plan ${stamp}`;
    await press(page.getByRole("button", { name: text("meetings.action.add_action"), exact: true }));
    const deciding = page.getByRole("dialog");
    await deciding.getByLabel(text("meetings.field.text"), { exact: true }).fill(item);
    await deciding
      .getByRole("combobox", { name: text("meetings.field.responsible"), exact: true })
      .selectOption({ label: DEVELOPER_EMAIL });
    await deciding.getByLabel(text("meetings.field.due_on"), { exact: true }).fill("2026-01-05");
    await deciding.getByRole("button", { name: text("meetings.action.add_action"), exact: true }).click();
    await expect(page.getByRole("cell", { name: item, exact: true })).toBeVisible();
    await fits();

    // Held, with its minutes.
    await press(page.getByRole("button", { name: text("meetings.action.hold"), exact: true }));
    const holding = page.getByRole("dialog");
    await holding.getByLabel(text("meetings.field.minutes"), { exact: true }).fill("The audit moves to November.");
    await holding.getByRole("button", { name: text("meetings.action.hold"), exact: true }).click();
    await yes();
    await expect(page.getByText(text("meetings.state.held"), { exact: true }).first()).toBeVisible();
    await expect(page.getByText("The audit moves to November.")).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`meeting-${name}.png`), fullPage: true });

    // On one's own list, overdue; closed, then reopened.
    await menu(page, text("meetings.nav.actions"));
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    const row = page.getByRole("row").filter({ hasText: item });
    await expect(row.getByText(text("meetings.standing.overdue"), { exact: true })).toBeVisible();
    await row.getByRole("cell", { name: item, exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: item })).toBeVisible();
    // Close and reopen alternate as the first action. Closing also removes
    // Delete, so the phone's More button goes away with the old header.
    const close = page.getByRole("button", { name: text("meetings.action.close_action"), exact: true });
    const reopen = page.getByRole("button", { name: text("meetings.action.reopen_action"), exact: true });
    await close.click();
    await expect(reopen).toBeVisible();
    await expect(page.getByText(text("meetings.standing.closed"), { exact: true }).first()).toBeVisible();
    await reopen.click();
    await expect(close).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`action-${name}.png`), fullPage: true });
  });
}
