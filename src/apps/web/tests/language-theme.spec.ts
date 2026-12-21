import type { Language } from "../src/languages";
import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  chooseTheme,
  doorOffers,
  frontDoor,
  labels,
  listedLanguages,
  openSettings,
  pickLanguage,
  signIn,
} from "./session";

// One tap for the language, and the theme beside it, on the door (spec 152).
// A first visit follows the browser and speaks English when this product does
// not. The button shows the code a tap switches to. Settings lists every
// language, by its own name and its code, and the three themes. No flag.
// Signed in, the bar has neither button: Settings is in the person's menu
// (spec 213, 1C).

test.setTimeout(180_000);

const WIDTHS = [1440, 390] as const;

function base(): string {
  const url = test.info().project.use.baseURL;
  if (!url) throw new Error("the walk has no base URL");
  return url;
}

async function words(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const dictionary = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

function switchTo(text: (code: string) => string, code: string): string {
  return text("shell.language.other").replace("{code}", code.toUpperCase());
}

async function noFlag(button: Locator): Promise<void> {
  await expect(button).toHaveText(/^[a-z]{2}$/);
  await expect(button.locator("img, svg")).toHaveCount(0);
  expect(await button.innerText()).not.toMatch(/\p{Regional_Indicator}/u);
  expect(await button.evaluate((el) => getComputedStyle(el).textTransform)).toBe("uppercase");
  await expect(button).not.toHaveAttribute("aria-haspopup", /.+/);
}

async function fits(page: Page, button: Locator): Promise<void> {
  const width = page.viewportSize()?.width ?? 0;
  const box = await button.evaluate((el) => el.getBoundingClientRect());
  expect(box.width).toBeGreaterThan(0);
  expect(box.width).toBeLessThan(80);
  expect(box.left).toBeGreaterThanOrEqual(0);
  expect(box.right).toBeLessThanOrEqual(width + 1);
}

/** The only button whose text is a language code. Settings is closed, so the
 *  list is not sitting on the bar. */
async function onlyCode(page: Page): Promise<void> {
  await expect(page.locator("button").filter({ hasText: /^[a-z]{2}$/ })).toHaveCount(1);
}

async function at(page: Page, width: number): Promise<void> {
  await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
}

test("a first visit follows the browser, and English when we do not speak it", async ({ browser }) => {
  const cases: { locale: string; language: string; other: string }[] = [
    { locale: "tr-TR", language: "tr", other: "en" },
    { locale: "de-DE", language: "de", other: "en" },
    { locale: "en-US", language: "en", other: "tr" },
    { locale: "fr-FR", language: "en", other: "tr" },
  ];
  for (const one of cases) {
    const context = await browser.newContext({ locale: one.locale, baseURL: base(), viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    try {
      await page.emulateMedia({ colorScheme: "light" });
      await page.goto("/");
      await expect(page.locator("html")).toHaveAttribute("lang", one.language);
      const text = await words(page, one.language);
      const button = page.getByRole("button", { name: switchTo(text, one.other), exact: true });
      await expect(button).toBeVisible();
      await expect(button).toHaveText(one.other);
      await noFlag(button);
      // Kept, and a reload does not ask.
      expect(await page.evaluate(() => localStorage.getItem("xlarge.language"))).toBe(one.language);
      await page.reload();
      await expect(page.locator("html")).toHaveAttribute("lang", one.language);
      await expect(button).toHaveText(one.other);
      await at(page, 390);
      await fits(page, button);
      await onlyCode(page);
      await at(page, 1440);
      await fits(page, button);
    } finally {
      await context.close();
    }
  }

  // No language at all, and a list whose first language we speak is not its first tag.
  const quiet = await browser.newContext({ locale: "fr-FR", baseURL: base(), viewport: { width: 390, height: 844 } });
  await quiet.addInitScript(() => {
    Object.defineProperty(navigator, "languages", { get: () => [] });
    Object.defineProperty(navigator, "language", { get: () => "" });
  });
  const quietPage = await quiet.newPage();
  try {
    await quietPage.goto("/");
    await expect(quietPage.locator("html")).toHaveAttribute("lang", "en");
    const english = await words(quietPage, "en");
    await expect(quietPage.getByRole("button", { name: switchTo(english, "tr"), exact: true })).toHaveText("tr");
  } finally {
    await quiet.close();
  }

  const listed = await browser.newContext({ locale: "fr-FR", baseURL: base(), viewport: { width: 1440, height: 900 } });
  await listed.addInitScript(() => {
    Object.defineProperty(navigator, "languages", { get: () => ["fr-FR", "de-DE"] });
    Object.defineProperty(navigator, "language", { get: () => "fr-FR" });
  });
  const listedPage = await listed.newPage();
  try {
    await listedPage.goto("/");
    await expect(listedPage.locator("html")).toHaveAttribute("lang", "de");
  } finally {
    await listed.close();
  }

  // A language already remembered is kept, whatever the browser says now.
  const kept = await browser.newContext({ locale: "fr-FR", baseURL: base(), viewport: { width: 390, height: 844 } });
  await kept.addInitScript(() => localStorage.setItem("xlarge.language", "de"));
  const keptPage = await kept.newPage();
  try {
    await keptPage.goto("/");
    await expect(keptPage.locator("html")).toHaveAttribute("lang", "de");
    await keptPage.reload();
    await expect(keptPage.locator("html")).toHaveAttribute("lang", "de");
  } finally {
    await kept.close();
  }
});

test("the front page follows the same first visit", async ({ browser }) => {
  for (const width of WIDTHS) {
    const context = await browser.newContext({
      locale: "fr-FR",
      baseURL: base(),
      viewport: { width, height: width === 1440 ? 900 : 844 },
    });
    const page = await context.newPage();
    try {
      const offers = await doorOffers(page);
      await page.route("**/api/v1/demo", (route) => {
        if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
        return route.fulfill({ json: {} });
      });
      await page.goto("/");
      await expect(page.locator("html")).toHaveAttribute("lang", "en");
      const english = await words(page, "en");
      await expect(page.getByRole("heading", { level: 1, name: english("demo.page.title") })).toBeVisible();
      const button = page.getByRole("button", { name: switchTo(english, "tr"), exact: true });
      await expect(button).toHaveText("tr");
      await noFlag(button);
      await fits(page, button);
      await onlyCode(page);
    } finally {
      await context.close();
    }
  }
});

async function registry(page: Page): Promise<Language[]> {
  const response = await page.request.get("/api/v1/languages");
  expect(response.ok()).toBeTruthy();
  return (await response.json()).languages;
}

async function listedCodes(page: Page, settings: string, language: string): Promise<string[]> {
  const panel = await openSettings(page, settings);
  await expect(panel.getByRole("list", { name: language })).toBeVisible();
  return listedLanguages(panel);
}

test("an unavailable registry leaves the shipped languages in Settings", async ({ page }) => {
  await page.route("**/api/v1/languages", (route) => route.fulfill({ status: 503 }));
  await page.goto("/");
  const text = await labels(page);
  expect(await listedCodes(page, text("shell.settings"), text("shell.language"))).toEqual(["tr", "en", "de"]);
});

test("a registry that never answers leaves the shipped languages in Settings", async ({ page }) => {
  // The route is left hanging: the client's own limit must end the wait.
  await page.route("**/api/v1/languages", () => {});
  await page.goto("/");
  const text = await labels(page);
  expect(await listedCodes(page, text("shell.settings"), text("shell.language"))).toEqual(["tr", "en", "de"]);
});

test("the full device tag survives a reload with another device language", async ({ page }) => {
  const languages = await registry(page);
  languages.push({ tag: "de-CH", endonym: "Schweizer Hochdeutsch", direction: "ltr" });
  await page.route("**/api/v1/languages", (route) => route.fulfill({ json: { languages } }));
  const german = await page.request.get("/api/v1/i18n/de");
  const dictionary = await german.json();
  await page.route("**/api/v1/i18n/de-CH**", (route) => route.fulfill({ json: dictionary }));
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "languages", { value: sessionStorage.changed ? ["en"] : ["de-ch"] });
    sessionStorage.changed = "yes";
  });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("lang", "de-CH");
  expect(await page.evaluate(() => localStorage.getItem("xlarge.language"))).toBe("de-CH");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "de-CH");
});

