import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn, unique, workspaceToday } from "./session";

// The accessibility audit's findings, walked with the keyboard and read by the
// roles and names a screen reader uses.

test("the phone's menu drawer is entered and left from the keyboard", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  const text = await labels(page);
  const toggle = page.getByRole("button", { name: text("shell.menu"), exact: true });
  const menu = page.getByRole("navigation", { name: text("shell.menu") });

  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(menu).toBeHidden();
  const controls = await toggle.getAttribute("aria-controls");
  expect(controls).toBeTruthy();
  const drawer = page.locator(`#${controls}`);
  await expect(drawer).toBeHidden();

  const tabToTheToggle = async () => {
    for (let pressed = 0; pressed < 40; pressed += 1) {
      if (await toggle.evaluate((element) => element === document.activeElement)) return;
      await page.keyboard.press("Tab");
    }
  };
  await tabToTheToggle();
  await expect(toggle).toBeFocused();
  await page.keyboard.press("Enter");

  await expect(menu).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(
    await drawer.evaluate(
      (element) => element.contains(document.activeElement) && element !== document.activeElement,
    ),
    "the drawer takes the focus when it opens",
  ).toBe(true);

  // Every Tab stays in the drawer until it is left, and Escape is the way out.
  for (let pressed = 0; pressed < 25; pressed += 1) {
    await page.keyboard.press("Tab");
    expect(
      await drawer.evaluate((element) => element.contains(document.activeElement)),
      "Tab stays in the drawer",
    ).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(toggle).toBeFocused();
});

test("a dialog keeps the keyboard inside and gives it back", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const what = "Klavye ortagi " + unique();
  const made = await page.request.post("/api/v1/action", {
    headers: { authorization: "Bearer " + token },
    data: { surfaceId: "", action: "partners.create", context: { name: what, kind: "customer" } },
  });
  expect(made.ok(), await made.text()).toBeTruthy();

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  const search = page.getByPlaceholder(text("list.search"));
  await search.fill(what);
  const row = page.getByRole("row", { name: new RegExp(what) });
  await expect(row).toBeVisible();
  await row.click();
  await expect(page.getByRole("heading", { level: 1, name: what })).toBeVisible();

  const opener = page.getByRole("button", { name: text("erasure.action.ask"), exact: true });
  await opener.click();
  const dialog = page.getByRole("dialog", { name: text("erasure.action.ask") });
  await expect(dialog).toBeVisible();
  expect(
    await dialog.evaluate((element) => element.contains(document.activeElement)),
    "the dialog takes the focus when it opens",
  ).toBe(true);

  // Its last control is the submit. Tab from there must not reach the page
  // behind the veil.
  await dialog
    .getByRole("button", { name: text("erasure.action.ask"), exact: true })
    .focus();
  await page.keyboard.press("Tab");
  expect(
    await dialog.evaluate((element) => element.contains(document.activeElement)),
    "Tab stays in the dialog",
  ).toBe(true);

  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(opener).toBeFocused();
});

test("the helper panel takes the keyboard and gives it back", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const bubble = page.getByRole("button", { name: text("helper.open"), exact: true });
  await bubble.click();
  const dialog = page.getByRole("dialog", { name: text("helper.title") });
  await expect(dialog).toBeVisible();
  expect(
    await dialog.evaluate((element) => element.contains(document.activeElement)),
    "the helper takes the focus when it opens",
  ).toBe(true);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: text("helper.open"), exact: true })).toBeFocused();
});

test("a refused field is announced and takes the focus", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await page.getByRole("button", { name: text("partners.action.create"), exact: true }).click();

  const name = page.getByLabel(text("partners.field.name"));
  await expect(name).toBeVisible();
  await page.getByRole("button", { name: text("action.save"), exact: true }).click();

  await expect(name).toHaveAttribute("aria-invalid", "true");
  const alert = page.getByRole("alert");
  await expect(alert).toHaveText(text("field.required"));
  await expect(name).toBeFocused();
  const described = await name.getAttribute("aria-describedby");
  expect(described).toBeTruthy();
  await expect(page.locator(`#${described}`)).toHaveText(text("field.required"));
});

