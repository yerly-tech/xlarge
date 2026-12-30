import { expect, test } from "@playwright/test";
import {
  DEVELOPER_EMAIL,
  expectNobodySignedIn,
  expectSignedInAs,
  labels,
  openEntry,
  pickLanguage,
  signIn,
  signOut,
  unique,
} from "./session";

// turkish-on-purpose: the collision is between two Turkish labels, so naming
// them in English would describe a different collision.
// The sign-out button is matched **exactly**, and every other one-word label
// should be. Playwright's default is a substring, so a module whose navigation
// says "Stok çıkışı" makes `Çıkış` resolve to two buttons and this file fails
// for a reason that is not in the shell. A label short enough to sit inside
// another label is a label that has to be matched whole.

// The product around the screen.
//
// A menu built from the manifests the server was compiled with, a palette that
// only offers screens this person may use, formatting that belongs to the
// workspace rather than to the browser, and a refusal that is a screen rather
// than a red line.

test("the menu comes from the server, not from this client", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  // The group it asked to sit in, in the menu (spec 007: the previous
  // panel's seven groups), a place on the rail from 1024 px (spec 213). The
  // breadcrumb names the group too, once a screen of it is open, so the menu
  // is where it is looked for.
  const rail = page.getByRole("toolbar", { name: text("shell.menu_groups") });
  const commercial = rail.getByRole("button", { name: text("shell.group.commercial"), exact: true });
  await expect(commercial).toBeVisible();
  await commercial.click();

  // `partners` declares this entry in its manifest. Nothing in the web client
  // mentions partners at all, which is the whole point.
  const entry = page
    .getByRole("navigation", { name: text("shell.menu") })
    .getByRole("button", { name: text("partners.nav.partners"), exact: true });
  await expect(entry).toBeVisible();
  await entry.click();
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
});

test("the tab says the product before signing in, then the screen and the workspace", async ({ page }) => {
  // Spec 012: the name is a word of the product's dictionary, so a second
  // product served by this client says its own, and two workspaces open in
  // two tabs are told apart.
  await page.goto("/");
  const text = await labels(page);
  await expect(page).toHaveTitle(text("shell.product"));
  await expect(page.getByText(text("shell.product"), { exact: true })).toBeVisible();

  const token = await signIn(page);
  const described = await page.request
    .post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: "shell.describe", context: {} },
    })
    .then((answer) => answer.json());
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await expect(page).toHaveTitle(`${text("partners.nav.partners")} · ${described.workspace.name}`);
});

test("the client opens on the screen the server put first, and holds no module's name", async ({
  page,
}) => {
  // It opened on `screen:partners.list`, written in this client. A workspace
  // that does no purchasing is never granted `partners`, and every person in
  // it signed in and landed on a padlock — the server's own first screen was
  // being computed and thrown away. ADR 0005: one client for every sector, so
  // it carries no sector's names. `src/catalog/src/surface.rs` records the
  // same defect being taken out of `Confirm`, with a test like this one.
  const screens: string[] = [];
  page.on("request", (request) => {
    if (!request.url().includes("/api/v1/action")) return;
    const sent = request.postDataJSON() as { action?: { name?: string } | string } | null;
    const name = typeof sent?.action === "string" ? sent.action : sent?.action?.name;
    if (name?.startsWith("screen:")) screens.push(name);
  });

  const token = await signIn(page);
  const text = await labels(page);
  const described = await page.request
    .post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: "shell.describe", context: {} },
    })
    .then((answer) => answer.json() as Promise<{ nav: { screen: string }[] }>);
  const first = described.nav[0]?.screen;
  expect(first, "a menu with nothing in it").toBeTruthy();

  // Where it ends up is where the server said, not where it was built to go.
  expect(screens.at(-1), `asked for: ${screens.join(", ")}`).toBe(first);

  // And it is the menu that decides, not a screen this client happens to
  // prefer: the same menu with another of its own entries first, and the
  // client opens on that one. A client holding a home of its own ignores this.
  const moved = described.nav[described.nav.length - 1]?.screen;
  expect(moved, "a menu of one entry proves nothing here").not.toBe(first);
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: string } | null;
    if (sent?.action !== "shell.describe") return route.continue();
    const answer = await route.fetch();
    const body = (await answer.json()) as { nav: { screen: string }[] };
    body.nav = [body.nav[body.nav.length - 1]!, ...body.nav.slice(0, -1)];
    await route.fulfill({ response: answer, json: body });
  });

  screens.length = 0;
  await page.reload();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await expect.poll(() => screens.at(-1), { message: `asked for: ${screens.join(", ")}` }).toBe(moved);
  // And nobody was put in front of a padlock on their way in.
  await expect(page.getByText(text("shell.refused_hint"))).toHaveCount(0);
});

