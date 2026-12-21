import { compactRow, listRow, touch } from "./safir";
import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// A list's look (spec 213, 2A): one tool bar, a header that stays in view,
// rows the density sizes, an active filter as a chip, and cards on a phone.
// Cariler and Kalibrasyon are the two lists the spec measures.

type Text = (code: string) => string;

async function mustWork(page: Page, token: string, action: string, context: unknown) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  const body = await answer.json();
  expect(answer.status(), `${action}: ${JSON.stringify(body)}`).toBe(200);
  return body;
}

/** Enough rows in both lists that a screen cannot hold them all. */
async function fill(page: Page, token: string, stamp: string): Promise<void> {
  // An instrument's code as a lab writes one: short, and never broken.
  const short = stamp.slice(-5);
  for (let index = 0; index < 24; index += 1) {
    const n = String(index).padStart(2, "0");
    await mustWork(page, token, "partners.create", { name: `Table ${stamp} ${n}` });
    const code = `TB${short}-${n}`;
    await mustWork(page, token, "equipment.create", { code, name: `Table instrument ${n}` });
    await mustWork(page, token, "calibration.enrol", { equipment: code, intervalDays: 365 });
  }
}

/** The rows of the screen's first list that are wholly in view. */
async function rowsInView(page: Page): Promise<number> {
  return page.locator("main table.xl-list-table").first().evaluate((table) => {
    const main = table.closest("main");
    const top = main ? main.getBoundingClientRect().top : 0;
    const bottom = Math.min(window.innerHeight, main ? main.getBoundingClientRect().bottom : window.innerHeight);
    return [...table.querySelectorAll("tbody tr")].filter((row) => {
      const box = row.getBoundingClientRect();
      return box.height > 0 && box.top >= top && box.bottom <= bottom + 0.5;
    }).length;
  });
}

async function noSidewaysScroll(page: Page): Promise<void> {
  const over = await page.evaluate(() => {
    const main = document.querySelector("main");
    return {
      page: document.documentElement.scrollWidth - window.innerWidth,
      main: main ? main.scrollWidth - main.clientWidth : 0,
    };
  });
  expect(over.page, "the page scrolls sideways").toBeLessThanOrEqual(0);
  expect(over.main, "the main area scrolls sideways").toBeLessThanOrEqual(0);
}

const lists = [
  { entry: "partners.nav.partners", title: "partners.title.list" },
  { entry: "calibration.nav.calibrations", title: "calibration.title.list" },
] as const;

async function open(page: Page, text: Text, list: (typeof lists)[number]): Promise<void> {
  await openEntry(page, text(list.entry));
  await expect(page.getByRole("heading", { name: text(list.title) }).first()).toBeVisible();
  await expect(page.locator("main [aria-busy='true']")).toHaveCount(0);
}

test("a list has one bar, a header that stays, and twelve rows or sixteen compact at 1280×800", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  await fill(page, token, unique());

  for (const list of lists) {
    await page.evaluate(() => document.documentElement.classList.remove("compact"));
    await open(page, text, list);
    const table = page.locator("main table.xl-list-table").first();
    await expect(table.locator("tbody tr").nth(15)).toBeVisible();

    // One bar holds the search box and every tool the list has.
    const bar = page.locator("main .xl-list-bar").first();
    await expect(bar.getByRole("searchbox", { name: text("list.search") })).toBeVisible();
    for (const tool of ["list.group", "list.pivot", "list.filters"]) {
      await expect(bar.getByRole("button", { name: text(tool), exact: true })).toBeVisible();
    }
    await expect(page.locator("main .xl-list-bar")).toHaveCount(1);

    // Comfortable: twelve single-line rows are in view.
    const height = await table.locator("tbody tr").first().evaluate((row) => row.getBoundingClientRect().height);
    expect(Math.round(height), `${list.entry}: a comfortable row`).toBe(listRow);
    expect(await rowsInView(page), `${list.entry}: rows in view, comfortable`).toBeGreaterThanOrEqual(12);

    // Compact: 32 px, and sixteen.
    await page.evaluate(() => document.documentElement.classList.add("compact"));
    const compact = await table.locator("tbody tr").first().evaluate((row) => row.getBoundingClientRect().height);
    expect(Math.round(compact), `${list.entry}: a compact row`).toBe(compactRow);
    expect(await rowsInView(page), `${list.entry}: rows in view, compact`).toBeGreaterThanOrEqual(16);

    // The header row stays in view while the rows scroll under it.
    const header = table.locator("thead th").first();
    const before = await header.evaluate((cell) => cell.getBoundingClientRect().top);
    await page.locator("main").evaluate((main) => main.scrollBy(0, 400));
    await expect
      .poll(() => page.locator("main").evaluate((main) => main.scrollTop))
      .toBeGreaterThan(0);
    const mainTop = await page.locator("main").evaluate((main) => main.getBoundingClientRect().top);
    const after = await header.evaluate((cell) => cell.getBoundingClientRect().top);
    expect(after, `${list.entry}: the header is in view`).toBeGreaterThanOrEqual(mainTop - 1);
    expect(after, `${list.entry}: the header stayed`).toBeLessThanOrEqual(Math.max(before, mainTop + 1));
    await page.locator("main").evaluate((main) => main.scrollTo(0, 0));
  }
  await page.evaluate(() => document.documentElement.classList.remove("compact"));
});

