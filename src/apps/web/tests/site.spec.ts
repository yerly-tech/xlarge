import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { doorOffers, frontDoor, labels, pickLanguage, type DoorOffer } from "./session";

// The site's pages (spec 145 E): the catalog, the kinds, the trial, and
// the price list. Pictures of the price list land in their own folder.
// Amounts are the published list's, never a number written here.

test.setTimeout(360_000);

// Under test-results/, which git ignores: a sandboxed run may refuse to make
// a folder in the home directory, and the failure would be the path's.
const SHOTS = join("test-results", "site-pages");
const PRICING = join("test-results", "site-pricing");

type PriceLine = {
  app: string | null;
  bundle: string | null;
  amount: number;
  quarter: number;
  year: number;
  outsideCap: boolean;
};
type PriceBody = {
  currency: string;
  list: {
    cap: number;
    quarter: number;
    year: number;
    lines: PriceLine[];
  } | null;
};

function countryOf(language: string): string {
  if (language === "tr") return "TR";
  if (language === "de") return "DE";
  return "US";
}

/** The same split the page uses: minor units, two to the currency, then the
 *  browser's own currency format. Node's formatter is not the page's. */
async function shownMoney(page: Page, amount: number, currency: string, language: string): Promise<string> {
  return page.evaluate(
    ({ amount, currency, language }) => {
      const negative = amount < 0;
      const minor = Math.abs(Math.trunc(amount));
      const text = `${negative ? "-" : ""}${Math.trunc(minor / 100)}.${String(minor % 100).padStart(2, "0")}`;
      return new Intl.NumberFormat(language, { style: "currency", currency }).format(text as unknown as number);
    },
    { amount, currency, language },
  );
}

async function priceList(page: Page, country: string): Promise<PriceBody> {
  const response = await page.request.get(`/api/v1/prices?country=${country}`);
  expect(response.ok()).toBeTruthy();
  return (await response.json()) as PriceBody;
}

type Words = { tr: string; en: string; de: string };
type CatalogApp = {
  key: string;
  name: Words;
  sentence: Words;
  edition: string;
  screens?: { label: string; icon?: string | null }[];
};
type Catalog = { categories: { key: string; name: Words }[]; apps: CatalogApp[] };

function kindFor(offers: DoorOffer[], appKey: string): DoorOffer | undefined {
  return offers.find((offer) => offer.apps.some((app) => app.key === appKey));
}

async function dictionary(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const words = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = words[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

async function catalogOf(page: Page): Promise<Catalog> {
  const response = await page.request.get("/api/v1/apps");
  expect(response.ok()).toBeTruthy();
  return (await response.json()) as Catalog;
}

function watch(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    const text = message.text();
    if (text.includes("favicon")) return;
    // Chromium logs a handled answer. The walk already checks the words
    // the page shows for a refused demo and a closed trial.
    if (text.startsWith("Failed to load resource:")) return;
    errors.push(text);
  });
  return errors;
}

