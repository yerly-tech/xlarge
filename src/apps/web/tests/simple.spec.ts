import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  DEVELOPER_EMAIL,
  DEVELOPER_PASSWORD,
  labels,
  pickLanguage,
  revealEntry,
  skipTour,
  unique,
} from "./session";

test.setTimeout(300_000);

// The short menu (spec 153): favourites, show-all, and the switch. A new
// account, so the shared developer stays on today menu. This build declares
// no home screen, so the curated list is empty and the short menu shows the
// general tour.

const DAILY: string[] = [];

type Words = (code: string) => string;

async function words(page: Page, language: string): Promise<Words> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const dictionary: Record<string, string> = await response.json();
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`the ${language} dictionary has no text for ${code}`);
    return text;
  };
}

async function freshManager(page: Page): Promise<{ email: string; password: string }> {
  const password = "a long enough password for anyone";
  const email = `simple-${unique()}@example.com`;
  const signed = await page.request.post("/api/v1/action", {
    data: {
      surfaceId: "",
      action: "auth.sign_in",
      context: { email: DEVELOPER_EMAIL, password: DEVELOPER_PASSWORD },
    },
  });
  expect(signed.ok(), await signed.text()).toBeTruthy();
  const token = ((await signed.json()) as { token: string }).token;
  const invite = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: {
      surfaceId: "",
      action: "identity.invite",
      context: { email, name: "Simple", role: "manager" },
    },
  });
  expect(invite.ok(), await invite.text()).toBeTruthy();
  const set = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: {
      surfaceId: "",
      action: "identity.set_password",
      context: { email, password },
    },
  });
  expect(set.ok(), await set.text()).toBeTruthy();
  return { email, password };
}

async function signInAs(page: Page, email: string, password: string): Promise<Words> {
  await page.goto("/");
  const text = await labels(page);
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  return text;
}

async function signInAndSkip(page: Page, email: string, password: string): Promise<Words> {
  const text = await signInAs(page, email, password);
  await skipTour(page, text);
  return text;
}

async function menuOf(page: Page, text: Words) {
  const nav = page.getByRole("navigation", { name: text("shell.menu") });
  const open = page.getByRole("button", { name: text("shell.menu"), exact: true });
  // After a reload neither is painted yet. Checking once, then waiting for
  // the phone's button, missed the menu that was about to be on the desk.
  // With the drawer open both are in the tree, so the first one that shows.
  await expect(nav.or(open).first()).toBeVisible();
  if (await nav.isVisible()) return nav;
  await open.click();
  await expect(nav).toBeVisible();
  return nav;
}

/** From 1024 px the long menu is the rail: one place for each group, the
 *  short list and the favourites among them, and the panel shows one (spec 213). */
function railOf(page: Page, text: Words): Locator {
  return page.getByRole("toolbar", { name: text("shell.menu_groups") });
}

function atADesk(page: Page): boolean {
  return (page.viewportSize()?.width ?? 0) >= 1024;
}

function screenRequest(body: string | null): { name?: string; context?: unknown } {
  const parsed = JSON.parse(body ?? "{}") as { action?: { name?: string; context?: unknown } };
  return { name: parsed.action?.name, context: parsed.action?.context ?? {} };
}