test("an active grouping and a saved filter show as chips that one press removes", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const stamp = unique();
  await fill(page, token, stamp);
  await open(page, text, lists[0]);
  const bar = page.locator("main .xl-list-bar").first();
  const chips = page.locator("main .xl-list-chip");
  await expect(chips).toHaveCount(0);

  // A grouping, chosen in the Group popover.
  await bar.getByRole("button", { name: text("list.group"), exact: true }).click();
  const grouping = page.getByRole("dialog", { name: text("list.group") });
  await expect(grouping).toBeVisible();
  await grouping.getByLabel(text("list.group_by"), { exact: true }).selectOption({ index: 1 });
  await grouping.getByRole("button", { name: text("list.group"), exact: true }).click();
  await expect(grouping).toBeHidden();
  await expect(chips).toHaveCount(1);
  await expect(chips.first()).toContainText(text("list.group_by"));
  await chips.first().click();
  await expect(chips).toHaveCount(0);
  await expect(page.locator("main table.xl-list-table tbody tr").first()).toBeVisible();

  // A saved filter: the words in the box, kept, then chosen again.
  const search = bar.getByRole("searchbox", { name: text("list.search") });
  await search.fill(`Table ${stamp}`);
  await expect(page.locator("main table.xl-list-table tbody tr")).toHaveCount(24);
  const name = `Filter ${stamp}`;
  await bar.getByRole("button", { name: text("list.filters"), exact: true }).click();
  const saved = page.getByRole("dialog", { name: text("list.filters") });
  await saved.getByLabel(text("list.filter_name"), { exact: true }).fill(name);
  await saved.getByRole("button", { name: text("list.save_filter"), exact: true }).click();
  await expect(saved.getByRole("option", { name: new RegExp(name) })).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(saved).toBeHidden();
  await search.fill("");

  await bar.getByRole("button", { name: text("list.filters"), exact: true }).click();
  const kept = await saved.locator("option", { hasText: name }).getAttribute("value");
  if (!kept) throw new Error("the saved filter is not offered");
  await saved.getByLabel(text("list.filters"), { exact: true }).selectOption(kept);
  await expect(chips).toHaveCount(1);
  await expect(chips.first()).toContainText(name);
  await expect(search).toHaveValue(`Table ${stamp}`);
  await chips.first().click();
  await expect(chips).toHaveCount(0);
  await expect(search).toHaveValue("");
});

test("a list with no rows draws the shared empty state, not a bare table", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const text = await labels(page);
  await open(page, text, lists[0]);
  const search = page.locator("main .xl-list-bar").first().getByRole("searchbox", { name: text("list.search") });
  await search.fill(`No such partner ${unique()}`);
  await expect(page.locator("main table.xl-list-table tbody tr")).toHaveCount(0);
  const empty = page.locator("main .xl-list-box [data-xl-empty]");
  await expect(empty).toBeVisible();
  await expect(empty).toContainText(text("list.empty"));
});

test("an empty list offers the screen's first action in its empty state", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const text = await labels(page);
  await open(page, text, lists[0]);
  const search = page.locator("main .xl-list-bar").first().getByRole("searchbox", { name: text("list.search") });
  await search.fill(`No such partner ${unique()}`);
  const empty = page.locator("main .xl-list-box [data-xl-empty]");
  await expect(empty).toBeVisible();
  await expect(
    empty.getByRole("button", { name: text("partners.action.create"), exact: true }),
  ).toBeVisible();
});

for (const width of [390, 360]) {
  test(`at ${width} px a list is cards, the page does not scroll sideways, and a card opens its record`, async ({ page }) => {
    test.setTimeout(150_000);
    await page.setViewportSize({ width, height: 844 });
    const token = await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    await fill(page, token, stamp);

    for (const list of lists) {
      await open(page, text, list);
      const cards = page.locator("main table.xl-list-table tbody tr[data-opens]");
      await expect(cards.first()).toBeVisible();
      // A card, not a row of a table: one column, its header out of sight.
      expect(await cards.first().evaluate((row) => getComputedStyle(row).display)).toBe("grid");
      const header = await page
        .locator("main table.xl-list-table thead")
        .first()
        .evaluate((head) => head.getBoundingClientRect().height);
      expect(header, "the header row is out of sight").toBeLessThanOrEqual(1);
      await noSidewaysScroll(page);
      const card = cards.first().boundingBox();
      expect((await card)?.height ?? 0, "a card is a finger's target").toBeGreaterThanOrEqual(touch);
    }

    // A card opens what its row opens: the partner's own screen.
    await open(page, text, lists[0]);
    await page.getByRole("searchbox", { name: text("list.search") }).fill(`Table ${stamp} 07`);
    const card = page.locator("main table.xl-list-table tbody tr[data-opens]").filter({ hasText: `Table ${stamp} 07` });
    // The narrowed answer has arrived: this card is the only one.
    await expect(page.locator("main table.xl-list-table tbody tr[data-opens]")).toHaveCount(1);
    await expect(card).toHaveCount(1);
    const box = await card.boundingBox();
    if (!box) throw new Error("the card has no box");
    // Tapped beside its title, not on it: the whole card is the target.
    await page.mouse.click(box.x + box.width - 8, box.y + box.height - 8);
    await expect(page.getByRole("heading", { level: 1, name: text("partners.title.partner") })).toBeVisible();
    await expect(page.getByRole("main").getByText(`Table ${stamp} 07`).first()).toBeVisible();
    await noSidewaysScroll(page);

    // The table returns at 640 px.
    await page.setViewportSize({ width: 640, height: 844 });
    await open(page, text, lists[0]);
    const row = page.locator("main table.xl-list-table tbody tr").first();
    expect(await row.evaluate((element) => getComputedStyle(element).display)).toBe("table-row");
    await expect(page.locator("main table.xl-list-table thead th").first()).toBeVisible();
  });
}