test("one tap swaps the pair on the door, and Settings lists the languages and the themes", { tag: "@path" }, async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  const turkish = await labels(page);
  await expect(page.getByLabel(turkish("auth.field.email"))).toBeVisible();

  for (const width of WIDTHS) {
    await at(page, width);
    const button = page.getByRole("button", { name: switchTo(turkish, "en"), exact: true });
    await expect(button).toHaveText("en");
    await noFlag(button);
    await fits(page, button);
    await onlyCode(page);
    const codes = await listedCodes(page, turkish("shell.settings"), turkish("shell.language"));
    const languages = await registry(page);
    expect(codes).toEqual(languages.map(({ tag }) => tag));
    const panel = page.getByRole("dialog", { name: turkish("shell.settings") });
    for (const { tag, endonym } of languages) {
      await expect(panel.locator(`button[data-language="${tag}"] span`).first()).toHaveText(endonym);
    }
    for (const name of ["shell.theme.system", "shell.theme.light", "shell.theme.dark"]) {
      await expect(panel.getByRole("button", { name: turkish(name), exact: true })).toBeVisible();
    }
    await page.keyboard.press("Escape");
    await expect(panel).toBeHidden();
  }

  // One tap, and the tap's code is what the button showed.
  await page.getByRole("button", { name: switchTo(turkish, "en"), exact: true }).click();
  const english = await words(page, "en");
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByRole("button", { name: english("auth.action.sign_in"), exact: true })).toBeVisible();
  const back = page.getByRole("button", { name: switchTo(english, "tr"), exact: true });
  await expect(back).toHaveText("tr");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(back).toHaveText("tr");

  // Settings makes the chosen language the one being read, and the button
  // keeps the one before.
  await pickLanguage(page, "de", english("shell.settings"));
  const german = await words(page, "de");
  await expect(page.locator("html")).toHaveAttribute("lang", "de");
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
  await expect(page.getByRole("button", { name: switchTo(german, "en"), exact: true })).toHaveText("en");
  await at(page, 390);
  await fits(page, page.getByRole("button", { name: switchTo(german, "en"), exact: true }));
  await onlyCode(page);
});

