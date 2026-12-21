import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Announcements (spec 128), walked at a phone's width and a laptop's and
// photographed: an announcement for everybody written pinned, on the first
// screen, opened, and its receipts read by its writer. A department's
// audience, two opens at once, the bell on its day and two workspaces are
// `communication/tests/rules.rs`.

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
  test(`a pinned announcement written, read and its receipts seen (${name})`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    const title = `The canteen closes early ${stamp}`;
    await menu(page, text("communication.nav.board"));
    await page.getByRole("button", { name: text("communication.action.create"), exact: true }).click();
    const writing = page.getByRole("dialog");
    await writing.getByLabel(text("communication.field.title"), { exact: true }).fill(title);
    await writing.getByLabel(text("communication.field.body"), { exact: true }).fill("On Friday at 14:00.");
    await writing.getByLabel(text("communication.field.pinned"), { exact: true }).check();
    await writing.getByRole("button", { name: text("communication.action.create"), exact: true }).click();
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await expect(page.getByText("On Friday at 14:00.")).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`announcement-${name}.png`), fullPage: true });

    // Its receipts: the writer's own view.
    await press(page.getByRole("button", { name: text("communication.action.receipts"), exact: true }));
    await expect(page.getByRole("heading", { name: text("communication.title.receipts") })).toBeVisible();
    await fits();

    // On the board, pinned first.
    await menu(page, text("communication.nav.board"));
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    await expect(page.getByRole("cell", { name: title, exact: true })).toBeVisible();
    await fits();
  });
}
