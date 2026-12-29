import { expect, test } from "@playwright/test";
import { labels, openEntry, showFullMenu, signIn, unique, valueBeside } from "./session";

// The phase-0 acceptance test.
//
// Everything on this page arrived as A2UI messages built from a module's
// surface files. There is no partners component in this application and no
// route for partners either: opening the form is an action like saving a
// record.
//
// The expected text is never written here. A test that hardcodes a label is
// a second copy of the dictionary, and the two drift. Instead the test asks the
// server what a code means and then checks the page says exactly that, which
// also proves the dictionary reaches the browser at all.

test("a partner added in the form appears in the list", { tag: "@path" }, async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  // Asked for by name: which screen this client opens on belongs to the
  // server's menu, and this test is about the list rather than about that.
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  await page.getByRole("button", { name: text("partners.action.create") }).click();

  const nameField = page.getByLabel(text("partners.field.name"));
  await expect(nameField).toBeVisible();

  const name = `Acme ${unique()}`;
  await nameField.fill(name);
  // A field with two words in its name. What was typed here used to be dropped
  // on its way to the server, because the form sent `tax_number` and the action
  // reads `taxNumber`, and the save still said yes.
  // Not 1234567890: the import walk loads that number in this same
  // workspace (spec 164).
  await page.getByLabel(text("partners.field.tax_number")).fill("0010000009");
  await page.getByRole("button", { name: text("action.save") }).click();

  // Back on the list, with the new row, and without a page reload.
  await expect(page.getByRole("cell", { name })).toBeVisible();

  const token = await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"));
  const listed = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "partners.list", context: { query: name } },
  });
  const rows = ((await listed.json()) as { rows: { name: string; taxNumber: string | null }[] }).rows;
  expect(rows.find((row) => row.name === name)?.taxNumber).toBe("0010000009");
});

test("a rule the server keeps is shown on the field that broke it", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await openEntry(page, text("partners.nav.partners"));
  await page.getByRole("button", { name: text("partners.action.create") }).click();
  const nameField = page.getByLabel(text("partners.field.name"));

  // The schema refuses a blank name. The refusal must land on that field,
  // which is what the error contract's `field` is for.
  await nameField.fill("   ");
  await page.getByRole("button", { name: text("action.save") }).click();

  await expect(nameField).toBeFocused();
  await expect(nameField).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText(text("db.invalid_value"))).toBeVisible();
});

test("the screen is drawn from the catalog, not from a page written by hand", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("partners.nav.partners"));

  // Column headings come from the module's surface file and its dictionary.
  for (const code of [
    "partners.field.code",
    "partners.field.name",
    "partners.field.kind",
    "partners.field.email",
  ]) {
    await expect(page.getByRole("columnheader", { name: text(code) })).toBeVisible();
  }
});

test("a field's own checks answer before anything is sent, on the box that is wrong", async ({ page }) => {
  // `checks` was declared on twenty-one fields and read by none: an empty name
  // went to the server to be refused there. Now the field answers first, in
  // the dictionary's words — and nothing leaves the browser until it passes.
  await signIn(page);
  const text = await labels(page);
  const sent: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/api/v1/action") && request.postData()?.includes("partners.create")) {
      sent.push(request.postData() ?? "");
    }
  });

  await openEntry(page, text("partners.nav.partners"));
  await page.getByRole("button", { name: text("partners.action.create") }).click();
  const nameField = page.getByLabel(text("partners.field.name"));
  await expect(nameField).toHaveAttribute("aria-required", "true");

  // Nothing typed.
  await page.getByRole("button", { name: text("action.save") }).click();
  await expect(nameField).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText(text("field.required"))).toBeVisible();

  // A name, and an address that is not one.
  await nameField.fill(`Checked ${unique()}`);
  const email = page.getByLabel(text("partners.field.email"));
  await email.fill("not an address");
  await page.getByRole("button", { name: text("action.save") }).click();
  await expect(email).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText(text("field.not_an_email"))).toBeVisible();
  expect(sent, "a form its own checks refuse sends nothing").toHaveLength(0);

  // Put right, it goes.
  await email.fill("someone@example.com");
  await page.getByRole("button", { name: text("action.save") }).click();
  await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
  expect(sent).toHaveLength(1);
});

// A typo in a customer's name is a click and a keystroke (spec 009): the
// partner's own screen, opened from the list, has no Edit button, and its
// values are corrected where they are read. Somebody who may only look opens
// the same screen and reads the same values, and nothing on it is a thing to
// click.
test("a partner's name is corrected by clicking it, and a member of staff only reads it", async ({
  page,
}) => {
  const token = await signIn(page);
  const text = await labels(page);
  const act = async (action: string, context: Record<string, unknown>) => {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
    return answer.json();
  };
  const stamp = unique();
  const typo = `Acme Kimay ${stamp}`;
  const right = `Acme Kimya ${stamp}`;
  // And a telephone number, which is a call as well (Yerly's spec 025).
  await act("partners.create", { name: typo, phone: "0212 555 00 00" });
  const correctName = page.getByTitle(
    text("detail.correct").replace("{field}", text("partners.field.name")),
    { exact: true },
  );
  const open = async () => {
    await openEntry(page, text("partners.nav.partners"));
    await expect(page.getByRole("heading", { name: text("partners.title.list") })).toBeVisible();
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    await page.getByRole("row", { name: new RegExp(stamp) }).click();
    await expect(page.getByRole("heading", { name: new RegExp(stamp) })).toBeVisible();
  };

  await open();
  await expect(page.getByRole("link", { name: text("detail.call"), exact: true })).toHaveAttribute(
    "href",
    "tel:+902125550000",
  );
  await correctName.click();
  const box = page.getByLabel(text("partners.field.name"), { exact: true });
  // Hold the reread until the next editor contains unsaved text.
  let release!: () => void;
  const delayed = new Promise<void>(resolve => { release = resolve; });
  await page.route("**/api/v1/action", async route => {
    if (route.request().postDataJSON().action?.name === "screen:partners.partner") await delayed;
    await route.continue();
  });
  await box.fill(right);
  await box.press("Enter");
  await page.getByTitle(text("detail.correct").replace("{field}", text("partners.field.phone")), { exact: true }).click();
  const phone = page.getByLabel(text("partners.field.phone"), { exact: true });
  await phone.fill("012345");
  release();
  await expect(page.getByRole("heading", { name: right })).toBeVisible();
  await expect(phone).toHaveValue("012345");
  await expect(phone).toBeFocused();
  await phone.press("Escape");
  await expect(page.getByRole("heading", { name: right })).toBeVisible();
  await expect(page.getByRole("cell", { name: text("audit.action.partners.update"), exact: true })).toHaveCount(1);

  // Somebody who may only look.
  const invited = `staff-${stamp}@example.com`;
  const password = "a long enough password for anyone";
  await act("identity.invite", { email: invited, name: "Staff", role: "staff" });
  await act("identity.set_password", { email: invited, password });
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(invited);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({ timeout: 15_000 });
  await showFullMenu(page, text);

  await open();
  await expect(valueBeside(page, text("partners.field.name"))).toHaveText(right);
  await expect(correctName).toHaveCount(0);
  // A click on the value is a click on text: no box opens.
  await valueBeside(page, text("partners.field.name")).click();
  await expect(page.getByLabel(text("partners.field.name"), { exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: text("partners.action.archive") })).toHaveCount(0);
  // Read only, the number itself is the call.
  await expect(page.getByRole("link", { name: "+902125550000", exact: true })).toHaveAttribute(
    "href",
    "tel:+902125550000",
  );
});
