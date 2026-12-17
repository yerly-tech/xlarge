import AxeBuilder from "@axe-core/playwright";
import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// The summary screen as tiles (spec 213, 3A): Today and the management
// overview at a laptop's 1280×800 show at least four tiles and a chart above
// the fold, no card inside a card, a count of nought in words rather than a
// large 0, and a change whose arrow is named with its direction; on a 390 px
// phone the tiles stand in one column and the page never scrolls sideways.

type Words = (code: string) => string;

/** WCAG 2.2 A and AA, as a11y.spec.ts scans. */
const TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

/** axe over what the screen draws below the top bar, light and dark: the
 *  tiles, their words, their changes and the groups' headings. A change of
 *  theme reaches a button's text before its background, so the scan is asked
 *  again for a few seconds: a colour caught halfway passes once it lands, a
 *  real violation stays and fails. */
async function scanBothThemes(page: Page, screen: string): Promise<void> {
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await expect(async () => {
      const found = await new AxeBuilder({ page }).include("main").withTags(TAGS).analyze();
      const broken = found.violations.map((violation) => ({
        rule: violation.id,
        impact: violation.impact,
        where: violation.nodes.slice(0, 4).map((node) => `${node.target.join(" ")} ${node.failureSummary ?? ""}`),
      }));
      expect(broken, `${screen} ${scheme}: ${JSON.stringify(broken, null, 2)}`).toEqual([]);
    }).toPass({ timeout: 5_000 });
  }
  await page.emulateMedia({ colorScheme: "light" });
}

async function act(page: Page, token: string, action: string, context: Record<string, unknown>): Promise<void> {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
}

/** What a summary screen must never draw: a card inside a card, and a tile
 *  whose figure is a bare nought. */
async function oneLevelAndNoBareNought(page: Page): Promise<void> {
  const main = page.locator("main");
  await expect(main.locator(".xl-card .xl-card"), "a card inside a card").toHaveCount(0);
  for (const figure of await main.locator(".xl-tile-figure").allTextContents()) {
    expect(figure.trim(), "a count of nought is said in words").not.toBe("0");
  }
}

/** How many tiles and charts are wholly inside the window. */
async function aboveTheFold(page: Page): Promise<{ tiles: number; charts: number }> {
  return page.evaluate(() => {
    const fold = window.innerHeight;
    const inView = (element: Element) => {
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.top >= 0 && box.bottom <= fold;
    };
    const main = document.querySelector("main") ?? document.body;
    const tiles = [...main.querySelectorAll("[data-xl-tile], figure.xl-chart")].filter(inView).length;
    const charts = [...main.querySelectorAll("figure.xl-chart")].filter(inView).length;
    return { tiles, charts };
  });
}

async function today(page: Page, text: Words): Promise<void> {
  await openEntry(page, text("shell.nav.dashboard"), text);
  await expect(page.getByRole("heading", { name: text("shell.title.dashboard"), level: 1 })).toBeVisible();
  await expect(page.locator("main [data-xl-tile]").first()).toBeVisible();
  await expect(page.locator("main figure.xl-chart").first()).toBeVisible();
}

test("Today and the overview are a grid of tiles, one card deep (spec 213, 3A)", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);

  // Revenue on two days of their own, far from what other walks post: the
  // day after is half as much again as the day before.
  const stamp = unique();
  const before = "2031-03-01";
  const after = "2031-03-02";
  for (const [day, amount] of [
    [before, "100"],
    [after, "150"],
  ] as const) {
    await act(page, token, "accounting.add_simple_entry", {
      day,
      description: `Tiles walk ${stamp} ${day}`,
      debitAccount: "100",
      creditAccount: "600",
      amount,
    });
  }

  // Today: the person's waiting work and the modules' figures as tiles, and
  // the calibration chart, above the fold.
  await today(page, text);
  // The module cards arrive after the screen; their tiles are counted once
  // they are drawn.
  await expect.poll(async () => (await aboveTheFold(page)).tiles, { message: "tiles above the fold on Today" }).toBeGreaterThanOrEqual(4);
  await expect.poll(async () => (await aboveTheFold(page)).charts, { message: "a chart above the fold on Today" }).toBeGreaterThanOrEqual(1);
  await oneLevelAndNoBareNought(page);
  // Tiles side by side: a number is a quarter of the width, not a row.
  await expect
    .poll(() =>
      page.evaluate(() => {
        const tile = document.querySelector("main [data-xl-tile]");
        const board = document.querySelector("main [data-xl-board]");
        return tile && board ? tile.getBoundingClientRect().width / board.getBoundingClientRect().width : 1;
      }),
    )
    .toBeLessThan(1 / 3);
  await scanBothThemes(page, "Today");

  // The management overview, for the one day: the revenue against the day
  // before, up by half, and no calibration done on it, in words.
  await openEntry(page, text("shell.nav.overview"), text);
  await expect(page.getByRole("heading", { name: text("shell.title.overview"), level: 1 })).toBeVisible();
  await page.getByRole("combobox", { name: text("period.field.period") }).selectOption("between");
  await page.getByLabel(text("period.field.from")).fill(after);
  await page.getByLabel(text("period.field.to")).fill(after);
  await page.getByRole("button", { name: text("period.action.show"), exact: true }).click();

  const revenue = page.locator("main [data-xl-tile]").filter({ hasText: text("accounting.metric.revenue") });
  await expect(revenue.locator('[data-xl-change="up"]')).toBeVisible();
  await expect(revenue.getByRole("img", { name: "+50%" })).toBeVisible();
  await expect(revenue.locator('[data-xl-change="up"]')).toHaveClass(/text-xl-success/);

  const done = page.locator("main [data-xl-tile]").filter({ hasText: text("calibration.metric.done") });
  await expect(done.locator("[data-xl-tile-none]")).toHaveText(text("list.empty"));
  await expect(done.locator(".xl-tile-figure")).toHaveCount(0);

  await expect.poll(async () => (await aboveTheFold(page)).tiles, { message: "tiles above the fold on the overview" }).toBeGreaterThanOrEqual(4);
  await oneLevelAndNoBareNought(page);
  await scanBothThemes(page, "the overview");
});

test("on a 390 px phone the tiles are one column and nothing scrolls sideways (spec 213, 3A)", { tag: "@path" }, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  const text = await labels(page);
  await today(page, text);

  const lefts = await page
    .locator("main [data-xl-tile]")
    .evaluateAll((tiles) => tiles.map((tile) => Math.round(tile.getBoundingClientRect().left)));
  expect(lefts.length).toBeGreaterThanOrEqual(2);
  expect(new Set(lefts).size, "every tile starts at the same left edge").toBe(1);
  const sideways = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(sideways).toBeLessThanOrEqual(0);
  await oneLevelAndNoBareNought(page);
});
