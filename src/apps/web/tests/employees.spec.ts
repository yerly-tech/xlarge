import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// A card is added with a position chosen from the positions the module sowed,
// and the directory — which everybody may open — shows the person without the
// days they were hired or left and without the account they sign in with.
//
// The expected text is never written here: every label comes from the
// dictionary the server sends.

test("an employee is added from the form and the directory shows them without the dates", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);

  await openEntry(page, text("employees.nav.employees"));
  await expect(page.getByRole("heading", { name: text("employees.title.list") })).toBeVisible();
  await page.getByRole("button", { name: text("employees.action.create") }).click();

  // The positions came from `employees.positions`: thirteen are sown when a
  // workspace is granted the module.
  const position = page.getByLabel(text("employees.field.position"));
  await expect(position).toBeVisible();
  await expect(position.locator("option", { hasText: "ANALYST" })).toHaveCount(1);

  const name = `Ayla ${unique()}`;
  await page.getByLabel(text("employees.field.name")).fill(name);
  await page.getByLabel(text("employees.field.phone")).fill("0212 555 00 00");
  await position.selectOption({ label: "ANALYST" });
  await page.getByLabel(text("employees.field.hired_at")).fill("2026-01-15");
  await page.getByRole("button", { name: text("action.save") }).click();

  await expect(page.getByRole("heading", { name: text("employees.title.list") })).toBeVisible();
  await expect(page.getByRole("cell", { name })).toBeVisible();

  await openEntry(page, text("employees.nav.directory"));
  await expect(page.getByRole("heading", { name: text("employees.title.directory") })).toBeVisible();
  await expect(page.getByRole("cell", { name })).toBeVisible();
  await expect(page.getByRole("cell", { name: "0212 555 00 00" })).toBeVisible();
  await expect(page.getByRole("columnheader", { name: text("employees.field.hired_at") })).toHaveCount(0);
  await expect(page.getByRole("columnheader", { name: text("employees.field.user") })).toHaveCount(0);
});