test("the theme cycles on the door and in Settings, and a dark page does not flash light", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  const text = await labels(page);
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  const html = page.locator("html");
  const scheme = () => page.locator("meta[name=color-scheme]");
  const theme = () => page.getByRole("button", { name: new RegExp(`^${text("shell.theme")}`) });

  await expect(html).not.toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "light dark");
  await theme().click();
  await expect(html).not.toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "light");
  await theme().click();
  await expect(html).toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "dark");
  await page.reload({ waitUntil: "domcontentloaded" });
  expect(await page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(true);
  await expect(scheme()).toHaveAttribute("content", "dark");

  await theme().click();
  await expect(html).not.toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "light dark");
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(html).toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "light dark");

  await page.getByRole("button", { name: text("shell.settings"), exact: true }).click();
  const panel = page.getByRole("dialog", { name: text("shell.settings") });
  await panel.getByRole("button", { name: text("shell.theme.light"), exact: true }).click();
  await expect(html).not.toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "light");
  await expect(panel.getByRole("button", { name: text("shell.theme.light"), exact: true })).toHaveAttribute(
    "aria-current",
    "true",
  );
  await page.reload();
  await expect(html).not.toHaveClass(/dark/);
  await expect(scheme()).toHaveAttribute("content", "light");
  await at(page, 390);
  await expect(theme()).toBeVisible();
});

