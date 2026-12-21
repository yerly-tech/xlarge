import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Visitors, the weighbridge and energy (spec 127), walked at a phone's width
// and a laptop's and photographed: a visitor expected, checked in and out; a
// truck weighed twice, its net read; and three electricity readings making
// the month's total. The moves from a wrong state, the sweep on the clock, a
// deletion twice and two workspaces are each module's `tests/`.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string, tour?: string): Promise<void> {
  const text = await labels(page);
  // Reception's list and the website's visitor list are both named Visitors
  // (spec 197), so the visitors module is reached by its surface id.
  const nav = page.getByRole("navigation", { name: text("shell.menu"), exact: true });
  const entry = tour ? nav.locator(`button[data-tour="${tour}"]`) : page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a visitor in and out, a truck weighed and the month's electricity (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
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

    // A visitor expected today, checked in and out.
    const visitor = `Eve Long ${stamp}`;
    await menu(page, text("visitors.nav.visitors"), "visitors.list");
    await page.getByRole("button", { name: text("visitors.action.expect"), exact: true }).click();
    const expecting = page.getByRole("dialog");
    await expecting.getByLabel(text("visitors.field.name"), { exact: true }).fill(visitor);
    await expecting.getByLabel(text("visitors.field.company"), { exact: true }).fill("Delta Labs");
    await expecting.getByRole("button", { name: text("visitors.action.expect"), exact: true }).click();
    await expect(page.getByRole("heading", { name: visitor })).toBeVisible();
    await page.getByRole("button", { name: text("visitors.action.check_in"), exact: true }).click();
    await expect(page.getByText(text("visitors.state.in"), { exact: true }).first()).toBeVisible();
    await page.getByRole("button", { name: text("visitors.action.check_out"), exact: true }).click();
    await expect(page.getByText(text("visitors.state.out"), { exact: true }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`visit-${name}.png`), fullPage: true });

    // A truck weighed in at 14,250 kg and again at 5,120 kg: 9,130 net.
    const plate = `34K${stamp.slice(-6)}`;
    await menu(page, text("weighbridge.nav.tickets"));
    await page.getByRole("button", { name: text("weighbridge.action.create"), exact: true }).click();
    const weighing = page.getByRole("dialog");
    await weighing.getByLabel(text("weighbridge.field.plate"), { exact: true }).fill(plate);
    await weighing.getByLabel(text("weighbridge.field.first_kg"), { exact: true }).fill("14250");
    await weighing.getByRole("button", { name: text("weighbridge.action.create"), exact: true }).click();
    await expect(page.getByText(plate, { exact: true }).first()).toBeVisible();
    // The scale arrives through the local device bridge (spec 192, group H).
    await expect(
      page.getByRole("button", { name: text("weighbridge.action.scale"), exact: true }),
    ).toBeVisible();
    await press(page.getByRole("button", { name: text("weighbridge.action.second"), exact: true }));
    const second = page.getByRole("dialog");
    await second.getByLabel(text("weighbridge.field.second_kg"), { exact: true }).fill("5120");
    await second.getByRole("button", { name: text("weighbridge.action.second"), exact: true }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    const listed = await call("weighbridge.list", { query: plate });
    expect(listed.rows[0].net).toBe(9130);
    await fits();
    await page.screenshot({ path: test.info().outputPath(`ticket-${name}.png`), fullPage: true });

    // Three readings of an electricity meter: the month's total on the chart.
    const meter = await call("equipment.create", { code: `ELEC-${stamp}`, name: `Mains ${stamp}`, meterUnit: "kwh" });
    for (const value of ["1200", "1350", "1525.5"]) {
      await call("equipment.record_reading", { id: meter.id, value });
    }
    await menu(page, text("equipment.nav.energy"));
    await expect(page.getByRole("cell", { name: `Mains ${stamp}`, exact: true })).toBeVisible();
    const energy = await call("equipment.energy", { unit: "kwh" });
    const mine = energy.items.find((one: { code: string }) => one.code === `ELEC-${stamp}`);
    expect(Number(mine.thisMonth)).toBe(325.5);
    await fits();
    await page.screenshot({ path: test.info().outputPath(`energy-${name}.png`), fullPage: true });
  });
}