test("the workspace has a name, a person and a way out", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  // One button for the person (spec 213, 1C): their address on hover, and a
  // menu with who they are, Settings and the way out.
  const account = page.getByRole("button", { name: text("shell.account"), exact: true });
  await expect(account).toBeVisible();
  await expect(account).toHaveAttribute("title", "dev@localhost");
  await account.click();
  const menu = page.getByRole("menu", { name: text("shell.account") });
  await expect(menu).toBeVisible();
  await expect(page.getByText("dev@localhost").locator("visible=true").first()).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: text("shell.settings"), exact: true })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: text("shell.sign_out"), exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await expect(account).toBeFocused();
});

test("everything this person may do can be found by typing", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: text("shell.palette") });
  await expect(palette).toBeVisible();

  // Escape closes it, because a palette that traps somebody is worse than none.
  await page.keyboard.press("Escape");
  await expect(palette).toBeHidden();

  // Work is found by what it does, and opens the screen made for it. Choosing
  // an action by its name used to send it with nothing filled in, which was
  // refused with a field to fix and no field to fix it in.
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type(text("partners.title.new"));
  const paletteBox = palette.getByRole("combobox", { name: text("shell.palette") });
  // An IME uses Enter to confirm its conversion; that Enter is not a choice.
  await paletteBox.dispatchEvent("keydown", { key: "Enter", isComposing: true });
  await paletteBox.dispatchEvent("keydown", { key: "Enter", keyCode: 229 });
  await expect(palette).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(page.getByLabel(text("partners.field.name"))).toBeVisible();
  await expect(palette).toBeHidden();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a session ended somewhere else takes the whole workspace off the screen", async ({
  page,
}) => {
  const token = await signIn(page);
  const text = await labels(page);
  await expectSignedInAs(page, text, DEVELOPER_EMAIL);

  // Ended in another tab, by an owner, or by the night.
  const ended = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "auth.sign_out", context: {} },
  });
  expect(ended.status()).toBe(200);

  // The next click finds out. The sign-in form used to be drawn inside the
  // previous person's menu, with their name and address in the corner.
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  await expectNobodySignedIn(page, text, DEVELOPER_EMAIL);
  await expect(page.getByRole("button", { name: text("partners.nav.partners") })).toHaveCount(0);
  await expect(page.getByRole("button", { name: text("shell.notifications"), exact: true })).toHaveCount(0);
});

test("signing out while the server cannot be reached still signs this browser out", async ({
  page,
}) => {
  await signIn(page);
  const text = await labels(page);
  await page.route("**/api/v1/action", async (route) => {
    const asked = route.request().postDataJSON() as { action?: string } | null;
    if (asked?.action === "auth.sign_out") await route.abort("internetdisconnected");
    else await route.continue();
  });

  await signOut(page, text);

  // The browser stopped holding the session, so the next person to sit here
  // does not inherit it. The button used to look like it did nothing.
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  expect(await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"))).toBeNull();
});

test("a screen opened from the palette is the screen that opens", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: text("shell.palette") });
  await expect(palette).toBeVisible();
  await page.keyboard.type(text("partners.nav.partners"));
  await page.keyboard.press("Enter");

  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await expect(page.getByRole("dialog")).toBeHidden();
});

