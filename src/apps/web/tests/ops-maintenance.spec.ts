import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Maintenance and a repair's label (spec 178), walked at a phone's width and
// a laptop's: a request moves onto a stage the workspace named, the calendar
// shows the preventive work a due plan raised, and a repair opens its label.
// The books, a short spare and the invoice stay in `repair.spec.ts`.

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

/** The first of this month, so a due day stays on the month the calendar opens. */
function firstOfThisMonth(): string {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-01`;
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a request changes stage, the calendar shows the due work, a repair has its label (${name})`, async ({
    page,
  }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const stamp = unique();
    const code = `EQ${stamp}`.slice(0, 20);
    // turkish-on-purpose: a stage name as a Turkish workshop writes it.
    const stageName = `Parça ${stamp}`;
    const work = `Seal ${stamp}`;
    const planTitle = `Service ${stamp}`;
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    // The requests list opens as a board, because it groups by state; the walk
    // reads rows, so it asks for the list after every save that redraws it.
    const showRows = async () => {
      // A list that groups by a state opens as a board, and the walk reads
      // rows. The first toggle belongs to the screen's own list; a second
      // one under it is the record's activities.
      const list = page.getByRole("button", { name: text("list.rows"), exact: true }).first();
      if (await list.isVisible()) await list.click();
    };
    const asList = async () => {
      // The save lands back on the requests screen; the list's toggle must be
      // the one it drew, not the one still on screen while the answer arrives.
      await expect(
        page.getByRole("heading", { level: 1, name: text("equipment.title.requests"), exact: true }),
      ).toBeVisible();
      await showRows();
    };

    await menu(page, text("equipment.nav.equipment"));
    await press(page.getByRole("button", { name: text("equipment.action.create"), exact: true }));
    await expect(page.getByRole("heading", { level: 1, name: text("equipment.title.form"), exact: true })).toBeVisible();
    await page.getByLabel(text("equipment.field.code"), { exact: true }).fill(code);
    await page.getByLabel(text("equipment.field.name"), { exact: true }).fill(`Pump ${stamp}`);
    await page.getByRole("button", { name: text("action.save"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: code })).toBeVisible();

    await menu(page, text("equipment.nav.stages"));
    await press(page.getByRole("button", { name: text("equipment.action.add_stage"), exact: true }));
    const adding = page.getByRole("dialog");
    await adding.getByLabel(text("equipment.field.stage_name"), { exact: true }).fill(stageName);
    await adding.getByRole("button", { name: text("equipment.action.add_stage"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: stageName })).toBeVisible();

    await menu(page, text("equipment.nav.requests"));
    await expect(
      page.getByRole("heading", { level: 1, name: text("equipment.title.requests"), exact: true }),
    ).toBeVisible();
    await press(page.getByRole("button", { name: text("equipment.action.create_request"), exact: true }));
    await expect(
      page.getByRole("heading", { level: 1, name: text("equipment.title.request_form"), exact: true }),
    ).toBeVisible();
    await page.getByRole("combobox", { name: text("equipment.field.equipment"), exact: true }).selectOption({
      label: code,
    });
    await page.getByLabel(text("equipment.field.title"), { exact: true }).fill(work);
    await page.getByRole("button", { name: text("action.save"), exact: true }).click();
    await asList();
    const asked = page.getByRole("row").filter({ hasText: work });
    await expect(asked).toBeVisible();
    await expect(asked).toContainText(text("equipment.stage.new"));

    await press(page.getByRole("button", { name: text("equipment.action.move_request"), exact: true }));
    await expect(
      page.getByRole("heading", { level: 1, name: text("equipment.title.move_request"), exact: true }),
    ).toBeVisible();
    await page.getByRole("combobox", { name: text("equipment.field.request"), exact: true }).selectOption({
      label: work,
    });
    await page.getByRole("combobox", { name: text("equipment.field.stage"), exact: true }).selectOption({
      label: stageName,
    });
    await page.getByRole("button", { name: text("action.save"), exact: true }).click();
    await asList();
    await expect(asked).toContainText(stageName);
    await fits();
    await page.screenshot({ path: test.info().outputPath(`stage-${name}.png`), fullPage: true });

    await menu(page, text("equipment.nav.plans"));
    await press(page.getByRole("button", { name: text("equipment.action.create_plan"), exact: true }));
    await expect(
      page.getByRole("heading", { level: 1, name: text("equipment.title.plan_form"), exact: true }),
    ).toBeVisible();
    await page.getByRole("combobox", { name: text("equipment.field.equipment"), exact: true }).selectOption({
      label: code,
    });
    await page.getByLabel(text("equipment.field.title"), { exact: true }).fill(planTitle);
    await page.getByLabel(text("equipment.field.interval_days"), { exact: true }).fill("30");
    await page.getByLabel(text("equipment.field.next_due_on"), { exact: true }).fill(firstOfThisMonth());
    await page.getByRole("button", { name: text("action.save"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: planTitle })).toBeVisible();
    // The plans heading is already visible. Wait for the write before
    // asking the calendar for the requests it created.
    const raised = page.waitForResponse((response) =>
      response.url().endsWith("/api/v1/action") &&
      response.request().postDataJSON()?.action?.name === "equipment.raise_due_requests",
    );
    await press(page.getByRole("button", { name: text("equipment.action.raise_due"), exact: true }));
    expect((await raised).ok()).toBeTruthy();
    await expect(page.getByRole("heading", { level: 1, name: text("equipment.title.plans"), exact: true })).toBeVisible();

    await menu(page, text("equipment.nav.calendar"));
    const chip = page.getByRole("button", { name: new RegExp(planTitle) }).filter({ visible: true });
    await expect(chip).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`calendar-${name}.png`), fullPage: true });

    const unit = `RP${stamp}`.slice(0, 20);
    await call("products.create", { sku: unit, name: `Pump ${unit}`, unit: "PCS" });
    await menu(page, text("repair.nav.orders"));
    await press(page.getByRole("button", { name: text("repair.action.open"), exact: true }));
    const opening = page.getByRole("dialog");
    await opening.getByLabel(text("repair.field.product"), { exact: true }).fill(unit);
    await opening.getByLabel(text("repair.field.description"), { exact: true }).fill("Label walk");
    await opening.getByRole("button", { name: text("repair.action.open"), exact: true }).click();
    const heading = page.getByRole("heading", { level: 1 }).filter({ hasText: /TMR-\d{4}-\d{4}/ });
    await expect(heading).toBeVisible();
    const orderCode = ((await heading.innerText()).match(/TMR-\d{4}-\d{4}/) ?? [])[0];
    expect(orderCode).toBeTruthy();
    await press(page.getByRole("button", { name: text("repair.action.print_label"), exact: true }));
    await expect(page.getByRole("heading", { level: 1, name: text("repair.title.label"), exact: true })).toBeVisible();
    await showRows();
    await expect(page.getByRole("cell", { name: orderCode, exact: true })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`label-${name}.png`), fullPage: true });
  });
}
