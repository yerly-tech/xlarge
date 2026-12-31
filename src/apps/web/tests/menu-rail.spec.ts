import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_EMAIL, DEVELOPER_PASSWORD, labels, signIn } from "./session";

// The menu's rail and its panel (spec 213, phase 1 lane B): the eight groups
// as places on a navy rail and the open one's screens beside it at a desk, the
// rail alone at a small laptop's width, the drawer on a phone, and all of it
// used from the keyboard alone.

type Words = (code: string) => string;
type Shell = { nav: { screen: string; group: string; label: string }[] };

async function shell(page: Page, token: string): Promise<Shell> {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "shell.describe", context: {} },
  });
  expect(answer.ok(), await answer.text()).toBeTruthy();
  return (await answer.json()) as Shell;
}

function parts(page: Page, text: Words) {
  return {
    rail: page.getByRole("toolbar", { name: text("shell.menu_groups") }),
    menu: page.getByRole("navigation", { name: text("shell.menu") }),
    drawerButton: page.getByRole("button", { name: text("shell.menu"), exact: true }),
  };
}

/** Whether the element with the keyboard's focus is inside this one. */
async function holdsFocus(page: Page, selector: string): Promise<boolean> {
  return page.evaluate((within) => document.querySelector(within)?.contains(document.activeElement) ?? false, selector);
}

test("a late landing screen leaves the chosen group and keyboard focus in place", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const { rail, menu } = parts(page, text);
  const home = (await shell(page, token)).nav[0]!;
  const landing = rail.getByRole("button", { name: text(`shell.group.${home.group}`), exact: true });
  const commercial = rail.getByRole("button", { name: text("shell.group.commercial"), exact: true });

  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  let ready!: () => void;
  const answered = new Promise<void>((resolve) => { ready = resolve; });
  await page.route("**/api/v1/action", async (route) => {
    if (route.request().postDataJSON().action?.name !== home.screen) return route.continue();
    const response = await route.fetch();
    ready();
    await held;
    await route.fulfill({ response });
  });

  await page.reload();
  await answered;
  await commercial.press("Enter");
  await expect(commercial).toHaveAttribute("aria-pressed", "true");
  await commercial.press("ArrowRight");
  const first = menu.locator("button[data-menu-entry]").first();
  await expect(first).toBeFocused();
  release();
  await expect(landing).toHaveAttribute("aria-current", "true");
  await expect(commercial).toHaveAttribute("aria-pressed", "true");
  await expect(first).toBeFocused();

  // Opening even that same screen deliberately should take the panel to it.
  await page.getByRole("searchbox", { name: text("shell.menu_search") }).fill(text(home.label));
  await menu.getByRole("button", { name: text(home.label), exact: true }).click();
  await expect(landing).toHaveAttribute("aria-pressed", "true");
});

test("signing in opens the menu on the first screen's group, and it stays there when that screen lands", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const { rail, menu } = parts(page, text);
  const nav = (await shell(page, token)).nav;
  const home = nav[0]!;
  const group = rail.getByRole("button", { name: text(`shell.group.${home.group}`), exact: true });

  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  let ready!: () => void;
  const answered = new Promise<void>((resolve) => { ready = resolve; });
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(DEVELOPER_EMAIL);
  await page.getByLabel(text("auth.field.password")).fill(DEVELOPER_PASSWORD);
  // Held from here: a stranger's page asks for a first screen too, and is
  // answered with the door.
  await page.route("**/api/v1/action", async (route) => {
    if (route.request().postDataJSON().action?.name !== home.screen) return route.continue();
    const response = await route.fetch();
    ready();
    await held;
    await route.fulfill({ response });
  });
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await answered;

  // Between the door and the first screen no entry is the one on display. The
  // door's own screen was read as My account's, whose group stood open until
  // the first screen landed and then went from under the person's hand.
  await expect(group).toHaveAttribute("aria-pressed", "true");
  await expect(menu.locator('[aria-current="page"]')).toHaveCount(0);
  const entry = menu.locator("button[data-menu-entry]").last();
  await entry.focus();
  release();
  await expect(group).toHaveAttribute("aria-current", "true");
  await expect(entry).toBeFocused();
});