test("apps, sectors and the trial follow the catalog and the door", async ({ page }) => {
  const errors = watch(page);
  const offers = await doorOffers(page);
  const text = await labels(page);
  const catalog = await catalogOf(page);
  const sales = catalog.apps.find((app) => app.key === "sales");
  const accreditation = catalog.apps.find((app) => app.key === "accreditation");
  if (!sales || !accreditation) throw new Error("the catalog has no sales or accreditation");
  expect(sales.edition).toBe("community");
  expect(accreditation.edition).toBe("enterprise");
  const salesScreens = sales.screens ?? [];
  expect(salesScreens.some((screen) => screen.label === "sales.nav.orders")).toBe(true);
  const salesKind = kindFor(offers, "sales");
  const cafe = offers.find((offer) => offer.key === "cafe");
  if (!salesKind || !cafe) throw new Error("the door has no kind for sales or cafe");
  // This suite's server is one workspace. The site is the front door, so the
  // door is stood in for, as the front page's own walk does.
  let expectedKind = "";
  await page.route("**/api/v1/demo", async (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
    const body = route.request().postDataJSON() as { kind?: string };
    expect(body.kind).toBe(expectedKind);
    return route.fulfill({ status: 400, json: { code: "demo.not_here" } });
  });

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/apps");
  await expect(page.getByRole("heading", { level: 1, name: text("site.nav.apps") })).toBeVisible();
  await expect(page.getByRole("link", { name: text("site.nav.pricing") })).toHaveAttribute("href", "/#pricing");
  const salesLink = page.getByRole("link", { name: sales.name.tr });
  await expect(salesLink.first()).toBeVisible();
  await expect(page.getByText(text("plan.name.kurumsal")).first()).toBeVisible();
  await expect(page.getByText("sales.nav.orders")).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

  await page.goto("/apps/sales");
  await expect(page.getByRole("heading", { level: 1, name: sales.name.tr, exact: true })).toBeVisible();
  await expect(page.getByText(sales.sentence.tr, { exact: true })).toBeVisible();
  await expect(page.getByRole("list", { name: text("site.page.screens") })).toBeVisible();
  await expect(page.getByText(text("sales.nav.orders"), { exact: true })).toBeVisible();
  await expect(page.getByText("sales.nav.orders")).toHaveCount(0);
  await expect(page.getByText(text("plan.name.kurumsal"))).toHaveCount(0);
  expectedKind = salesKind.key;
  await page.getByRole("button", { name: text(salesKind.button) }).click();
  await expect(page.getByText(text("demo.not_here"))).toBeVisible();

  await page.goto("/apps/accreditation");
  await expect(page.getByRole("heading", { level: 1, name: accreditation.name.tr })).toBeVisible();
  await expect(page.getByText(text("plan.name.kurumsal"))).toBeVisible();
  // A screen is this build's menu entry. An enterprise app whose modules
  // this build does not carry has none, and the page does not invent one.
  const firstScreen = accreditation.screens?.[0]?.label;
  if (firstScreen) {
    await expect(page.getByText(text(firstScreen), { exact: true })).toBeVisible();
    await expect(page.getByText(firstScreen)).toHaveCount(0);
  } else {
    await expect(page.getByRole("heading", { name: text("site.page.screens") })).toHaveCount(0);
  }

  await page.goto("/sectors");
  await expect(page.getByRole("heading", { level: 1, name: text("site.nav.sectors") })).toBeVisible();
  await expect(page.getByRole("heading", { level: 2, name: text("demo.sector.cafe") })).toBeVisible();
  const cafeCard = page.getByRole("listitem").filter({
    has: page.getByRole("heading", { level: 2, name: text("demo.sector.cafe") }),
  });
  const cafeApp = text(cafe.apps[0]!.name);
  await expect(cafeCard.getByText(cafeApp, { exact: true })).toBeVisible();
  await expect(cafeCard.getByText(text("demo.sector.cafe.sub"))).toBeVisible();
  expectedKind = cafe.key;
  await page.getByRole("button", { name: text(cafe.button) }).click();
  await expect(page.getByText(text("demo.not_here"))).toBeVisible();
  // A phone starts each kind closed. The name, the line and the button stay,
  // and the apps open with the name. The wide page above already shows them.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(cafeCard.getByRole("heading", { level: 2, name: text("demo.sector.cafe") })).toBeVisible();
  await expect(cafeCard.getByText(text("demo.sector.cafe.sub"))).toBeVisible();
  await expect(cafeCard.getByRole("button", { name: text(cafe.button) })).toBeVisible();
  await expect(cafeCard.getByText(cafeApp, { exact: true })).toBeHidden();
  await cafeCard.getByRole("heading", { level: 2, name: text("demo.sector.cafe") }).click();
  await expect(cafeCard.getByText(cafeApp, { exact: true })).toBeVisible();
  await page.setViewportSize({ width: 1440, height: 900 });

  await page.goto("/pricing");
  await expect(page.getByRole("heading", { level: 1, name: text("site.nav.pricing") })).toBeVisible();
  await expect(page.getByRole("link", { name: text("site.nav.pricing") })).toHaveAttribute("aria-current", "page");
  const lira = await priceList(page, "TR");
  expect(lira.currency).toBe("TRY");
  if (!lira.list) throw new Error("the walk publishes the opening list");
  const salesLine = lira.list.lines.find((line) => line.app === "sales");
  const bundleLine = lira.list.lines.find((line) => line.bundle === "laboratory_pro");
  if (!salesLine || !bundleLine) throw new Error("the list has no sales line or laboratory bundle");
  const salesShown = await shownMoney(page, salesLine.amount, "TRY", "tr");
  const bundleShown = await shownMoney(page, bundleLine.amount, "TRY", "tr");
  const capShown = await shownMoney(page, lira.list.cap, "TRY", "tr");
  const quarterShown = await shownMoney(page, lira.list.quarter, "TRY", "tr");
  const yearShown = await shownMoney(page, lira.list.year, "TRY", "tr");
  const salesRow = page.getByRole("listitem").filter({ has: page.getByText(sales.name.tr, { exact: true }) });
  await expect(salesRow).toContainText(salesShown);
  await expect(salesRow).toContainText(text("site.price.vat"));
  await expect(salesRow).toContainText(text("site.price.a_month"));
  await expect(salesRow).not.toContainText(String(salesLine.amount));
  await expect(salesRow).not.toContainText(text("site.price.outside"));
  await expect(page.getByText(text("workspace.bundle.laboratory_standard"), { exact: true })).toBeVisible();
  const bundleRow = page
    .getByRole("listitem")
    .filter({ has: page.getByText(text("workspace.bundle.laboratory_pro"), { exact: true }) });
  await expect(bundleRow).toContainText(bundleShown);
  await expect(bundleRow).toContainText(text("site.price.vat"));
  await expect(bundleRow).toContainText(text("plan.name.kurumsal"));
  const accreditationRow = page
    .getByRole("listitem")
    .filter({ has: page.getByText(accreditation.name.tr, { exact: true }) });
  await expect(accreditationRow).toContainText(text("site.price.outside"));
  await expect(page.getByText(capShown).first()).toBeVisible();
  await expect(page.getByText(quarterShown).first()).toBeVisible();
  await expect(page.getByText(yearShown).first()).toBeVisible();
  await expect(page.getByText(text("site.price.quarter"))).toBeVisible();
  await expect(page.getByText(text("site.price.year"))).toBeVisible();
  await expect(page.getByText(text("site.price.lead"))).toBeVisible();
  await expect(page.getByRole("heading", { name: text("site.price.free.title") })).toBeVisible();
  await expect(page.getByRole("heading", { name: text("site.price.day.title") })).toBeVisible();
  await expect(page.getByRole("heading", { name: text("site.price.host.title") })).toBeVisible();
  await expect(page.getByRole("link", { name: text("site.nav.try") }).last()).toHaveAttribute("href", "/#try");
  await expect(page.getByText("site.price.vat")).toHaveCount(0);
  await expect(page.getByText("+ VAT")).toHaveCount(0);
  await expect(page.getByText("zzgl. MwSt.")).toHaveCount(0);

  await page.goto("/try");
  await expect(page.getByRole("heading", { level: 1, name: text("site.nav.try") })).toBeVisible();
  const form = page.getByRole("region", { name: text("sign_up.page.title") });
  await expect(form.getByText(text("sign_up.page.lead"))).toBeVisible();
  await expect(form.getByText(text("sign_up.not_here"))).toBeVisible();
  // turkish-on-purpose: the old free-module claim is the sentence the page must not show
  await expect(form.getByText("cariler, ürünler, satış")).toHaveCount(0);

  await page.goto("/apps/no-such-app");
  await expect(page.getByRole("heading", { level: 1, name: text("sign_up.no_such_app") })).toBeVisible();

  const pages = [
    ["apps", "/apps", "site.nav.apps"],
    ["sectors", "/sectors", "site.nav.sectors"],
    ["pricing", "/pricing", "site.nav.pricing"],
    ["try", "/try", "site.nav.try"],
    ["app-sales", "/apps/sales", sales.name.tr],
    ["app-accreditation", "/apps/accreditation", accreditation.name.tr],
  ] as const;
  mkdirSync(SHOTS, { recursive: true });
  mkdirSync(PRICING, { recursive: true });
  await page.addStyleTag({ content: "header { position: static !important; }" });
  let settings = text("shell.settings");
  for (const [name, path, heading] of pages) {
    await page.goto(path);
    await page.addStyleTag({ content: "header { position: static !important; }" });
    for (const language of ["tr", "en", "de"] as const) {
      const words = language === "tr" ? text : await dictionary(page, language);
      await pickLanguage(page, language, settings);
      settings = words("shell.settings");
      const title =
        name === "app-sales"
          ? sales.name[language]
          : name === "app-accreditation"
            ? accreditation.name[language]
            : words(heading);
      await expect(page.getByRole("heading", { level: 1, name: title, exact: true })).toBeVisible();
      if (name === "pricing") {
        const body = await priceList(page, countryOf(language));
        const line = body.list?.lines.find((one) => one.app === "sales");
        if (!body.list || !line) throw new Error("the walk publishes the opening list");
        const amount = await shownMoney(page, line.amount, body.currency, language);
        await expect(page.getByText(amount).first()).toBeVisible();
        await expect(page.getByText(words("site.price.vat")).first()).toBeVisible();
      }
      for (const scheme of ["light", "dark"] as const) {
        await page.emulateMedia({ colorScheme: scheme });
        await expect
          .poll(() => page.evaluate(() => document.documentElement.classList.contains("dark")))
          .toBe(scheme === "dark");
        for (const width of [1440, 390] as const) {
          await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
          ).toBeLessThanOrEqual(0);
          await page.evaluate(() => document.fonts.ready);
          await page.screenshot({
            path: join(name === "pricing" ? PRICING : SHOTS, `${name}-${language}-${width}-${scheme}.png`),
            fullPage: true,
          });
        }
      }
    }
  }
  expect(errors).toEqual([]);
});

