import { expect, test, type Page } from "@playwright/test";
import { doorOffers, frontDoor, labels, pickLanguage } from "./session";

// The hosted front page (the company's site spec, part C). The live page linked to
// /apps, /pricing, /sectors and /try, which the server does not serve, and it
// asked /api/v1/sign-up while sign-up was closed, which answered 404. The
// links stay on this page. Sign-up stays closed: the page asks, the server
// says so, and the page shows how to reach the company.

test.setTimeout(120_000);

const NAV = [
  ["site.nav.apps", "/#apps"],
  ["site.nav.sectors", "/#sectors"],
  ["site.nav.pricing", "/#pricing"],
  ["site.nav.try", "/#try"],
] as const;

async function dictionary(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const words = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = words[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

/** Paths a same-origin link asks for once its hash is taken off. */
async function sameOriginPaths(page: Page): Promise<string[]> {
  const hrefs = await page.locator("a[href]").evaluateAll((els) =>
    els.map((el) => el.getAttribute("href") ?? ""),
  );
  const base = page.url();
  const origin = new URL(base).origin;
  const paths = new Set<string>();
  for (const href of hrefs) {
    const url = new URL(href, base);
    if (url.origin !== origin) continue;
    paths.add(`${url.pathname}${url.search}`);
  }
  return [...paths];
}

test("the front page links stay on the page and a closed sign-up names the company", async ({ page }) => {
  const failed: string[] = [];
  page.on("response", (response) => {
    if (response.status() < 400) return;
    const url = response.url();
    if (url.includes("favicon")) return;
    failed.push(`${response.status()} ${url}`);
  });

  const offers = await doorOffers(page);
  const turkish = await labels(page);
  const english = await dictionary(page, "en");
  await page.route("**/api/v1/demo", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
    return route.fulfill({ status: 400, json: { code: "demo.not_here" } });
  });

  const about = await page.request.get("/api/v1/sign-up");
  expect(about.ok()).toBeTruthy();
  expect(await about.json()).toEqual({ closed: true });
  const posted = await page.request.post("/api/v1/sign-up", {
    data: {},
    headers: { "content-type": "application/json" },
  });
  expect(posted.status()).toBe(404);

  let settings = turkish("shell.settings");
  for (const width of [390, 1280] as const) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 800 });
    for (const language of ["tr", "en"] as const) {
      const words = language === "tr" ? turkish : english;
      await page.goto("/");
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      if (settings !== words("shell.settings")) {
        await pickLanguage(page, language, settings);
        settings = words("shell.settings");
      }
      await expect(page.getByRole("heading", { level: 1, name: words("demo.page.title") })).toBeVisible();

      const nav = page.getByRole("navigation", { name: words("site.nav.label") });
      for (const [label, href] of NAV) {
        await expect(nav.getByRole("link", { name: words(label) })).toHaveAttribute("href", href);
      }
      const selfHosted = language === "tr" ? "/kendi-sunucunda" : "/self-hosted";
      await expect(nav.getByRole("link", { name: words("site.nav.self_hosted") })).toHaveAttribute(
        "href",
        selfHosted,
      );

      const paths = await sameOriginPaths(page);
      expect(paths).toEqual(["/", selfHosted]);
      expect((await page.request.get("/")).ok()).toBeTruthy();

      const closed = page.getByRole("region", { name: words("sign_up.page.title") });
      await expect(closed.getByText(words("sign_up.not_here"))).toBeVisible();
      await expect(closed.getByRole("link", { name: words("sign_up.contact") })).toHaveAttribute(
        "href",
        "https://legal.example/iletisim/",
      );
      await expect(page.locator('input[type="email"]')).toHaveCount(0);
    }
  }

  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  if (settings !== english("shell.settings")) {
    await pickLanguage(page, "en", settings);
  }
  const nav = page.getByRole("navigation", { name: english("site.nav.label") });
  for (const [label] of NAV) {
    await nav.getByRole("link", { name: english(label) }).click();
    await expect(page.getByRole("heading", { level: 1, name: english(label) })).toBeVisible();
    expect(await sameOriginPaths(page)).toEqual(["/", "/self-hosted"]);
  }

  expect(failed).toEqual([]);
});