test("the short menu, at a desk and on a phone, in Turkish, English and German", async ({
  page,
  browser,
}) => {
  const person = await freshManager(page);
  await page.setViewportSize({ width: 1280, height: 900 });
  let text = await signInAndSkip(page, person.email, person.password);

  const posts: string[] = [];
  page.on("request", (request) => {
    if (request.method() === "POST" && request.url().includes("/api/v1/action")) {
      posts.push(request.postData() ?? "");
    }
  });

  async function shortList(at: { width: number; height: number }, say: Words) {
    await page.setViewportSize(at);
    const nav = await menuOf(page, say);
    // Pinned under the list, outside it, so it stays on screen while the list scrolls.
    await expect(page.getByRole("button", { name: say("shell.mode.simple"), exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    await expect(page.getByRole("button", { name: say("shell.mode.advanced"), exact: true })).toBeVisible();
    // No module declares a home screen in this build, so there is no
    // curated list to show.
    const suggested = nav.getByRole("region", { name: say("shell.suggested") });
    await expect(suggested).toHaveCount(0);
    await expect(nav.getByRole("button", { name: say("shell.group.commercial"), exact: true })).toHaveCount(0);
    // The two words sit under the list, outside it, so a long menu does not
    // scroll them away. They are not the bubble's Gizli mod / Tam mod.
    await expect(nav.getByRole("button", { name: say("shell.mode.simple"), exact: true })).toHaveCount(0);
    await expect(nav.getByRole("switch", { name: say("helper.mode.blind") })).toHaveCount(0);
    if (atADesk(page)) {
      // No show-all at a desk: the commercial group's place on the rail shows its screens.
      await railOf(page, say).getByRole("button", { name: say("shell.group.commercial"), exact: true }).click();
      await expect(nav.getByRole("button", { name: say("partners.nav.partners"), exact: true })).toBeVisible();
    } else {
      await nav.getByRole("button", { name: say("shell.show_all"), exact: true }).click();
      await expect(nav.getByRole("button", { name: say("shell.group.commercial"), exact: true })).toBeVisible();
    }
    await nav.evaluate((list) => {
      list.scrollTop = list.scrollHeight;
    });
    const pinned = page.getByRole("button", { name: say("shell.mode.simple"), exact: true });
    await expect(pinned).toBeVisible();
    const box = await pinned.boundingBox();
    const height = page.viewportSize()?.height ?? 900;
    expect(box).toBeTruthy();
    expect(box!.y).toBeGreaterThanOrEqual(0);
    expect(box!.y + box!.height).toBeLessThanOrEqual(height);
    await expect(page.getByRole("button", { name: say("shell.mode.simple"), exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    if (!atADesk(page)) {
      await nav.getByRole("button", { name: say("shell.show_all"), exact: true }).click();
    }
    await expect(nav.getByRole("button", { name: say("shell.group.commercial"), exact: true })).toHaveCount(0);
    if (at.width < 1024) {
      const width = page.viewportSize()?.width ?? 390;
      await page.mouse.click(width - 8, 24);
      await expect(nav).toBeHidden();
    }
  }

  await shortList({ width: 1280, height: 900 }, text);
  await shortList({ width: 390, height: 844 }, text);

  const turkish = text;
  text = await words(page, "en");
  await pickLanguage(page, "en", turkish("shell.settings"));
  await shortList({ width: 390, height: 844 }, text);
  await shortList({ width: 1280, height: 900 }, text);

  const english = text;
  text = await words(page, "de");
  await pickLanguage(page, "de", english("shell.settings"));
  await shortList({ width: 1280, height: 900 }, text);
  await shortList({ width: 390, height: 844 }, text);

  // The switch asks for nothing new: no second shell, and the screen that
  // opens next is the same request in either menu.
  const nav = await menuOf(page, text);
  const describes = () => posts.filter((body) => body.includes("shell.describe")).length;
  const screens = () => posts.filter((body) => body.includes('"name":"screen:')).length;
  const beforeDescribe = describes();
  const beforeScreen = screens();
  const saved = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      (response.request().postData() ?? "").includes("shell.set_mode"),
  );
  await page.getByRole("button", { name: text("shell.mode.advanced"), exact: true }).click();
  await saved;
  expect(describes()).toBe(beforeDescribe);
  expect(screens()).toBe(beforeScreen);

  const partners = text("partners.nav.partners");
  const opened = page.waitForRequest(
    (request) => request.method() === "POST" && (request.postData() ?? "").includes("screen:partners.list"),
  );
  await nav.getByRole("button", { name: partners, exact: true }).click();
  const advancedOpen = screenRequest((await opened).postData());
  await page.reload();
  const again = await menuOf(page, text);
  await expect(page.getByRole("button", { name: text("shell.mode.advanced"), exact: true })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  // A second browser shows the tap. The default does not put it back.
  const other = await browser.newContext({
    locale: "tr-TR",
    baseURL: test.info().project.use.baseURL as string,
  });
  const otherPage = await other.newPage();
  await otherPage.setViewportSize({ width: 1280, height: 900 });
  const say = await signInAndSkip(otherPage, person.email, person.password);
  await menuOf(otherPage, say);
  await expect(
    otherPage.getByRole("button", { name: say("shell.mode.advanced"), exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await other.close();
  await page.getByRole("button", { name: text("shell.mode.simple"), exact: true }).click();
  const back = page.waitForRequest(
    (request) => request.method() === "POST" && (request.postData() ?? "").includes("screen:partners.list"),
  );
  const entry = again.getByRole("button", { name: partners, exact: true });
  if (!(await entry.isVisible())) {
    await again.getByRole("button", { name: text("shell.show_all"), exact: true }).click();
    const commercial = again.getByRole("button", { name: text("shell.group.commercial"), exact: true });
    if ((await commercial.getAttribute("aria-expanded")) !== "true") await commercial.click();
  }
  await entry.click();
  const simpleOpen = screenRequest((await back).postData());
  expect(simpleOpen).toEqual(advancedOpen);
});

test("a workspace with no home screen has an empty curated list", async ({ page }) => {
  const person = await freshManager(page);
  await page.setViewportSize({ width: 1280, height: 900 });
  const text = await signInAndSkip(page, person.email, person.password);
  async function emptyList(at: { width: number; height: number }) {
    await page.setViewportSize(at);
    const nav = await menuOf(page, text);
    const suggested = nav.getByRole("region", { name: text("shell.suggested") });
    await expect(suggested).toHaveCount(0);
    if (at.width < 1024) {
      await page.mouse.click(at.width - 8, 24);
      await expect(nav).toBeHidden();
    }
  }

  await emptyList({ width: 1280, height: 900 });
  await emptyList({ width: 390, height: 844 });
});

test("this browser's stars are copied once and then follow the person", async ({ page, browser }) => {
  const person = await freshManager(page);
  await page.addInitScript(() => {
    window.localStorage.setItem("xlarge.favourites", JSON.stringify(["screen:partners.list"]));
  });
  const sent: string[] = [];
  page.on("request", (request) => {
    if (request.method() === "POST") sent.push(request.postData() ?? "");
  });
  await page.setViewportSize({ width: 1280, height: 900 });
  const text = await signInAndSkip(page, person.email, person.password);
  // At a desk the favourites are a place on the rail, and its panel lists the star.
  const starsAtADesk = async () => {
    const nav = await menuOf(page, text);
    const favourites = railOf(page, text).getByRole("button", { name: text("shell.favourites"), exact: true });
    await expect(favourites).toBeVisible();
    await favourites.click();
    await expect(nav.getByRole("button", { name: text("partners.nav.partners"), exact: true })).toBeVisible();
  };
  await starsAtADesk();
  await expect.poll(() => sent.some((body) => body.includes("shell.set_stars"))).toBeTruthy();
  await page.reload();
  await starsAtADesk();

  const other = await browser.newContext({
    locale: "tr-TR",
    baseURL: test.info().project.use.baseURL as string,
  });
  const phonePage = await other.newPage();
  await phonePage.setViewportSize({ width: 390, height: 844 });
  const say = await signInAndSkip(phonePage, person.email, person.password);
  const phone = await menuOf(phonePage, say);
  await expect(phone.getByRole("button", { name: say("partners.nav.partners"), exact: true })).toHaveCount(1);
  await other.close();
});

test("the tour is shown once, Skip ends it, and Help opens it again", async ({ page }) => {
  const person = await freshManager(page);
  await page.setViewportSize({ width: 1280, height: 900 });
  const text = await signInAs(page, person.email, person.password);
  const tour = page.getByRole("dialog", { name: text("shell.tour.title") });
  await expect(tour).toBeVisible();
  await expect(tour.getByText(text("shell.tour.switch"))).toBeVisible();
  await expect(tour.getByRole("button", { name: text("shell.tour.skip"), exact: true })).toBeVisible();
  await tour.getByRole("button", { name: text("shell.tour.next"), exact: true }).click();
  await expect(tour.getByText(text("shell.tour.search"))).toBeVisible();
  await expect(tour.getByRole("button", { name: text("shell.tour.skip"), exact: true })).toHaveCount(0);
  await tour.getByRole("button", { name: text("shell.tour.next"), exact: true }).click();
  await expect(tour.getByText(text("shell.tour.show_all"))).toBeVisible();
  await page.reload();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  // Next does not remember; reload shows it again, still on the first step.
  await expect(tour).toBeVisible();
  await expect(tour.getByText(text("shell.tour.switch"))).toBeVisible();
  await skipTour(page, text);

  await page.reload();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await expect(tour).toHaveCount(0);

  await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
  const bubble = page.getByRole("dialog", { name: text("helper.title") });
  await bubble.getByRole("button", { name: text("helper.tab.help"), exact: true }).click();
  await bubble.getByRole("button", { name: text("shell.tour.again"), exact: true }).click();
  await expect(bubble).toHaveCount(0);
  await expect(tour).toBeVisible();
  await expect(tour.getByText(text("shell.tour.switch"))).toBeVisible();
  // The same first step, on a phone, still offers Skip.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(tour).toBeVisible();
  await expect(tour.getByText(text("shell.tour.switch"))).toBeVisible();
  await expect(tour.getByRole("button", { name: text("shell.tour.skip"), exact: true })).toBeVisible();
});

test("suggested keeps five of the person's own screens and leaves out what is already listed", async ({
  page,
}) => {
  const person = await freshManager(page);
  let curated: string[] = [];
  let own: string[] = [];
  let starred = "";
  let leftOut = "";
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: string } | null;
    if (sent?.action !== "shell.describe") return route.continue();
    const response = await route.fetch();
    const body = (await response.json()) as {
      nav?: { screen: string; label: string }[];
      suggested?: string[];
      opened?: { screen: string; count: number }[];
      stars?: string[];
      starsKept?: boolean;
    };
    const nav = body.nav ?? [];
    const bare = (screen: string) => (screen.startsWith("screen:") ? screen.slice("screen:".length) : screen);
    const daily = ["shell.dashboard", "products.list", "sales.quotes", "invoice.invoices"];
    const labelOf = (screen: string) => nav.find((entry) => bare(entry.screen) === screen)?.label ?? "";
    const pinned = "partners.list";
    const rest = nav.map((entry) => bare(entry.screen)).filter((screen) => !daily.includes(screen) && screen !== pinned);
    const five = rest.slice(0, 5);
    const sixth = rest[5] ?? "";
    body.suggested = daily;
    body.stars = [pinned];
    body.starsKept = true;
    body.opened = [
      { screen: pinned, count: 400 },
      ...daily.map((screen, index) => ({ screen, count: 300 - index })),
      ...five.map((screen, index) => ({ screen, count: 50 - index })),
      ...(sixth === "" ? [] : [{ screen: sixth, count: 1 }]),
    ];
    curated = daily.map(labelOf);
    own = five.map(labelOf);
    starred = labelOf(pinned);
    leftOut = labelOf(sixth);
    await route.fulfill({
      status: response.status(),
      contentType: "application/json",
      body: JSON.stringify(body),
    });
  });

  async function listed(at: { width: number; height: number }, say: Words) {
    await page.setViewportSize(at);
    const nav = await menuOf(page, say);
    const suggested = nav.getByRole("region", { name: say("shell.suggested") });
    // On a phone every entry also has a visible favourite button.
    const entries = suggested.getByRole("button").and(page.locator("[data-menu-entry]"));
    const shown = (await entries.allInnerTexts()).map((name) => name.trim());
    if (!atADesk(page)) {
      await expect(suggested.getByRole("button", { name: say("shell.favourite.add") })).toHaveCount(shown.length);
    }
    expect(curated.every((code) => code !== "")).toBeTruthy();
    expect(own).toHaveLength(5);
    expect(own.every((code) => code !== "")).toBeTruthy();
    expect(starred).not.toBe("");
    expect(leftOut).not.toBe("");
    expect(shown).toEqual([...curated, ...own].map((code) => say(code)));
    await expect(suggested.getByRole("button", { name: say(starred), exact: true })).toHaveCount(0);
    await expect(suggested.getByRole("button", { name: say(leftOut), exact: true })).toHaveCount(0);
    if (atADesk(page)) {
      const favourites = railOf(page, say).getByRole("button", { name: say("shell.favourites"), exact: true });
      await expect(favourites).toBeVisible();
      await favourites.click();
    } else {
      await expect(nav.getByRole("button", { name: say("shell.favourites"), exact: true })).toBeVisible();
    }
    await expect(nav.getByRole("button", { name: say(starred), exact: true })).toBeVisible();
    if (atADesk(page)) {
      await railOf(page, say).getByRole("button", { name: say("shell.suggested"), exact: true }).click();
    }
  }

  await page.setViewportSize({ width: 1280, height: 900 });
  const text = await signInAndSkip(page, person.email, person.password);
  await listed({ width: 1280, height: 900 }, text);
  await listed({ width: 390, height: 844 }, text);

  await page.getByRole("button", { name: text("shell.mode.advanced"), exact: true }).click();
  const nav = await menuOf(page, text);
  await expect(nav.getByRole("button", { name: text("shell.show_all"), exact: true })).toHaveCount(0);
  await expect(nav.getByRole("region", { name: text("shell.suggested") })).toHaveCount(0);
  const favourites = nav.getByRole("button", { name: text("shell.favourites"), exact: true });
  const commercial = nav.getByRole("button", { name: text("shell.group.commercial"), exact: true });
  await expect(favourites).toBeVisible();
  await expect(commercial).toBeVisible();
  const first = await favourites.boundingBox();
  const later = await commercial.boundingBox();
  expect(first && later && first.y < later.y).toBeTruthy();
});

test("a usage write that fails leaves the screen open and says nothing", async ({ page }) => {
  const person = await freshManager(page);
  const left: string[] = [];
  page.on("request", (request) => {
    const host = new URL(request.url()).hostname;
    if (host !== "127.0.0.1" && host !== "localhost") left.push(request.url());
  });
  await page.route("**/api/v1/action", async (route) => {
    const body = route.request().postData() ?? "";
    if (body.includes("shell.opened")) await route.abort("failed");
    else await route.continue();
  });

  async function openPartners(at: { width: number; height: number }, say: Words) {
    await page.setViewportSize(at);
    const nav = await menuOf(page, say);
    const entry = nav.getByRole("button", { name: say("partners.nav.partners"), exact: true });
    if (!(await entry.isVisible())) {
      if (at.width >= 1024) {
        await railOf(page, say).getByRole("button", { name: say("shell.group.commercial"), exact: true }).click();
      } else {
        await nav.getByRole("button", { name: say("shell.show_all"), exact: true }).click();
        const commercial = nav.getByRole("button", { name: say("shell.group.commercial"), exact: true });
        if ((await commercial.getAttribute("aria-expanded")) !== "true") await commercial.click();
      }
    }
    await entry.click();
    await expect(page.getByRole("heading", { name: say("partners.title.list") })).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);
    await expect(page.getByText(say("shell.failed"))).toHaveCount(0);
    await expect(page.getByText(say("shell.screen_failed"))).toHaveCount(0);
    // Opening the screen closes the phone's drawer. The choice is still Basit.
    await menuOf(page, say);
    await expect(page.getByRole("button", { name: say("shell.mode.simple"), exact: true })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  }

  await page.setViewportSize({ width: 1280, height: 900 });
  const text = await signInAndSkip(page, person.email, person.password);
  await openPartners({ width: 1280, height: 900 }, text);
  await openPartners({ width: 390, height: 844 }, text);
  expect(left).toEqual([]);
});