test("a box left as the form drew it saves the answer it is showing", async ({ page }) => {
  // The collar starts at "other" and is asked for every time. A control only
  // writes to the draft when somebody changes it, so accepting what it shows
  // sent nothing at all — while the client's own `required` read the same
  // default and let it through. The person saw a filled-in box refused for
  // being empty, which is the client saying two things at once.
  await signIn(page);
  const text = await labels(page);

  await openEntry(page, text("employees.nav.positions"));
  await expect(page.getByRole("heading", { name: text("employees.title.positions") })).toBeVisible();
  await page.getByRole("button", { name: text("employees.action.add_position") }).click();

  // turkish-on-purpose: a person types a Turkish job title, which is the
  // value this test follows all the way to the row it is saved in.
  const code = `LAB${unique()}`;
  await page.getByLabel(text("employees.field.code")).fill(code);
  await page.getByLabel(text("employees.field.name")).fill("Muhasebe asistanı");
  // Never touched: what it shows is the answer.
  await expect(page.getByLabel(text("employees.field.collar"))).toHaveValue("other");
  await page.getByRole("button", { name: text("action.save") }).click();

  // Saved, with the collar the box was showing, and no refusal anywhere.
  await expect(page.getByRole("heading", { name: text("employees.title.positions") })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  const row = page.getByRole("row", { name: new RegExp(code) });
  await expect(row).toBeVisible();
  await expect(row.getByRole("cell", { name: text("employees.collar.other"), exact: true })).toBeVisible();
});

// A card is corrected where it is read (spec 009): the previous panel's "no
// Edit button; click the value to correct it". A click opens the box a form
// would have, Enter saves that one field, Escape leaves it as it was, and the
// history says what changed. Leaving and coming back are offered by what the
// card says: one or the other, never both.
test("a card is corrected by clicking its values, and leaving and coming back are offered in turn", async ({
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
  const name = `Ayla ${stamp}`;
  const department = `Quality ${stamp}`;
  const manager = await act("employees.create", { name: `Manager ${stamp}` });
  await act("employees.create", { name, manager: manager.id });
  await act("employees.leave", { id: manager.id, version: manager.version, leftAt: "2026-01-31" });
  await act("departments.create", { code: `Q${stamp}`, name: department });
  const correct = (label: string) =>
    page.getByTitle(text("detail.correct").replace("{field}", text(label)), { exact: true });

  await openEntry(page, text("employees.nav.employees"));
  await expect(page.getByRole("heading", { name: text("employees.title.list") })).toBeVisible();
  await page.getByPlaceholder(text("list.search")).fill(name);
  await page.getByRole("cell", { name, exact: true }).click();
  await expect(page.getByRole("heading", { name })).toBeVisible();
  await expect(page.getByRole("heading").getByText(text("employees.archived.false"))).toBeVisible();

  // A former manager is still the saved value, even inside the picker.
  await correct("employees.field.manager").click();
  const managerBox = page.getByRole("combobox", { name: text("employees.field.manager"), exact: true });
  await expect(managerBox).toHaveValue(manager.id);
  await expect(managerBox.locator("option:checked")).toHaveText(manager.name);
  await managerBox.press("Enter");
  await expect(correct("employees.field.manager")).toHaveText(manager.name);

  // Click the name, type, Enter: the screen reads the card again and says the
  // new name, and its history says the card was changed.
  const renamed = `${name} Demirci`;
  await correct("employees.field.name").click();
  const box = page.getByLabel(text("employees.field.name"), { exact: true });
  await expect(box).toBeFocused();
  await expect(box).toHaveValue(name);
  await box.fill(renamed);
  // An IME uses Enter to confirm its conversion; that Enter is not a save.
  await box.dispatchEvent("keydown", { key: "Enter", isComposing: true });
  await box.dispatchEvent("keydown", { key: "Enter", keyCode: 229 });
  await expect(box).toBeVisible();
  await expect(page.getByRole("heading", { name: renamed })).toHaveCount(0);
  await box.press("Enter");
  await expect(page.getByRole("heading", { name: renamed })).toBeVisible();
  const changes = page.getByRole("cell", { name: text("audit.action.employees.update"), exact: true });
  await expect(changes).toHaveCount(1);

  // Escape leaves it as it was, and writes nothing.
  await correct("employees.field.name").click();
  await page.getByLabel(text("employees.field.name"), { exact: true }).fill("Somebody else");
  await page.getByLabel(text("employees.field.name"), { exact: true }).press("Escape");
  await expect(page.getByLabel(text("employees.field.name"), { exact: true })).toHaveCount(0);
  await expect(correct("employees.field.name")).toHaveText(renamed);
  await expect(changes).toHaveCount(1);

  // An empty value is there to be filled: a work phone, then a department
  // from the departments' own list.
  await correct("employees.field.phone").click();
  await page.getByLabel(text("employees.field.phone"), { exact: true }).fill("0212 555 00 00");
  await page.getByLabel(text("employees.field.phone"), { exact: true }).press("Enter");
  await expect(correct("employees.field.phone")).toHaveText("0212 555 00 00");
  await correct("employees.field.department").click();
  // Its label holds the options too, so it is found by its role and name.
  const departments = page.getByRole("combobox", { name: text("employees.field.department"), exact: true });
  await expect(departments).toBeFocused();
  await departments.selectOption({ label: department });
  await departments.press("Enter");
  await expect(correct("employees.field.department")).toHaveText(department);
  await expect(changes).toHaveCount(3);

  // Leaving: asked about first, then the card is archived and the phone
  // cleared in one write, and coming back is what is offered now.
  const leave = page.getByRole("button", { name: text("employees.action.leave"), exact: true });
  const rehire = page.getByRole("button", { name: text("employees.action.rehire"), exact: true });
  await expect(rehire).toHaveCount(0);
  await leave.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(text("employees.field.left_at"), { exact: true }).fill("2026-09-01");
  await dialog.getByRole("button", { name: text("employees.action.leave"), exact: true }).click();
  await dialog.getByRole("button", { name: text("action.yes_go_ahead") }).click();
  await expect(page.getByRole("heading").getByText(text("employees.archived.true"))).toBeVisible();
  await expect(correct("employees.field.phone")).toHaveText("—");
  await expect(leave).toHaveCount(0);

  await rehire.click();
  await page.getByRole("dialog").getByLabel(text("employees.field.hired_at")).fill("2026-09-20");
  await page.getByRole("dialog").getByRole("button", { name: text("employees.action.rehire"), exact: true }).click();
  await expect(page.getByRole("heading").getByText(text("employees.archived.false"))).toBeVisible();
  await expect(rehire).toHaveCount(0);
  await expect(leave).toBeVisible();
});
