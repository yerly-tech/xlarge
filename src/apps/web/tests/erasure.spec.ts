import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, showFullMenu, signIn, unique } from "./session";

// Erasing a person's data (spec 030), as the people who do it see it: the
// owner asks from the partner's card, with a reason, and is told the company
// decides; a manager says yes in the approvals inbox; the partner's screen
// then says the record is erased, and the erasure screen lists what went.

/** Run one action the way a screen does, with a session's token. */
async function act(page: Page, token: string, action: string, context: unknown) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  return { status: answer.status(), body: await answer.json() };
}

/** Sign in through the screen as somebody other than the developer. */
async function signInAs(page: Page, email: string, password: string) {
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  const token = await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"));
  if (!token) throw new Error("signed in, but the client kept no session");
  await showFullMenu(page, text);
  return token;
}

/** The partner's card, found by a word of its name or by its code. */
async function openPartner(page: Page, stamp: string) {
  const text = await labels(page);
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await page.getByPlaceholder(text("list.search")).fill(stamp);
  await page.getByRole("row", { name: new RegExp(stamp) }).click();
}

test("the owner asks, a manager approves, and the partner's screen says it is erased", async ({ page }) => {
  const owner = await signIn(page);
  const text = await labels(page);
  const stamp = unique();
  const name = `Ayse Yilmaz ${stamp}`;
  const made = await act(page, owner, "partners.create", {
    name,
    kind: "customer",
    email: `ayse-${stamp}@example.com`,
    phone: "0532 000 00 00",
  });
  expect(made.status, JSON.stringify(made.body)).toBe(200);
  const { id, code } = made.body as { id: string; code: string };

  // Somebody to say yes: never the owner who asks.
  const manager = `decider-${stamp}@example.com`;
  const password = "a long enough password for anyone";
  for (const call of [
    { action: "identity.invite", context: { email: manager, name: "Decider", role: "manager" } },
    { action: "identity.set_password", context: { email: manager, password } },
  ]) {
    const done = await act(page, owner, call.action, call.context);
    expect(done.status, `${call.action}: ${JSON.stringify(done.body)}`).toBe(200);
  }

  // The owner asks from the card, is told who decides, and confirms.
  await openPartner(page, stamp);
  await expect(page.getByRole("heading", { name })).toBeVisible();
  await page.getByRole("button", { name: text("erasure.action.ask"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText(text("erasure.text.who_decides"))).toBeVisible();
  await dialog.getByLabel(text("erasure.field.reason")).selectOption({ label: text("erasure.reason.asked") });
  await dialog.getByRole("button", { name: text("erasure.action.ask"), exact: true }).click();
  await dialog.getByRole("button", { name: text("action.yes_go_ahead") }).click();
  await expect(page.getByRole("heading", { name: text("erasure.title.page") })).toBeVisible();
  await expect(page.getByRole("cell", { name: `partner:${id}` })).toBeVisible();

  // Asked is not erased.
  const still = await act(page, owner, "partners.get", { id });
  expect((still.body as { name: string }).name).toBe(name);

  // The manager says yes on the decide form.
  const decider = await signInAs(page, manager, password);
  const inbox = await act(page, decider, "approvals.inbox", {});
  const step = (inbox.body as { rows: { id: string; about: string }[] }).rows.find(
    (row) => row.about === `partner:${id}`,
  );
  expect(step, JSON.stringify(inbox.body)).toBeTruthy();
  await openEntry(page, text("approvals.nav.waiting"));
  await page.getByRole("button", { name: text("approvals.action.decide") }).click();
  await page.getByLabel(text("approvals.field.step")).selectOption({ value: step?.id ?? "" });
  await page.getByLabel(text("approvals.field.decision")).selectOption({ label: text("approvals.decision.approved") });
  await page.getByRole("button", { name: text("approvals.action.decide") }).click();
  await page.getByRole("button", { name: text("action.yes_go_ahead") }).click();
  await expect(page.getByRole("heading", { name: text("approvals.title.waiting") })).toBeVisible();

  // The partner's screen says it is erased, and the erasure screen says what
  // went, with no value.
  await openPartner(page, code);
  await expect(page.getByRole("heading", { name: /Erased #\d+/ })).toBeVisible();
  const erased = await act(page, owner, "partners.get", { id });
  expect(erased.body).toMatchObject({ email: null, phone: null });
  await openEntry(page, text("erasure.nav.page"));
  await expect(page.getByRole("heading", { name: text("erasure.title.page") })).toBeVisible();
  await expect(page.getByRole("cell", { name: text("erasure.state.approved") }).first()).toBeVisible();
  await expect(page.getByText(`ayse-${stamp}@example.com`)).toHaveCount(0);
});
