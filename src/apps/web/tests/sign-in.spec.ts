import { expect, test } from "@playwright/test";
import {
  DEVELOPER_EMAIL,
  DEVELOPER_PASSWORD,
  expectNobodySignedIn,
  expectSignedInAs,
  labels,
  openEntry,
  showFullMenu,
  signIn,
  unique,
} from "./session";

// The door, from the outside.
//
// There is no login page in this client. The sign-in screen arrives as A2UI
// messages from the server exactly as every other screen does, which is what
// lets the mobile app, the desktop app and an agent show the same thing without
// a second implementation of it.

test("a stranger is shown the door and nothing else", async ({ page }) => {
  await page.route("**/api/v1/demo", (route) =>
    route.fulfill({ json: { frontDoor: false, legal: "https://legal.example" } }),
  );
  await page.goto("/");
  const text = await labels(page);

  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
  const signInButton = page.getByRole("button", { name: text("auth.action.sign_in"), exact: true });
  const door = page.locator("form").filter({ has: signInButton });
  await expect(door.getByRole("checkbox")).toHaveCount(0);
  await expect(signInButton.locator("xpath=..").getByRole("link", { name: text("demo.legal.privacy") })).toHaveAttribute(
    "href",
    "https://legal.example/privacy/",
  );

  // Not a single row of anybody's data, and not even the shape of the list.
  await expect(page.getByRole("table")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toHaveCount(0);
});

// A product with a page of its own (Yerly's spec 027) names it in every
// "no session" answer, and a stranger is sent there; the address `/#sign-in`,
// which such a page's own button leads to, still opens the door. xlarge names
// none, so the answer is given one here, and the page is a stand-in.
test("a stranger is sent to the product's own page, and #sign-in opens the door", async ({ page }) => {
  await page.route("**/api/v1/action", async (route) => {
    const response = await route.fetch();
    if (response.status() !== 401) return route.fulfill({ response });
    const body = await response.json();
    body.params = { ...(body.params ?? {}), frontPage: "/tanitim/" };
    return route.fulfill({ response, json: body });
  });
  await page.route("**/tanitim/", (route) =>
    route.fulfill({ contentType: "text/html", body: "<!doctype html><h1>The showcase</h1>" }),
  );
  await page.goto("/");
  await expect(page).toHaveURL(/\/tanitim\/$/);
  await expect(page.getByRole("heading", { name: "The showcase" })).toBeVisible();

  await page.goto("/#sign-in");
  const text = await labels(page);
  await expect(page.getByLabel(text("auth.field.email"))).toBeVisible();
  await expect(page).toHaveURL(/#sign-in$/);
});

test("the password field hides what is typed in it", async ({ page }) => {
  await page.goto("/");
  const text = await labels(page);
  await expect(page.getByLabel(text("auth.field.password"))).toHaveAttribute("type", "password");
});

// A password manager fills a box it can name (2026-10-11): with no
// name and no `autocomplete`, Apple Passwords offered nothing at the door and
// no authenticator code on the second step.
test("a password manager knows what each box at the door holds", async ({ page }) => {
  await page.goto("/");
  const text = await labels(page);
  const email = page.getByLabel(text("auth.field.email"));
  await expect(email).toHaveAttribute("autocomplete", "username");
  await expect(email).toHaveAttribute("name", "email");
  const password = page.getByLabel(text("auth.field.password"));
  await expect(password).toHaveAttribute("autocomplete", "current-password");
  await expect(password).toHaveAttribute("name", "password");

  // The code sent by e-mail is digits, and a phone offers it from the mail.
  await page.getByRole("button", { name: text("auth.action.have_a_code") }).click();
  const code = page.getByLabel(text("auth.field.code"), { exact: true });
  await expect(code).toHaveAttribute("autocomplete", "one-time-code");
  await expect(code).toHaveAttribute("inputmode", "numeric");
  await expect(code).toHaveAttribute("name", "code");
});

test("a wrong password is refused in words the person can read", async ({ page }) => {
  await page.goto("/");
  const text = await labels(page);

  await page.getByLabel(text("auth.field.email")).fill(DEVELOPER_EMAIL);
  await page.getByLabel(text("auth.field.password")).fill("not the password");
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();

  // The code becomes a sentence through the same dictionary every other refusal
  // uses, and it says nothing about which half was wrong.
  await expect(page.getByText(text("identity.bad_credentials"))).toBeVisible();
  await expect(page.getByRole("table")).toHaveCount(0);
});

test("a session survives a reload, and signing out ends it", { tag: "@path" }, async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await page.reload();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();

  // Signing out is not a screen yet, so it is sent the way any client sends an
  // action. What matters here is what happens next: the door, not the list.
  await page.evaluate(async () => {
    const token = window.sessionStorage.getItem("xlarge.session");
    await fetch("/api/v1/action", {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify({ surfaceId: "", action: "auth.sign_out", context: {} }),
    });
  });

  await page.reload();
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
  await expect(page.getByRole("table")).toHaveCount(0);
});

test("a token the server never issued opens nothing", async ({ page }) => {
  await page.goto("/");
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.setItem("xlarge.session", "0".repeat(64)));

  await page.reload();
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
  // And the client throws away what it was carrying, rather than keeping a
  // token it has been told is worthless.
  expect(await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"))).toBeNull();
});

test("signing in lands on the screen that was asked for", async ({ page }) => {
  const token = await signIn(page);
  expect(token.length).toBe(64);
  const text = await labels(page);
  await expect(page.getByLabel(text("auth.field.password"))).toHaveCount(0);

  // Somewhere that is not the screen this client opens on, and then a session
  // that ends underneath them: an owner elsewhere, or the night.
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  const ended = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "auth.sign_out", context: {} },
  });
  expect(ended.status()).toBe(200);

  // The next click finds the door. Signing in again goes where they were
  // going, not to the first screen of the menu.
  await openEntry(page, text("partners.nav.partners"));
  await page.getByLabel(text("auth.field.email")).fill(DEVELOPER_EMAIL);
  await page.getByLabel(text("auth.field.password")).fill(DEVELOPER_PASSWORD);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
});

