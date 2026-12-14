import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, showFullMenu, signIn, unique } from "./session";

// A saved filter is its author until a manager shares it. Everybody may use a
// shared one; only its author may remove it, and only while it is still
// private may its author share it. The list offers just those acts.

type Person = { email: string; password: string };
type Answer = { status: number; body: Record<string, unknown> };

/** Run one action the way a screen does, with a session token. */
async function act(page: Page, token: string, action: string, context: unknown): Promise<Answer> {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  return { status: answer.status(), body: await answer.json() };
}

/** Sign in as somebody other than the developer, through the screen. */
async function signInAs(page: Page, who: Person): Promise<string> {
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(who.email);
  await page.getByLabel(text("auth.field.password")).fill(who.password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  const token = await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"));
  if (!token) throw new Error("signed in, but the client kept no session");
  await showFullMenu(page, text);
  return token;
}

/** Save a filter on a list and read back the id and version it was given. */
async function saveFilter(page: Page, token: string, name: string): Promise<{ id: string; version: number }> {
  const answer = await act(page, token, "filters.save", { surface: "partners.list", name, spec: { query: "Table" } });
  expect(answer.status, JSON.stringify(answer.body)).toBe(200);
  const row = answer.body as { id?: unknown; version?: unknown };
  if (typeof row.id !== "string" || typeof row.version !== "number") {
    throw new Error("the saved filter has no id and version");
  }
  return { id: row.id, version: row.version };
}

/** Share a filter its author saved. */
async function share(page: Page, token: string, filter: { id: string; version: number }): Promise<void> {
  const answer = await act(page, token, "filters.publish", filter);
  expect(answer.status, JSON.stringify(answer.body)).toBe(200);
}

test("a shared filter offers only what its reader may do", async ({ page }) => {
  test.setTimeout(120_000);
  const owner = await signIn(page);
  const text = await labels(page);
  const stamp = unique();
  const managerEmail = `filter-manager-${stamp}@example.com`;
  const password = "a long enough password for anyone";
  for (const call of [
    { action: "identity.invite", context: { email: managerEmail, name: "Filter manager", role: "manager" } },
    { action: "identity.set_password", context: { email: managerEmail, password } },
  ]) {
    const done = await act(page, owner, call.action, call.context);
    expect(done.status, `${call.action}: ${JSON.stringify(done.body)}`).toBe(200);
  }

  const manager = await signInAs(page, { email: managerEmail, password });
  const shared = await saveFilter(page, manager, `Shared ${stamp}`);
  await share(page, manager, shared);

  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  const ownerAgain = await signIn(page);
  const mine = await saveFilter(page, ownerAgain, `Mine ${stamp}`);
  const mineShared = await saveFilter(page, ownerAgain, `Mine shared ${stamp}`);
  await share(page, ownerAgain, mineShared);

  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") }).first()).toBeVisible();
  const bar = page.locator("main .xl-list-bar").first();
  const openFilters = async () => {
    await bar.getByRole("button", { name: text("list.filters"), exact: true }).click();
    const dialog = page.getByRole("dialog", { name: text("list.filters") });
    await expect(dialog).toBeVisible();
    return dialog;
  };
  const choose = async (dialog: Awaited<ReturnType<typeof openFilters>>, id: string) => {
    await dialog.getByLabel(text("list.filters"), { exact: true }).selectOption(id);
  };

  // A filter somebody else shared: use it, and nothing more.
  let saved = await openFilters();
  await choose(saved, shared.id);
  saved = await openFilters();
  await expect(saved.getByRole("button", { name: text("list.drop"), exact: true })).toHaveCount(0);
  await expect(saved.getByRole("button", { name: text("list.publish"), exact: true })).toHaveCount(0);

  // A private filter of this person: remove it, or share it.
  await choose(saved, mine.id);
  saved = await openFilters();
  await expect(saved.getByRole("button", { name: text("list.drop"), exact: true })).toHaveCount(1);
  await expect(saved.getByRole("button", { name: text("list.publish"), exact: true })).toHaveCount(1);

  // One this person already shared: still theirs to remove, but not to share again.
  await choose(saved, mineShared.id);
  saved = await openFilters();
  await expect(saved.getByRole("button", { name: text("list.drop"), exact: true })).toHaveCount(1);
  await expect(saved.getByRole("button", { name: text("list.publish"), exact: true })).toHaveCount(0);
});
