import { expect, test, type Locator, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// Charts on real screens (spec 038; spec 213, 3B). The first screen's donut:
// the instruments under calibration control, by what the calibration lock
// says of them, with their total in the middle. The energy screen's bars:
// twelve months of a meter's use. Every mark is reached with Tab, in order,
// wears the focus ring, and is named with its label and its value, the same
// words the table one press away holds. Walked at a phone width and a laptop
// width, and photographed.
//
// No screen draws a line yet, and no month is a long label, so two walks give
// the energy screen's own answer a change on its way to the client: the
// chart's kind (a line), or its months' labels (long ones). The server, the
// data and the drawing are otherwise the real ones.

function actions(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
    return answer.json();
  };
}

/** Every object in an answer, depth first. */
function each(node: unknown, visit: (object: Record<string, unknown>) => void): void {
  if (Array.isArray(node)) {
    for (const item of node) each(item, visit);
  } else if (node !== null && typeof node === "object") {
    visit(node as Record<string, unknown>);
    for (const item of Object.values(node)) each(item, visit);
  }
}

// Finish outstanding chart requests before the browser closes.
test.afterEach(async ({ page }) => {
  await page.unrouteAll({ behavior: "wait" });
});

/** Change the answers that draw the energy chart before the client reads them. */
async function changeEnergy(page: Page, change: (object: Record<string, unknown>) => void): Promise<void> {
  await page.route("**/api/v1/action", async (route) => {
    const response = await route.fetch();
    const body = await response.text();
    if (!body.includes("equipment.title.energy_by_month") && !body.includes('"months"')) {
      await route.fulfill({ response, body });
      return;
    }
    const answer: unknown = JSON.parse(body);
    each(answer, change);
    await route.fulfill({ response, json: answer });
  });
}

/** A meter with three readings, so this month's bar is not zero. */
async function meter(page: Page, token: string): Promise<void> {
  const act = actions(page, token);
  const stamp = unique();
  const made = await act("equipment.create", { code: `CHART-${stamp}`, name: `Chart meter ${stamp}`, meterUnit: "kwh" });
  for (const value of ["1000", "1100", "1250.5"]) await act("equipment.record_reading", { id: made.id, value });
}

/**
 * Tab from the chart's caption through each of its marks, in order: each one
 * is focused, wears the ring, and shows its name in the readout. Then one more
 * Tab reaches the numbers, and one press opens their table. Returns the marks'
 * names and the table's rows, as "label: value".
 */
async function walkMarks(page: Page, chart: Locator, numbers: string): Promise<{ names: string[]; rows: string[] }> {
  const marks = chart.locator(".xl-chart-mark");
  const count = await marks.count();
  expect(count, "a chart with marks").toBeGreaterThan(0);
  // Sequential focus starts where the person clicked: the caption.
  await chart.locator("figcaption").click();
  const names: string[] = [];
  for (let at = 0; at < count; at += 1) {
    await page.keyboard.press("Tab");
    const mark = marks.nth(at);
    await expect(mark, `mark ${at + 1} of ${count} is focused`).toBeFocused();
    // A stop in the page's order for every browser: Chromium alone also
    // focuses a shape that listens for focus, so the attribute is read too.
    await expect(mark).toHaveAttribute("tabindex", "0");
    await expect(mark.locator(".xl-chart-ring"), "the focused mark wears the ring").toBeVisible();
    const name = (await mark.getAttribute("aria-label")) ?? "";
    expect(name, "a mark is named by its label and its value").toMatch(/^.+: \S/);
    await expect(mark).toHaveAccessibleName(name);
    await expect(chart.locator("[data-xl-chart-readout]")).toHaveText(name);
    names.push(name);
  }
  await page.keyboard.press("Tab");
  const summary = chart.locator("summary");
  // The numbers are a native `summary`: one named control, opened with Enter.
  await expect(summary).toHaveAccessibleName(numbers);
  await expect(summary).toBeFocused();
  await page.keyboard.press("Enter");
  const table = chart.getByRole("table");
  await expect(table).toBeVisible();
  const rows = await table
    .getByRole("row")
    .evaluateAll((all) => all.map((row) => [...row.querySelectorAll("td")].map((cell) => cell.textContent ?? "").join(": ")));
  return { names, rows };
}

/** Standing bars' labels, each clear of the next: the rule that chose to stand
 *  read their room right. Lying bars have a row each, so they cannot meet. */
