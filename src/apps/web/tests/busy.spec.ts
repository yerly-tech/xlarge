import { expect, test } from "@playwright/test";
import { DEVELOPER_EMAIL, DEVELOPER_PASSWORD, labels, openEntry, signIn, unique } from "./session";

// Busy (spec 141): a write that outlasted a crowd of writers on one row is
// answered 503 `db.busy`. The save carries an Idempotency-Key (spec 032), so
// the client waits the Retry-After and sends that same key once more. The
// first answer was only busy, the second is the save, and the department
// exists once.

test("a form answered busy is sent again with the same key and saves once", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const stamp = unique();
  const code = `B${stamp}`;
  const name = `Busy ${stamp}`;

  let held = false;
  let attempts = 0;
  const keys: string[] = [];
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: { name?: string } } | null;
    if (sent?.action?.name !== "departments.create") return route.continue();
    attempts += 1;
    const key = route.request().headers()["idempotency-key"] ?? "";
    keys.push(key);
    if (held) return route.continue();
    held = true;
    await route.fulfill({
      status: 503,
      headers: { "retry-after": "1" },
      json: { code: "db.busy" },
    });
  });

  await openEntry(page, text("departments.nav.departments"));
  await expect(page.getByRole("heading", { name: text("departments.title.list") })).toBeVisible();
  await page.getByRole("button", { name: text("departments.action.create") }).click();
  await page.getByLabel(text("departments.field.code")).fill(code);
  await page.getByLabel(text("departments.field.name")).fill(name);
  await page.getByRole("button", { name: text("action.save") }).click();

  // The screen says it is waiting, then the same key is sent again and the
  // department is saved. The fields are not asked for a second time.
  await expect(page.getByText(text("shell.server_busy").replace("{seconds}", "1"))).toBeVisible({
    timeout: 1_500,
  });
  await expect(page.getByRole("heading", { name: text("departments.title.list") })).toBeVisible({
    timeout: 10_000,
  });
  expect(held).toBe(true);
  expect(attempts).toBe(2);
  const [firstKey, secondKey] = keys;
  expect(firstKey).toMatch(/^[0-9a-f]{32}$/);
  expect(secondKey).toBe(firstKey);
  await page.getByPlaceholder(text("list.search")).fill(name);
  await expect(page.getByRole("cell", { name, exact: true })).toBeVisible();
});

test("a busy read waits as Retry-After says, says so, and asks once more", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  let attempts = 0;
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: { name?: string } } | null;
    if (sent?.action?.name !== "screen:departments.list") return route.continue();
    attempts += 1;
    if (attempts > 1) return route.continue();
    await route.fulfill({
      status: 503,
      headers: { "retry-after": "2" },
      json: { code: "db.busy" },
    });
  });

  await openEntry(page, text("departments.nav.departments"));
  // The person sees why the screen is taking a moment.
  await expect(
    page.getByText(text("shell.server_busy").replace("{seconds}", "2")),
  ).toBeVisible({ timeout: 1_500 });
  // And the read is asked once more, after the server's two seconds.
  await expect(page.getByRole("heading", { name: text("departments.title.list") })).toBeVisible({
    timeout: 10_000,
  });
  expect(attempts).toBe(2);
});

test("a save whose answer was lost keeps its key past a session that ended, and saves once", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const stamp = unique();
  const code = `L${stamp}`;
  const name = `Lost ${stamp}`;

  const keys: string[] = [];
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: { name?: string } } | null;
    if (sent?.action?.name !== "departments.create") return route.continue();
    keys.push(route.request().headers()["idempotency-key"] ?? "");
    if (keys.length === 1) {
      // The server does it, and nobody hears so.
      await route.fetch();
      return route.abort();
    }
    // Then the session is over, which the door says before it reads the key.
    if (keys.length === 2) return route.fulfill({ status: 401, json: { code: "identity.no_session" } });
    return route.continue();
  });
  const fill = async () => {
    await openEntry(page, text("departments.nav.departments"));
    await page.getByRole("button", { name: text("departments.action.create") }).click();
    await page.getByLabel(text("departments.field.code")).fill(code);
    await page.getByLabel(text("departments.field.name")).fill(name);
  };
  const save = page.getByRole("button", { name: text("action.save") });

  await fill();
  await save.click();
  await expect.poll(() => keys.length).toBe(1);
  await expect(save).toBeEnabled();
  await save.click();

  // The same person signs in again, on the page as it is, and enters it again.
  await page.getByLabel(text("auth.field.email")).fill(DEVELOPER_EMAIL);
  await page.getByLabel(text("auth.field.password")).fill(DEVELOPER_PASSWORD);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({ timeout: 15_000 });
  await fill();
  const answered = page.waitForResponse((response) =>
    (response.request().postData() ?? "").includes('"departments.create"'),
  );
  await save.click();
  expect(await (await answered).json()).toMatchObject({ repeated: true });
  expect(keys.length).toBe(3);
  expect(keys[0]).toMatch(/^[0-9a-f]{32}$/);
  expect(new Set(keys).size).toBe(1);
});