test("the bell fills by itself, without a reload, right after signing in", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const bell = page.getByRole("button", { name: text("shell.notifications"), exact: true });

  // Something worth being told about, raised the way the product raises it: a
  // partner, a rule that looks for it, and the rules being run. Nothing here
  // reloads the page, and nothing asks the server whether there is news.
  //
  // The notice is looked for by its own words, carrying this test's marker,
  // and not by the bell being empty first: other files run the rules too —
  // `calibration.spec.ts` rings for an expired batch — so an empty bell was a
  // bet on the order the files ran in, and it lost once they did.
  const marker = `Bell ${unique()}`;
  // Words with a hole for a code, so the notice carries the marker. What they
  // say is not the point; a sentence with the marker in it is.
  const told = text("stock.alert.lot_expired").replace("{code}", marker).replace("{expiredOn}", "2026-01-01");
  await bell.click();
  await expect(page.getByText(told)).toHaveCount(0);
  await bell.click();
  const call = (action: string, context: object) =>
    page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
  expect((await call("partners.create", { name: marker })).status()).toBe(200);
  expect(
    (
      await call("alerts.put_rule", {
        key: `bell-${unique()}`,
        name: "The bell test",
        query: `SELECT record::id(id) AS id, name AS code, '2026-01-01' AS expiredOn FROM partner WHERE name = '${marker}'`,
        code: "stock.alert.lot_expired",
        role: "manager",
      })
    ).status(),
  ).toBe(200);
  expect((await call("alerts.evaluate", {})).status()).toBe(200);

  // It arrives without a reload: the count moves, and the notice is there.
  await expect(bell).toContainText(/[1-9]/);
  await bell.click();
  await expect(page.getByText(told)).toBeVisible();
});

test("what the bell was told while nobody was looking is there when they come back", async ({ page }) => {
  // The bell showed only what arrived while the page was open. The hourly job
  // runs whether anybody is signed in or not, so a batch it found expired at
  // three in the morning was never shown to the person who came in at eight.
  const token = await signIn(page);
  const text = await labels(page);
  const marker = `Away ${unique()}`;
  const told = text("stock.alert.lot_expired").replace("{code}", marker).replace("{expiredOn}", "2026-01-01");

  // Nobody is looking: the page is gone, and with it the bell's connection.
  await page.goto("about:blank");
  const call = (action: string, context: object) =>
    page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
  expect((await call("partners.create", { name: marker })).status()).toBe(200);
  expect(
    (
      await call("alerts.put_rule", {
        key: `away-${unique()}`,
        name: "Told while away",
        query: `SELECT record::id(id) AS id, name AS code, '2026-01-01' AS expiredOn FROM partner WHERE name = '${marker}'`,
        code: "stock.alert.lot_expired",
        role: "manager",
      })
    ).status(),
  ).toBe(200);
  expect((await call("alerts.evaluate", {})).status()).toBe(200);

  // They come back, still signed in, and the bell has it.
  await page.goto("/");
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await page.getByRole("button", { name: text("shell.notifications"), exact: true }).click();
  await expect(page.getByText(told)).toBeVisible();
});

test("a bell whose stream is gone still fills when somebody opens it", async ({ page }) => {
  // The bell used to fill from the event stream alone. A stream can die
  // quietly — a proxy drops it, a laptop sleeps — and then the bell shows
  // whatever it happened to catch, for ever, while the server has more. Here
  // the stream never opens at all, and the bell is opened by hand.
  await page.route("**/api/v1/events*", (route) => route.abort());
  const token = await signIn(page);
  const text = await labels(page);
  const marker = `Unstreamed ${unique()}`;
  const told = text("stock.alert.lot_expired")
    .replace("{code}", marker)
    .replace("{expiredOn}", "2026-01-01");

  const call = (action: string, context: object) =>
    page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
  expect((await call("partners.create", { name: marker })).status()).toBe(200);
  expect(
    (
      await call("alerts.put_rule", {
        key: `unstreamed-${unique()}`,
        name: "Told with no stream",
        query: `SELECT record::id(id) AS id, name AS code, '2026-01-01' AS expiredOn FROM partner WHERE name = '${marker}'`,
        code: "stock.alert.lot_expired",
        role: "manager",
      })
    ).status(),
  ).toBe(200);
  expect((await call("alerts.evaluate", {})).status()).toBe(200);

  await page.getByRole("button", { name: text("shell.notifications"), exact: true }).click();
  await expect(page.getByText(told)).toBeVisible();
});

