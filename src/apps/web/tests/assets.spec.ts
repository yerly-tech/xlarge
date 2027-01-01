import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Fixed assets and vehicles (spec 114), walked at a phone's width and a
// laptop's and photographed: an asset registered with its plan, handed over
// to a member of staff; a vehicle registered, given a driver and a fuel entry,
// and a lower odometer refused. The plan's cents, the month posted once,
// retirement, the inspection's bell and eight at once are
// `assets/tests/rules.rs`, `vehicles/tests/rules.rs`, `assets_walks.rs` and
// `just rehearse fleet`.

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
  test(`an asset with its plan handed over, a vehicle with its logbook (${name})`, async ({ page }) => {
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
    const holder = `Holder ${stamp}`;
    await call("employees.create", { name: holder });

    // An asset, its plan of 36 months.
    await menu(page, text("assets.nav.assets"));
    await press(page.getByRole("button", { name: text("assets.action.create"), exact: true }));
    const writing = page.getByRole("dialog");
    const code = `DB-${stamp}`;
    await writing.getByLabel(text("assets.field.code"), { exact: true }).fill(code);
    await writing.getByLabel(text("assets.field.name"), { exact: true }).fill("Laptop");
    await writing
      .getByRole("combobox", { name: text("assets.field.category"), exact: true })
      .selectOption({ label: text("assets.category.computers") });
    await writing.getByLabel(text("assets.field.acquired_on"), { exact: true }).fill("2026-08-20");
    await expect(writing.getByLabel(text("assets.field.first_month"), { exact: true })).toHaveValue("2026-08");
    await writing.getByLabel(text("assets.field.cost"), { exact: true }).fill("12000");
    await writing.getByLabel(text("assets.field.life_months"), { exact: true }).fill("36");
    await writing.getByRole("button", { name: text("assets.action.create"), exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: code })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: "2026-09" }).first()).toContainText("333");
    await fits();

    // Handed over.
    await press(page.getByRole("button", { name: text("assets.action.hand_over"), exact: true }));
    const handing = page.getByRole("dialog");
    await handing
      .getByRole("combobox", { name: text("assets.field.holder"), exact: true })
      .selectOption({ label: holder });
    await handing.getByRole("button", { name: text("assets.action.hand_over"), exact: true }).click();
    await expect(page.getByRole("cell", { name: holder, exact: true }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`asset-${name}.png`), fullPage: true });

    // A vehicle, a driver and a fuel entry.
    await menu(page, text("vehicles.nav.vehicles"));
    await press(page.getByRole("button", { name: text("vehicles.action.create"), exact: true }));
    const adding = page.getByRole("dialog");
    const plate = `34 V ${stamp.slice(-6)}`;
    const chassis = `WV${stamp.slice(-6)}`;
    await adding.getByLabel(text("vehicles.field.plate"), { exact: true }).fill(plate);
    await adding.getByLabel(text("vehicles.field.make"), { exact: true }).fill("Fiat");
    await adding.getByLabel(text("vehicles.field.model"), { exact: true }).fill("Doblo");
    await adding.getByLabel(text("vehicles.field.year"), { exact: true }).fill("2022");
    await adding.getByLabel(text("vehicles.field.chassis"), { exact: true }).fill(chassis);
    await adding.getByLabel(text("vehicles.field.odometer"), { exact: true }).fill("48200");
    await adding.getByRole("button", { name: text("vehicles.action.create"), exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: plate })).toBeVisible();
    await expect(page.getByRole("main").getByText(chassis, { exact: true })).toBeVisible();
    await expect(page.getByRole("main").getByText(text("vehicles.field.fuel"), { exact: true })).toBeVisible();
    await expect(page.getByRole("main").getByText(text("vehicles.field.next_driver"), { exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("vehicles.action.set_driver"), exact: true }));
    const driving = page.getByRole("dialog");
    await driving
      .getByRole("combobox", { name: text("vehicles.field.driver"), exact: true })
      .selectOption({ label: holder });
    await driving.getByRole("button", { name: text("vehicles.action.set_driver"), exact: true }).click();
    await expect(page.getByRole("cell", { name: holder, exact: true }).first()).toBeVisible();
    await press(page.getByRole("button", { name: text("vehicles.action.add_log"), exact: true }));
    const logging = page.getByRole("dialog");
    await logging.getByLabel(text("vehicles.field.odometer"), { exact: true }).fill("48650");
    await logging.getByLabel(text("vehicles.field.litres"), { exact: true }).fill("42.5");
    await logging.getByLabel(text("vehicles.field.amount"), { exact: true }).fill("1950");
    await logging.getByRole("button", { name: text("vehicles.action.add_log"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: text("vehicles.kind.fuel") }).first()).toBeVisible();
    // A lower odometer is refused, by name.
    await press(page.getByRole("button", { name: text("vehicles.action.add_log"), exact: true }));
    const again = page.getByRole("dialog");
    await again.getByLabel(text("vehicles.field.odometer"), { exact: true }).fill("48000");
    await again.getByLabel(text("vehicles.field.litres"), { exact: true }).fill("5");
    await again.getByRole("button", { name: text("vehicles.action.add_log"), exact: true }).click();
    const refusal = text("vehicles.odometer_back").split(":")[0] ?? "";
    await expect(page.getByText(refusal, { exact: false }).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`vehicle-${name}.png`), fullPage: true });
  });
}
