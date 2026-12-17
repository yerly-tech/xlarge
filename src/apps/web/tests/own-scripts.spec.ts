import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Own scripts (spec 135 and 136), walked at a phone's width and a laptop's.
// What a script does is proved by the server's walks (`scripts_walks.rs`).

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`own scripts (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    await menu(page, text("scripts.nav.list"));
    await expect(page.getByRole("heading", { name: text("scripts.title.list") })).toBeVisible();
    await page.getByRole("button", { name: text("scripts.title.form"), exact: true }).click();
    const form = page.getByRole("dialog");
    await form.getByLabel(text("scripts.field.name"), { exact: true }).fill(`Note ${stamp}`);
    await form.getByLabel(text("scripts.field.text"), { exact: true }).fill("1 + 1");
    await form.getByRole("button", { name: text("scripts.action.create"), exact: true }).click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByRole("cell", { name: `Note ${stamp}` })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`own-scripts-${name}.png`), fullPage: true });

    await page.getByRole("cell", { name: `Note ${stamp}` }).click();
    await expect(page.getByRole("heading", { name: `Note ${stamp}` })).toBeVisible();
    await press(page.getByRole("button", { name: text("scripts.action.approve"), exact: true }));
    const confirming = page.getByRole("alertdialog");
    if (await confirming.isVisible()) {
      await confirming.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    }
    await expect(page.getByRole("cell", { name: text("scripts.status.approved"), exact: true })).toBeVisible();
    await fits();
  });
}