test("somebody with a code finds the door made for it", async ({ page }) => {
  // An owner made on the command line has a printed code and no password. The
  // first run in the deployment guide depends on this screen existing.
  await page.goto("/");
  const text = await labels(page);

  await page.getByRole("button", { name: text("auth.action.have_a_code") }).click();
  await expect(page.getByLabel(text("auth.field.code"))).toBeVisible();
  await expect(page.getByLabel(text("auth.field.password"))).toHaveCount(0);

  await page.getByLabel(text("auth.field.email")).fill(DEVELOPER_EMAIL);
  await page.getByLabel(text("auth.field.code")).fill("000000");
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByText(text("identity.bad_credentials"))).toBeVisible();

  // And back to the password, for somebody who has one after all.
  await page.getByRole("button", { name: text("auth.action.use_password") }).click();
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
});

test("a person chooses a password and signs in with it", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);

  // Somebody of their own, so no other test loses the developer's password.
  const email = `chooser-${unique()}@example.com`;
  const first = "a first password for this test";
  for (const call of [
    { action: "identity.invite", context: { email, name: "Chooser", role: "operator" } },
    { action: "identity.set_password", context: { email, password: first } },
  ]) {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: call.action, context: call.context },
    });
    expect(response.status(), call.action).toBe(200);
  }
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(first);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await showFullMenu(page, text);

  // The screen is in the menu, for everybody.
  await openEntry(page, text("auth.nav.password"));
  const chosen = "a password chosen by hand";
  await page.getByLabel(text("auth.field.new_password")).fill(chosen);
  await page.getByRole("button", { name: text("auth.action.choose_password") }).click();

  // Every session ended with the change, this one too: the door, with nothing
  // of the workspace around it.
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
  await expectNobodySignedIn(page, text, email);
  await expect(page.getByText("Chooser")).toHaveCount(0);

  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(chosen);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expectSignedInAs(page, text, email);
});

test("a person deletes their own account from My account, and it never opens again", async ({ page }) => {
  // Spec 014: the privacy page promises "My account →
  // Delete account", so it is in everybody's menu.
  const token = await signIn(page);
  const text = await labels(page);

  const email = `leaver-${unique()}@example.com`;
  const password = "a password for somebody leaving";
  for (const call of [
    { action: "identity.invite", context: { email, name: "Leaver", role: "operator" } },
    { action: "identity.set_password", context: { email, password } },
  ]) {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action: call.action, context: call.context },
    });
    expect(response.status(), call.action).toBe(200);
  }
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await showFullMenu(page, text);

  await openEntry(page, text("auth.nav.account"));
  await expect(page.getByText(text("auth.text.delete_account"))).toBeVisible();
  // It cannot be undone, so it asks first.
  await page.getByRole("button", { name: text("auth.action.delete_account") }).click();
  await page.getByRole("button", { name: text("action.yes_go_ahead") }).click();

  // The door, and the account behind it is gone.
  await expect(page.getByLabel(text("auth.field.password"))).toBeVisible();
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByText(text("identity.bad_credentials"))).toBeVisible();
});