test("the front page has the same corner", async ({ page }) => {
  const offers = await doorOffers(page);
  await page.route("**/api/v1/demo", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
    return route.fulfill({ json: {} });
  });
  await page.emulateMedia({ colorScheme: "light" });
  await page.goto("/");
  const turkish = await labels(page);
  await expect(page.getByRole("heading", { level: 1, name: turkish("demo.page.title") })).toBeVisible();

  for (const width of WIDTHS) {
    await at(page, width);
    const button = page.getByRole("button", { name: switchTo(turkish, "en"), exact: true });
    await noFlag(button);
    await fits(page, button);
    await onlyCode(page);
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(1);
  }

  await page.getByRole("button", { name: switchTo(turkish, "en"), exact: true }).click();
  const english = await words(page, "en");
  await expect(page.getByRole("heading", { level: 1, name: english("demo.page.title") })).toBeVisible();
  await expect(page.getByRole("button", { name: switchTo(english, "tr"), exact: true })).toHaveText("tr");

  await pickLanguage(page, "de", english("shell.settings"));
  const german = await words(page, "de");
  await expect(page.getByRole("heading", { level: 1, name: german("demo.page.title") })).toBeVisible();
  await at(page, 390);
  await noFlag(page.getByRole("button", { name: switchTo(german, "en"), exact: true }));

  const theme = page.getByRole("button", { name: new RegExp(`^${german("shell.theme")}`) });
  await theme.click();
  await theme.click();
  await expect(page.locator("html")).toHaveClass(/dark/);
  await page.reload({ waitUntil: "domcontentloaded" });
  expect(await page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(true);
  await page.getByRole("button", { name: german("shell.settings"), exact: true }).click();
  const panel = page.getByRole("dialog", { name: german("shell.settings") });
  expect(await listedLanguages(panel)).toEqual((await registry(page)).map(({ tag }) => tag));
  await expect(panel.getByRole("button", { name: german("shell.theme.dark"), exact: true })).toBeVisible();
});

test("the signed-in bar has no language or theme button, and Settings lists however many the server has", async ({
  page,
}) => {
  const languages = await registry(page);
  // Lengthen the registry until Settings offers a search box.
  for (const tag of ["fr", "es", "it", "nl", "pl"]) {
    languages.push({ tag, endonym: tag, direction: "ltr" });
  }
  await page.route("**/api/v1/languages", (route) => route.fulfill({ json: { languages } }));
  await page.emulateMedia({ colorScheme: "light" });
  await signIn(page);
  const turkish = await labels(page);
  const header = page.locator("header");

  for (const width of WIDTHS) {
    await at(page, width);
    // The bar is quiet: no code to tap and no theme to cycle (spec 213, 1C).
    await expect(header.locator("button").filter({ hasText: /^[a-z]{2}$/ })).toHaveCount(0);
    await expect(header.getByRole("button", { name: new RegExp(`^${turkish("shell.theme")}`) })).toHaveCount(0);
    const panel = await openSettings(page, turkish("shell.settings"));
    for (const heading of ["shell.language", "shell.theme", "shell.density"]) {
      await expect(panel.getByRole("heading", { name: turkish(heading), exact: true })).toBeVisible();
    }
    expect(await listedLanguages(panel)).toEqual(languages.map(({ tag }) => tag));
    // Each by its own name, so a person finds theirs in any language.
    await expect(panel.locator('button[data-language="de"]')).toContainText("Deutsch");
    await expect(panel.locator('button[data-language="tr"]')).toHaveAttribute("aria-current", "true");
    const search = panel.getByRole("searchbox", { name: turkish("shell.language.search") });
    await search.fill("deu");
    expect(await listedLanguages(panel)).toEqual(["de"]);
    await search.fill("");
    for (const name of ["shell.theme.system", "shell.theme.light", "shell.theme.dark"]) {
      await expect(panel.getByRole("button", { name: turkish(name), exact: true })).toBeVisible();
    }
    // Inside the screen, at a phone's width too.
    const box = await panel.boundingBox();
    expect(box?.x ?? -1).toBeGreaterThanOrEqual(0);
    expect((box?.x ?? 0) + (box?.width ?? 0)).toBeLessThanOrEqual(width + 1);
    await page.keyboard.press("Escape");
    await expect(panel).toBeHidden();
    await expect(page.locator("#xl-account")).toBeFocused();
  }

  await pickLanguage(page, "en", turkish("shell.settings"));
  const english = await words(page, "en");
  await expect(page.getByRole("button", { name: english("shell.account"), exact: true })).toBeVisible();
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");

  await chooseTheme(page, english("shell.settings"), english("shell.theme.dark"));
  await expect(page.locator("html")).toHaveClass(/dark/);
  await page.reload({ waitUntil: "domcontentloaded" });
  expect(await page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(true);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});