test("the palette names the result the arrow keys select", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await page.keyboard.press("Control+k");
  const palette = page.getByRole("dialog", { name: text("shell.palette") });
  await expect(palette).toBeVisible();

  const box = palette.getByRole("combobox", { name: text("shell.palette") });
  await expect(box).toBeVisible();
  await expect(box).toHaveAttribute("aria-expanded", "true");
  const listId = await box.getAttribute("aria-controls");
  expect(listId).toBeTruthy();
  const list = page.locator(`#${listId}`);
  await expect(list).toHaveAttribute("role", "listbox");

  await box.fill("num");
  const options = palette.getByRole("option");
  await expect(options.first()).toBeVisible();
  await page.keyboard.press("ArrowDown");
  const active = await box.getAttribute("aria-activedescendant");
  expect(active).toBeTruthy();
  const chosen = page.locator(`#${active}`);
  await expect(chosen).toHaveAttribute("role", "option");
  await expect(chosen).toHaveAttribute("aria-selected", "true");
  await expect(options.first()).toHaveAttribute("aria-selected", "false");
});

test("a calendar appointment says which day it is on", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const month = (await workspaceToday(page, token)).slice(0, 7);
  const title = `Numune teslimi ${unique()}`;
  const days = [`${month}-05`, `${month}-06`];
  for (const day of days) {
    const made = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: {
        surfaceId: "",
        action: "company_events.create",
        context: { title, startsAt: `${day}T09:30` },
      },
    });
    expect(made.ok(), await made.text()).toBeTruthy();
  }
  await openEntry(page, text("calendar.nav.month"));
  await expect(page.getByRole("heading", { name: text("calendar.title.month") })).toBeVisible();

  const nameOf = (day: string) =>
    new Intl.DateTimeFormat("tr-TR", {
      weekday: "long",
      day: "numeric",
      month: "long",
      year: "numeric",
      timeZone: "UTC",
    }).format(new Date(`${day}T12:00:00Z`));

  for (const day of days) {
    await expect(
      page.getByRole("button", { name: new RegExp(`${nameOf(day)}.*${title}`) }),
      `the appointment on ${day} names its day`,
    ).toBeVisible();
  }
});

test("a list row is reached and opened from the keyboard", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const name = `Klavye ${unique()}`;
  const made = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "partners.create", context: { name } },
  });
  expect(made.ok(), await made.text()).toBeTruthy();

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();

  const search = page.getByPlaceholder(text("list.search"));
  await search.fill(name);
  const row = page.getByRole("row", { name: new RegExp(name) });
  await expect(row).toBeVisible();
  // The list is drawn before the search is asked for, so the row is visible
  // while the other rows are still there. Wait for the search to leave the
  // one row: Tab then walks the list that stays, not one about to be redrawn.
  await expect(page.locator("main table.xl-list-table tbody tr")).toHaveCount(1);
  const open = row.getByRole("button").first();
  await expect(open).toHaveCount(1);

  const tabToTheRow = async () => {
    await search.focus();
    for (let pressed = 0; pressed < 20; pressed += 1) {
      if (await open.evaluate((element) => element === document.activeElement)) return;
      await page.keyboard.press("Tab");
    }
  };

  await tabToTheRow();
  await expect(open).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name })).toBeVisible();

  // The same row, opened with the other key a button answers to.
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await search.fill(name);
  await expect(row).toBeVisible();
  await expect(page.locator("main table.xl-list-table tbody tr")).toHaveCount(1);
  await tabToTheRow();
  await expect(open).toBeFocused();
  await page.keyboard.press("Space");
  await expect(page.getByRole("heading", { name })).toBeVisible();
});
