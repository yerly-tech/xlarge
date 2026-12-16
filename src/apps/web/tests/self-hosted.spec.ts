import { expect, test, type Page } from "@playwright/test";
import { doorOffers, frontDoor, labels, pickLanguage } from "./session";

// The self-hosted page: one page at three real paths, with the words of the
// site dictionary and no competitor name or comparison on it.

test.setTimeout(120_000);

const PATHS = [
  ["tr", "/kendi-sunucunda"],
  ["en", "/self-hosted"],
  ["de", "/selbst-hosten"],
] as const;

// Names a competitor might be called by, and the shapes a comparison takes.
// turkish-on-purpose: a competitor name that must not appear on the page.
const FORBIDDEN = [
  /\bOd+oo\b/i,
  /\bERPNext\b/i,
  /\bDolibarr\b/i,
  /\bSAP\b/i,
  /\bNetSuite\b/i,
  /\bZoho\b/i,
  /\bQuickBooks\b/i,
  /\bLogo\b/i,
  /\bMikro\b/i,
  /\bNetsis\b/i,
  /\bParaşüt\b/i,
  /\balternativ\w*/i,
  /\balternatif\w*/i,
];

async function dictionary(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const words = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = words[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

test("the self-hosted page opens at its three paths with its heading and no competitor name", async ({ page }) => {
  const offers = await doorOffers(page);
  const turkish = await labels(page);
  await page.route("**/api/v1/demo", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: frontDoor(offers) });
    return route.fulfill({ status: 400, json: { code: "demo.not_here" } });
  });
  let settings = turkish("shell.settings");
  for (const [language, path] of PATHS) {
    await page.goto(path);
    expect(new URL(page.url()).pathname).toBe(path);
    expect(new URL(page.url()).hash).toBe("");
    const words = language === "tr" ? turkish : await dictionary(page, language);
    if (language !== "tr") {
      await pickLanguage(page, language, settings);
      settings = words("shell.settings");
    }
    await expect(
      page.getByRole("heading", { level: 1, name: words("site.self_hosted.title"), exact: true }),
    ).toBeVisible();
    await expect(page.getByRole("link", { name: words("site.self_hosted.support.contact") }).first()).toBeVisible();
    const body = await page.locator("body").innerText();
    for (const pattern of FORBIDDEN) {
      expect(body, `${path} has ${pattern}`).not.toMatch(pattern);
    }
    expect(body).toContain(words("site.self_hosted.licence.title"));
    expect(body).toContain("LICENSE");
  }
});