test("at 1280 px the rail and its panel, at 1100 the rail alone, at 390 the drawer", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const { nav } = await shell(page, token);
  const { rail, menu, drawerButton } = parts(page, text);

  // Every group the server sent is a place on the rail, in its order.
  const groups = [...new Set(nav.map((entry) => entry.group))].map((group) => text(`shell.group.${group}`));
  const places = await rail
    .getByRole("button")
    .evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label") ?? ""));
  expect(places.filter((name) => groups.includes(name))).toEqual(groups);
  await expect(menu).toBeVisible();
  await expect(drawerButton).toBeHidden();

  // The open screen's group is marked on the rail, its entry in the panel,
  // and the panel says the group's name.
  const partners = nav.find((entry) => entry.screen === "screen:partners.list");
  expect(partners, "the walks' workspace has partners").toBeTruthy();
  const commercial = rail.getByRole("button", { name: text(`shell.group.${partners!.group}`), exact: true });
  await commercial.click();
  await expect(commercial).toHaveAttribute("aria-pressed", "true");
  await expect(menu.getByText(text(`shell.group.${partners!.group}`), { exact: true })).toBeVisible();
  await menu.getByRole("button", { name: text("partners.nav.partners"), exact: true }).click();
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await expect(commercial).toHaveAttribute("aria-current", "true");
  await expect(menu.getByRole("button", { name: text("partners.nav.partners"), exact: true })).toHaveAttribute(
    "aria-current",
    "page",
  );

  // A name the panel cuts is whole on hover and to a screen reader.
  for (const entry of await menu.locator("button[data-menu-entry]").all()) {
    const title = await entry.getAttribute("title");
    expect(title, "every entry says its whole name").toBeTruthy();
    await expect(entry).toHaveAccessibleName(new RegExp(title!.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  }

  // The search box finds a screen of another group, and says when none has that name.
  const search = page.getByRole("searchbox", { name: text("shell.menu_search") });
  await search.fill(text("shell.nav.dashboard"));
  await expect(menu.getByRole("button", { name: text("shell.nav.dashboard"), exact: true })).toBeVisible();
  await search.fill("zzzz-no-such-screen");
  await expect(menu.getByText(text("shell.menu_none"))).toBeVisible();
  await search.press("Escape");
  await expect(search).toHaveValue("");
  await expect(menu.getByRole("button", { name: text("partners.nav.partners"), exact: true })).toBeVisible();

  // Folded, the panel stays folded after a reload; the rail opens it over the page.
  await page.getByRole("button", { name: text("shell.menu_fold"), exact: true }).click();
  await expect(menu).toBeHidden();
  await page.reload();
  await expect(rail).toBeVisible();
  await expect(menu).toBeHidden();
  await commercial.click();
  await expect(menu).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await page.getByRole("button", { name: text("shell.menu_unfold"), exact: true }).click();
  await expect(menu).toBeVisible();

  // At 1100 px the rail alone; a group opens its panel over the page, and
  // choosing a screen, or pressing beside it, closes it again.
  await page.setViewportSize({ width: 1100, height: 800 });
  await expect(rail).toBeVisible();
  await expect(menu).toBeHidden();
  await expect(drawerButton).toBeHidden();
  await commercial.click();
  await expect(menu).toBeVisible();
  const panelBox = await page.locator("#xl-menu-panel").boundingBox();
  const mainBox = await page.getByRole("main").boundingBox();
  expect(panelBox && mainBox && panelBox.x + panelBox.width > mainBox.x, "the panel lies over the page").toBe(true);
  await menu.getByRole("button", { name: text("partners.nav.partners"), exact: true }).click();
  await expect(menu).toBeHidden();
  await commercial.click();
  await expect(menu).toBeVisible();
  await page.mouse.click(1000, 400);
  await expect(menu).toBeHidden();

  // At 390 px the drawer, as before.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(rail).toBeHidden();
  await expect(drawerButton).toBeVisible();
  await drawerButton.click();
  await expect(menu).toBeVisible();
  await expect(menu.getByRole("button", { name: text("partners.nav.partners"), exact: true })).toBeVisible();
});

test("the menu is used from the keyboard alone, beside the page and over it", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const text = await labels(page);
  const { rail, menu } = parts(page, text);

  // Tab reaches the rail, which is one stop: the place the panel shows.
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  for (let pressed = 0; pressed < 30 && !(await holdsFocus(page, "[role=toolbar]")); pressed += 1) {
    await page.keyboard.press("Tab");
  }
  expect(await holdsFocus(page, "[role=toolbar]"), "Tab reaches the rail").toBe(true);
  const first = await page.evaluate(() => document.activeElement?.getAttribute("aria-label"));
  await expect(rail.getByRole("button", { name: first!, exact: true })).toHaveAttribute("aria-pressed", "true");

  // The arrows go along the rail, and the panel beside it follows.
  await page.keyboard.press("ArrowDown");
  const second = await page.evaluate(() => document.activeElement?.getAttribute("aria-label"));
  expect(second).not.toBe(first);
  await expect(rail.getByRole("button", { name: second!, exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(menu.getByText(second!, { exact: true })).toBeVisible();
  await page.keyboard.press("ArrowUp");
  await expect(rail.getByRole("button", { name: first!, exact: true })).toBeFocused();

  // Right goes into the panel, the arrows down it, and Enter opens the screen.
  await page.keyboard.press("ArrowRight");
  const entries = menu.locator("button[data-menu-entry]");
  await expect(entries.first()).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(entries.nth(1)).toBeFocused();
  const label = (await entries.nth(1).getAttribute("title")) ?? "";
  await page.keyboard.press("ArrowUp");
  await expect(entries.first()).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(entries.nth(1)).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("navigation", { name: text("shell.breadcrumb") })).toContainText(label);
  // Left goes back to the rail.
  await entries.nth(1).focus();
  await page.keyboard.press("ArrowLeft");
  expect(await holdsFocus(page, "[role=toolbar]")).toBe(true);

  // Over the page: Enter opens the panel, Right goes in, Escape closes it and
  // gives the keyboard back to the place it was opened from.
  await page.setViewportSize({ width: 1100, height: 800 });
  await expect(menu).toBeHidden();
  const place = rail.getByRole("button").nth(1);
  await place.focus();
  await page.keyboard.press("Enter");
  await expect(menu).toBeVisible();
  await expect(place).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("ArrowRight");
  await expect(entries.first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await expect(place).toBeFocused();
  // Escape with the focus still on the rail closes it too.
  await page.keyboard.press("Enter");
  await expect(menu).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
});