test("the trial ticks a kind's apps and stops at the start's limit", async ({ page }) => {
  // turkish-on-purpose: the picker is measured against the catalog names a Turkish visitor sees
  const errors = watch(page);
  const text = await labels(page);
  const offers = await doorOffers(page);
  await page.route("**/api/v1/demo", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
    return route.fulfill({ status: 400, json: { code: "demo.not_here" } });
  });
  await page.route("**/api/v1/sign-up", (route) => {
    if (route.request().method() !== "GET") return route.continue();
    return route.fulfill({
      json: {
        terms: "2026-10",
        legal: "https://legal.example",
        domain: "xl.example",
        kinds: ["cafe"],
        full: false,
        minutes: 10,
        plans: true,
        appLimit: 2,
        kindApps: { cafe: ["pos", "stock"] },
        apps: [
          { key: "pos", edition: "community", name: { tr: "Hızlı Satış", en: "Point of sale", de: "Kasse" } },
          { key: "stock", edition: "community", name: { tr: "Stok", en: "Stock", de: "Lager" } },
          { key: "sales", edition: "community", name: { tr: "Satış", en: "Sales", de: "Verkauf" } },
        ],
      },
    });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/try");
  const form = page.getByRole("region", { name: text("sign_up.page.title") });
  await expect(form).toBeVisible();
  await form.getByLabel(text("sign_up.field.kind")).selectOption("cafe");
  await expect(form.getByRole("checkbox", { name: "Hızlı Satış", exact: true })).toBeChecked();
  await expect(form.getByRole("checkbox", { name: "Stok", exact: true })).toBeChecked();
  await expect(form.getByRole("checkbox", { name: "Satış", exact: true })).not.toBeChecked();
  await expect(form.getByText("app.pos.name")).toHaveCount(0);
  await form.getByRole("checkbox", { name: "Satış", exact: true }).click();
  await expect(form.getByText(text("sign_up.too_many_apps"))).toBeVisible();
  await expect(form.getByRole("checkbox", { name: "Satış", exact: true })).not.toBeChecked();
  mkdirSync(SHOTS, { recursive: true });
  await page.addStyleTag({ content: "header { position: static !important; }" });
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    for (const width of [390, 1440] as const) {
      await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 });
      await page.evaluate(() => document.fonts.ready);
      await page.screenshot({ path: join(SHOTS, `try-picker-${width}-${scheme}.png`), fullPage: true });
    }
  }
  expect(errors).toEqual([]);
});
