import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_EMAIL, labels, openEntry, revealEntry, signIn, unique } from "./session";

// Documents and contracts (spec 021). Every label comes from the dictionary
// the server sends. That a version is kept exactly, a recall is final, a
// folder's documents are never lost and a contract keeps its steps is proved
// in `documents`' tests; here a person registers a document with its file,
// hands it to themselves to read and acknowledges it, and starts a contract.

async function caller(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
}

test("a document is registered with its file, handed out, read and acknowledged", async ({ page }) => {
  test.setTimeout(90_000);
  await signIn(page);
  const text = await labels(page);
  const title = `Sample receipt ${unique()}`;

  await openEntry(page, text("documents.nav.documents"));
  await page.getByRole("button", { name: text("documents.action.register"), exact: true }).click();
  const registering = page.getByRole("dialog");
  await registering.getByLabel(text("documents.field.title"), { exact: true }).fill(title);
  // An upload that waits for an approval, as an older server answers it: no
  // word of what became of it, so nothing is attached and the person is told.
  const picker = registering.getByLabel(text("documents.field.file"));
  await page.route("**/api/v1/files", (route) =>
    route.fulfill({ headers: { "x-xl-approval": "one" }, json: { waiting: true, request: "one" } }), { times: 1 });
  await picker.setInputFiles("tests/fixtures/procedure.pdf");
  await expect(registering.getByRole("alert")).toContainText(text("shell.write_unknown"));
  await expect(registering.getByText("procedure.pdf")).toHaveCount(0);
  await expect(picker).toHaveValue("");
  await picker.setInputFiles("tests/fixtures/procedure.pdf");
  await expect(registering.getByText("procedure.pdf")).toBeVisible();
  await registering.getByRole("button", { name: text("documents.action.register"), exact: true }).click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await expect(page.getByText(/^DOK-\d{4}-\d{4}$/).first()).toBeVisible();

  // The file comes back as a download, never shown in place.
  const answered = page.waitForResponse((response) => response.url().includes("/api/v1/export/documents.file"));
  const saving = page.waitForEvent("download");
  await page.getByRole("button", { name: text("documents.action.download"), exact: true }).click();
  const file = await answered;
  expect(file.status(), await file.text()).toBe(200);
  expect(file.headers()["content-type"]).toBe("application/pdf");
  expect(file.headers()["content-disposition"]).toMatch(/^attachment;/);
  expect(file.headers()["x-content-type-options"]).toBe("nosniff");
  // This machine's browser refuses to write the download it began; the file
  // itself was checked above, by its answer.
  expect((await saving).suggestedFilename()).toMatch(/\.pdf$/);

  // Handed to the person signed in, who finds it on their own list and
  // acknowledges it once.
  await page.getByRole("button", { name: text("documents.action.hand"), exact: true }).click();
  const handing = page.getByRole("dialog");
  await handing.getByRole("combobox", { name: text("documents.field.person") }).selectOption({ label: DEVELOPER_EMAIL });
  await handing.getByRole("button", { name: text("documents.action.hand"), exact: true }).click();
  await openEntry(page, text("documents.nav.my_reading"));
  await page.getByRole("row").filter({ hasText: title }).click();
  await page.getByRole("button", { name: text("documents.action.acknowledge"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("documents.action.acknowledge"), exact: true })).toHaveCount(0);
  await openEntry(page, text("documents.nav.my_reading"));
  await expect(page.getByRole("row").filter({ hasText: title })).toHaveCount(0);
});

test("a contract starts as a draft and is put in force", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const customer = `Customer ${unique()}`;
  await call("partners.create", { name: customer, kind: "customer" });
  const title = `Water analysis ${unique()}`;

  // From 1024 px the entry is in its group's panel beside the rail (spec 213).
  const contracts = page.locator(`button[data-tour="documents.contracts"]`).locator("visible=true");
  await revealEntry(page, contracts);
  await contracts.click();
  await page.getByRole("button", { name: text("documents.action.new_contract"), exact: true }).click();
  const starting = page.getByRole("dialog");
  await starting.getByLabel(text("documents.field.title"), { exact: true }).fill(title);
  await starting.getByRole("combobox", { name: text("documents.field.counterparty") }).selectOption({ label: customer });
  await starting.getByLabel(text("documents.field.starts_on"), { exact: true }).fill("2026-01-01");
  await starting.getByLabel(text("documents.field.ends_on"), { exact: true }).fill("2027-12-31");
  await starting.getByRole("button", { name: text("documents.action.new_contract"), exact: true }).click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await expect(
    page.getByRole("definition").getByText(text("documents.contract_state.draft"), { exact: true }),
  ).toBeVisible();

  await page.getByRole("button", { name: text("documents.action.activate_contract"), exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  await expect(
    page.getByRole("definition").getByText(text("documents.contract_state.active"), { exact: true }),
  ).toBeVisible();
});
