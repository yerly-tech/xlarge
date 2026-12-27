import { touch } from "./safir";
import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, pickLanguage, press, signIn, unique } from "./session";

// A form, its fields and its dialog (spec 213, phase 2, lane 2B): two columns
// from 1024 px with the buttons in view, one column on a phone with the
// buttons above the safe area, a required field said in words, a refusal with
// a mark beside its words, and a dialog 560 px wide on a laptop and the whole
// screen on a phone. "Yeni cari" is the spec's own example.

type Words = (code: string) => string;

/** The dictionary of one language, asked of the server like `labels`. */
async function wordsOf(page: Page, language: string): Promise<Words> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const dictionary: Record<string, string> = await response.json();
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`the ${language} dictionary has no text for ${code}`);
    return text;
  };
}

/** Sign in at this size and open "Yeni cari". */
async function openNewPartner(page: Page, width: number, height: number): Promise<Words> {
  await page.setViewportSize({ width, height });
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await page.getByRole("button", { name: text("partners.action.create"), exact: true }).click();
  await expect(page.getByLabel(text("partners.field.name"), { exact: true })).toBeVisible();
  return text;
}

/** How far the stuck footer's bottom is from the bottom of the shell's scroller:
 *  nothing of the form may scroll by under it. */
async function gapUnderFooter(page: Page): Promise<number> {
  return page.locator("main form .xl-form-footer").evaluate((footer) => {
    const main = footer.closest("main");
    if (!main) return Number.NaN;
    return Math.round(main.getBoundingClientRect().bottom - footer.getBoundingClientRect().bottom);
  });
}

/** The distinct left edges of the form's short fields, to the pixel. */
async function columnsOf(page: Page): Promise<number[]> {
  const lefts = await page
    .locator("main form .xl-form-grid .xl-field-short")
    .evaluateAll((fields) => fields.map((field) => Math.round(field.getBoundingClientRect().left)));
  return [...new Set(lefts)].sort((a, b) => a - b);
}

test("Yeni cari is two columns at 1280 px and its Save is in view without scrolling", async ({ page }) => {
  const text = await openNewPartner(page, 1280, 800);
  expect(await columnsOf(page)).toHaveLength(2);
  // A long field (the note) runs across both columns.
  const grid = page.locator("main form .xl-form-grid").first();
  const long = grid.locator(".xl-field-long").first();
  const [gridBox, longBox] = [await grid.boundingBox(), await long.boundingBox()];
  expect(gridBox && longBox && Math.abs(gridBox.width - longBox.width) <= 1, "a long field spans the form").toBe(true);
  // Nothing was scrolled to find it.
  expect(await page.locator("main").evaluate((main) => main.scrollTop)).toBe(0);
  const save = page.getByRole("button", { name: text("action.save"), exact: true });
  await expect(save).toBeInViewport({ ratio: 1 });
  // The form is taller than the screen, so its footer is stuck at the bottom,
  // with no strip under it where the boxes scroll by.
  expect(await gapUnderFooter(page)).toBe(0);
  // Primary first in reading order, Cancel (when there is one) after it.
  const footer = page.locator("main form .xl-form-footer");
  await expect(footer.locator("button").first()).toHaveText(text("action.save"));
});

test("on a phone the form is one column and its footer stays above the bottom", async ({ page }) => {
  const text = await openNewPartner(page, 390, 844);
  expect(await columnsOf(page)).toHaveLength(1);
  const footer = page.locator("main form .xl-form-footer");
  expect(await footer.evaluate((element) => getComputedStyle(element).position)).toBe("sticky");
  const save = page.getByRole("button", { name: text("action.save"), exact: true });
  await expect(save).toBeInViewport({ ratio: 1 });
  const box = await footer.boundingBox();
  expect(box, "the footer is drawn").not.toBeNull();
  expect(box!.y + box!.height).toBeLessThanOrEqual(844);
  expect(await gapUnderFooter(page)).toBe(0);
  // The safe area is the footer's own padding under its buttons (spec 078):
  // the stylesheet asks for it, whatever this browser's inset is.
  const asked = await page.evaluate(() =>
    Array.from(document.styleSheets).some((sheet) => {
      try {
        return Array.from(sheet.cssRules).some((rule) =>
          /\.xl-form-footer[^{]*\{[^}]*padding-bottom:[^;]*safe-area-inset-bottom/.test(rule.cssText),
        );
      } catch {
        return false;
      }
    }),
  );
  expect(asked, "the footer's padding keeps the buttons above the safe area").toBe(true);
  // A finger's target: the form's buttons keep the touch minimum on a phone.
  const height = await save.evaluate((button) => button.getBoundingClientRect().height);
  expect(height).toBeGreaterThanOrEqual(touch);
  // And the page does not scroll sideways.
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

for (const language of ["tr", "en"] as const) {
  test(`a required field says so in words (${language})`, async ({ page }) => {
    const turkish = await openNewPartner(page, 1280, 800);
    if (language !== "tr") await pickLanguage(page, language, turkish("shell.settings"));
    const text = await wordsOf(page, language);
    const name = page.getByLabel(text("partners.field.name"), { exact: true });
    await expect(name).toBeVisible();
    await expect(name).toHaveAttribute("aria-required", "true");
    // The name stays the label's words; the description says "required".
    await expect(name).toHaveAccessibleName(text("partners.field.name"));
    await expect(name).toHaveAccessibleDescription(text("field.required"));
  });
}

test("a required field sent empty shows its refusal with a mark, not colour alone", async ({ page }) => {
  const text = await openNewPartner(page, 1280, 800);
  await page.getByRole("button", { name: text("action.save"), exact: true }).click();
  const name = page.getByLabel(text("partners.field.name"), { exact: true });
  await expect(name).toHaveAttribute("aria-invalid", "true");
  const refusal = page.getByRole("alert").filter({ hasText: text("field.required") });
  await expect(refusal).toBeVisible();
  await expect(refusal.locator("svg")).toBeVisible();
  await expect(name).toHaveAccessibleDescription(text("field.required"));
});

for (const [width, height] of [
  [1280, 800],
  [390, 844],
] as const) {
  test(`a dialog is 560 px wide on a laptop and the whole screen on a phone (${width} px)`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const what = `Dialog ${unique()}`;
    const partner = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: "partners.create", context: { name: what, kind: "customer" } },
    });
    expect(partner.ok(), await partner.text()).toBeTruthy();
    await openEntry(page, text("partners.nav.partners"));
    await page.getByRole("cell", { name: what }).first().click();
    await expect(page.getByRole("heading", { level: 1, name: what })).toBeVisible({ timeout: 15_000 });
    await press(page.getByRole("button", { name: text("erasure.action.ask"), exact: true }));
    const dialog = page.getByRole("dialog", { name: text("erasure.action.ask") });
    await expect(dialog).toBeVisible();
    const box = await dialog.boundingBox();
    expect(box, "the dialog is drawn").not.toBeNull();
    if (width >= 1024) {
      expect(Math.round(box!.width)).toBe(560);
    } else {
      const viewport = await page.evaluate(() => window.innerWidth);
      expect(Math.round(box!.width)).toBe(viewport);
      expect(Math.round(box!.height)).toBeGreaterThanOrEqual(height - 1);
    }
    await expect(dialog.getByRole("button", { name: text("erasure.action.ask"), exact: true })).toBeInViewport();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  });
}