test("a person is shown the words of the language they chose", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  // A screen asked for by name, so what is read back is a screen and not
  // whichever one the server opens on.
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();

  // The same screen, in English, without a reload.
  await pickLanguage(page, "en", text("shell.settings"));
  const english = await page.request
    .get("/api/v1/i18n/en")
    .then((response) => response.json() as Promise<Record<string, string>>);
  await expect(
    page.getByRole("heading", { name: english["partners.title.list"] }),
  ).toBeVisible();

  // And it is still English after a reload, because the choice belongs to the
  // person rather than to the page. The reload opens the first screen of the
  // menu, whichever that is, so what is read here is the menu itself: the
  // places on its rail (spec 213).
  await page.reload();
  await expect(
    page
      .getByRole("toolbar", { name: english["shell.menu_groups"] })
      .getByRole("button", { name: english["shell.group.commercial"], exact: true }),
  ).toBeVisible();
});

test("a person who chooses Deutsch reads the screen, its menu and its refusals in German", async ({ page }) => {
  // German, the third language of the company's products (spec 014).
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await pickLanguage(page, "de", text("shell.settings"));
  const german = await page.request
    .get("/api/v1/i18n/de")
    .then((response) => response.json() as Promise<Record<string, string>>);
  await expect(page.getByRole("heading", { name: german["partners.title.list"] })).toBeVisible();
  // The menu: the open screen's entry in its panel, and another group's place on the rail.
  await expect(
    page
      .getByRole("navigation", { name: german["shell.menu"] })
      .getByRole("button", { name: german["partners.nav.partners"], exact: true }),
  ).toBeVisible();
  await expect(
    page
      .getByRole("toolbar", { name: german["shell.menu_groups"] })
      .getByRole("button", { name: german["shell.group.account"], exact: true }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: german["shell.account"], exact: true })).toBeVisible();
  // Not the English words under another name: a dictionary that is English
  // throughout would pass every line above.
  const english = await page.request
    .get("/api/v1/i18n/en")
    .then((response) => response.json() as Promise<Record<string, string>>);
  expect(german["partners.title.list"]).not.toBe(english["partners.title.list"]);
});

test("a person is told what they may not do, on a screen rather than in red text", async ({
  page,
}) => {
  const token = await signIn(page);
  const text = await labels(page);

  // Somebody who may only look, invited through the product's own action and
  // given a password the same way.
  const invited = `staff-${unique()}@example.com`;
  const password = "a long enough password for anyone";
  for (const call of [
    { action: "identity.invite", context: { email: invited, name: "Staff", role: "staff" } },
    { action: "identity.set_password", context: { email: invited, password } },
  ]) {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: call.action, context: call.context },
    });
    expect(response.status(), call.action).toBe(200);
  }

  // They sign in, and the menu does not offer them what they may not open.
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(invited);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: text("identity.title.people") })).toHaveCount(0);

  // A bookmark, or a name a colleague sent them. They ask anyway.
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("screen:identity.people");
  await page.keyboard.press("Enter");

  // A screen, in words they can read, and not a red line under a table.
  await expect(page.getByText(text("action.not_allowed"))).toBeVisible();
  await expect(page.getByText(text("shell.refused_hint"))).toBeVisible();
  await expect(page.getByRole("table")).toHaveCount(0);
});

test("a column that is not one does not break the list", async ({ page }) => {
  // The partners list's table is given a column that is not one, which the
  // server never sends. It used to throw while the screen was drawn (`grow`
  // on null) and leave the failure in place of the list. The hole is left
  // out and the columns that are columns still draw.
  await signIn(page);
  const text = await labels(page);
  const failures: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") failures.push(message.text());
  });

  await page.route("**/api/v1/action", async (route) => {
    const asked = route.request().postDataJSON() as { action?: { name?: string } };
    if (asked.action?.name !== "screen:partners.list") return route.continue();
    const response = await route.fetch();
    const messages = (await response.json()) as {
      updateComponents?: { components: { component: string; columns?: unknown }[] };
    }[];
    for (const message of messages) {
      for (const component of message.updateComponents?.components ?? []) {
        if (component.component !== "Table") continue;
        const columns = component.columns;
        component.columns = [null, ...(Array.isArray(columns) ? columns : [])];
      }
    }
    return route.fulfill({ response, json: messages });
  });

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: text("partners.field.name") })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(failures.some((line) => line.includes("a screen failed while it was being drawn"))).toBeFalsy();

  // The menu around it still works, and the next screen is drawn whole.
  await openEntry(page, text("products.nav.products"));
  await expect(page.getByRole("heading", { name: text("products.title.list") })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);

  // And the list, once it arrives as it should, is drawn again.
  await page.unroute("**/api/v1/action");
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
});