async function labelsApart(chart: Locator): Promise<void> {
  const standing = chart.locator('[data-xl-bars="standing"]');
  if ((await standing.count()) === 0) return;
  const boxes = await standing.locator("text").evaluateAll((all) =>
    all.map((text) => {
      const box = text.getBoundingClientRect();
      return { left: box.left, right: box.right, words: text.textContent ?? "" };
    }),
  );
  for (let at = 1; at < boxes.length; at += 1) {
    const [before, after] = [boxes[at - 1]!, boxes[at]!];
    expect(before.right, `"${before.words}" runs into "${after.words}"`).toBeLessThanOrEqual(after.left);
  }
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`the first screen draws the calibration donut with its total (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const act = actions(page, token);
    const stamp = unique();
    const code = `CH-${stamp}`;
    await act("equipment.create", { code, name: `Chart balance ${stamp}` });
    await act("calibration.enrol", { equipment: code, intervalDays: 365 });

    // The first screen again, with what was just made on it.
    await page.goto("/");
    const calibration = page.getByRole("figure").filter({ hasText: text("calibration.title.by_status") });
    await expect(calibration).toBeVisible({ timeout: 15_000 });
    await expect(calibration.getByText(text("calibration.status.missing"), { exact: true }).first()).toBeVisible();

    // The total in the middle is the sum of the shares.
    const figures = await act("calibration.figures", {});
    const total = (figures.byStatus as { value: unknown }[]).reduce((sum, point) => sum + Number(point.value), 0);
    expect(total).toBeGreaterThan(0);
    const middle = calibration.locator("[data-xl-chart-total]");
    await expect(middle).toBeVisible();
    expect((await middle.textContent())?.replace(/\D/g, "")).toBe(String(total));

    // Each slice from the keyboard, named as its row in the table.
    const { names, rows } = await walkMarks(page, calibration, text("chart.numbers"));
    expect(names).toEqual(rows);
    expect(names.some((one) => one.startsWith(`${text("calibration.status.missing")}: `))).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`charts-${name}.png`), fullPage: true });
  });

  test(`the energy screen's bars, each from the keyboard (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    await meter(page, token);
    await openEntry(page, text("equipment.nav.energy"), text);
    const chart = page.getByRole("figure").filter({ hasText: text("equipment.title.energy_by_month") });
    await expect(chart).toBeVisible({ timeout: 15_000 });
    await expect(chart.locator('[data-xl-chart="bars"]')).toBeVisible();
    await expect(chart.locator(".xl-chart-mark")).toHaveCount(12);
    // Standing or lying, by the months' labels and the room: never run together.
    await labelsApart(chart);

    const { names, rows } = await walkMarks(page, chart, text("chart.numbers"));
    expect(names).toEqual(rows);
    // This month's bar holds the readings just made: its value is not nought.
    expect(names.at(-1)?.replace(/^.*: /, "").replace(/\D/g, "").replace(/^0+/, "")).not.toBe("");
    await page.screenshot({ path: test.info().outputPath(`charts-bars-${name}.png`), fullPage: true });
  });

  test(`bars with short labels stand, each label clear of the next (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    await meter(page, token);
    // "2026-11" becomes "11": two letters fit under a twelfth of the card.
    await changeEnergy(page, (object) => {
      if (!Array.isArray(object.months)) return;
      object.months = object.months.map((month: { label: string }) => ({ ...month, label: month.label.slice(5) }));
    });
    await openEntry(page, text("equipment.nav.energy"), text);
    const chart = page.getByRole("figure").filter({ hasText: text("equipment.title.energy_by_month") });
    await expect(chart.locator('[data-xl-bars="standing"]')).toBeVisible({ timeout: 15_000 });
    await labelsApart(chart);
    const bar = chart.locator(".xl-chart-mark").last().locator("rect[fill]");
    const box = await bar.boundingBox();
    expect(box && box.height > box.width, `a standing bar: ${JSON.stringify(box)}`).toBe(true);
    const { names, rows } = await walkMarks(page, chart, text("chart.numbers"));
    expect(names).toEqual(rows);
    await page.screenshot({ path: test.info().outputPath(`charts-standing-${name}.png`), fullPage: true });
  });

  test(`bars with long labels lie down (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    await meter(page, token);
    await changeEnergy(page, (object) => {
      if (!Array.isArray(object.months)) return;
      object.months = object.months.map((month: { label: string }) => ({
        ...month,
        label: `Main building electricity meter, ${month.label}`,
      }));
    });
    await openEntry(page, text("equipment.nav.energy"), text);
    const chart = page.getByRole("figure").filter({ hasText: text("equipment.title.energy_by_month") });
    await expect(chart.locator('[data-xl-bars="lying"]')).toBeVisible({ timeout: 15_000 });
    // A lying bar is wider than it is tall, and its whole label is in its name.
    const bar = chart.locator(".xl-chart-mark").last().locator("rect[fill]");
    const box = await bar.boundingBox();
    expect(box && box.width > box.height, `a lying bar: ${JSON.stringify(box)}`).toBe(true);
    const { names, rows } = await walkMarks(page, chart, text("chart.numbers"));
    expect(names).toEqual(rows);
    expect(names.every((one) => one.startsWith("Main building electricity meter, "))).toBe(true);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`charts-lying-${name}.png`), fullPage: true });
  });
}

test("a line's points, each from the keyboard", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  await meter(page, token);
  await changeEnergy(page, (object) => {
    if (object.kind === "bars") object.kind = "line";
  });
  await openEntry(page, text("equipment.nav.energy"), text);
  const chart = page.getByRole("figure").filter({ hasText: text("equipment.title.energy_by_month") });
  await expect(chart.locator('[data-xl-chart="line"]')).toBeVisible({ timeout: 15_000 });
  await expect(chart.locator(".xl-chart-mark")).toHaveCount(12);
  const { names, rows } = await walkMarks(page, chart, text("chart.numbers"));
  expect(names).toEqual(rows);
  await page.screenshot({ path: test.info().outputPath("charts-line-desktop.png"), fullPage: true });
});
