import { expect, test, type Locator, type Page } from "@playwright/test";
import { writeFileSync } from "node:fs";
import { labels, openEntry, pickLanguage, signIn } from "./session";

type Box = { field: string; [name: string]: unknown };

/** The components of a wizard with one step for each list of boxes. */
const wizard = (steps: Box[][]) => [
  { id: "root", component: "Wizard", submit: "lab.save", submitLabel: "Save",
    children: steps.map((_, at) => `step${at}`) },
  ...steps.map((boxes, at) => ({
    id: `step${at}`, component: "Card", title: `Step ${at + 1}`, children: boxes.map((box) => box.field),
  })),
  ...steps.flat().map((box) => ({ id: box.field, component: "Field", ...box })),
];

async function form(page: Page, fields: Box[], language = "tr", drawn?: Record<string, unknown>[]) {
  await signIn(page);
  let text = await labels(page);
  if (language !== "tr") {
    await pickLanguage(page, language, text("shell.settings"));
    const words = await (await page.request.get(`/api/v1/i18n/${language}`)).json();
    text = (code) => words[code];
  }
  const surfaceId = "lab.edit";
  const sent: Record<string, unknown>[] = [];
  await page.route("**/api/v1/action", async (route) => {
    const { action } = route.request().postDataJSON();
    if (action?.name === "screen:partners.list") {
      const components = drawn ?? [
        { id: "root", component: "Form", submit: "lab.save", submitLabel: "Save",
          children: fields.map((field) => field.field) },
        ...fields.map((field) => ({ id: field.field, component: "Field", ...field })),
      ];
      const value = {
        chosen: ["b", "c"],
        "lab.list": ["a", "b", "c"].map((id) => ({ id })),
        card: { id: "card1", version: 1, plan: "the plan it has" },
      };
      return route.fulfill({ json: [
        { version: "1.0", createSurface: { surfaceId, catalogId: "tech.yerly.xlarge/v1" } },
        { version: "1.0", updateComponents: { surfaceId, components } },
        { version: "1.0", updateDataModel: { surfaceId, path: "/", value } },
      ] });
    }
    if (action?.name === "lab.save" || action?.name === "lab.fix") {
      sent.push(action.context);
      return route.fulfill({ status: 422, json: { code: "field.required", field: "sheet" } });
    }
    return route.continue();
  });
  await openEntry(page, text("partners.nav.partners"), text);
  return sent;
}

test("both kinds of records default show the rows the form sends", async ({ page }) => {
  const picker = { input: "records", from: "lab.list", show: "id", value: "id" };
  const sent = await form(page, [
    { ...picker, field: "given", label: "Given", default: ["a", "c"] },
    { ...picker, field: "read", label: "Read", default: "/chosen" },
  ]);
  await expect.soft(page.getByLabel("Given")).toHaveValues(["a", "c"]);
  await expect.soft(page.getByLabel("Read", { exact: true })).toHaveValues(["b", "c"]);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(() => sent[0]).toMatchObject({ given: ["a", "c"], read: ["b", "c"] });
});

const SHEET = { input: "file", field: "sheet", label: "Sheet", retention: "business" };

/** The server's side of an upload: what each one held, in order. */
async function uploads(page: Page): Promise<string[]> {
  const held: string[] = [];
  // Read in the page. WebKit hands a test no body for a request with a file.
  await page.exposeFunction("uploaded", (text: string) => held.push(text));
  await page.addInitScript(() => {
    const send = window.fetch;
    window.fetch = async (input, init) => {
      const file = init?.body instanceof FormData ? init.body.get("file") : init?.body;
      if (file instanceof Blob) {
        await (window as unknown as { uploaded: (text: string) => Promise<void> }).uploaded(await file.text());
      }
      return send(input, init);
    };
  });
  await page.route("**/api/v1/files", (route) =>
    route.fulfill({ headers: { "x-xl-outcome": "done" }, json: { id: `file${held.length}` } }),
  );
  return held;
}

/** What the box itself says it holds, which is what it draws. */
const inTheBox = (box: Locator) =>
  box.evaluate((input: HTMLInputElement) => Array.from(input.files ?? [], (file) => file.name));

/** What a screen reader is told the box holds. Chromium alone answers this. */
async function spoken(page: Page, box: Locator): Promise<string> {
  const session = await page.context().newCDPSession(page);
  const id = await box.getAttribute("id");
  const { result } = await session.send("Runtime.evaluate", {
    expression: `document.getElementById(${JSON.stringify(id)})`,
  });
  const { nodes } = await session.send("Accessibility.getPartialAXTree", {
    objectId: result.objectId,
    fetchRelatives: false,
  });
  return String(nodes[0]?.value?.value ?? "");
}

test("a refused form takes a corrected file from the same path", async ({ page }, info) => {
  const held = await uploads(page);
  const sent = await form(page, [SHEET]);
  // A browser compares paths. In-memory buffers would manufacture a fresh file each time.
  const path = info.outputPath("sheet.csv");
  const box = page.getByLabel("Sheet", { exact: true });
  const save = page.getByRole("button", { name: "Save", exact: true });
  writeFileSync(path, "first");
  await box.setInputFiles(path);
  await expect(page.getByText("sheet.csv")).toBeVisible();
  await save.click();
  await expect(box).toHaveAttribute("aria-invalid", "true");
  expect(sent[0]).toMatchObject({ sheet: "file1" });
  // Refused, the form still holds the file, and the box still says so.
  expect(await inTheBox(box)).toEqual(["sheet.csv"]);
  writeFileSync(path, "corrected");
  await box.setInputFiles(path);
  await expect.poll(() => held).toEqual(["first", "corrected"]);
  await save.click();
  await expect.poll(() => sent[1]).toMatchObject({ sheet: "file2" });
});

for (const language of ["tr", "en", "de"]) {
  test(`the file box says which file it holds, in ${language}`, async ({ page, browserName }, info) => {
    await uploads(page);
    await form(page, [SHEET], language);
    const box = page.getByLabel("Sheet", { exact: true });
    const status = page.getByRole("status").filter({ hasText: "sheet.csv" });
    expect(await inTheBox(box)).toEqual([]);
    const path = info.outputPath("sheet.csv");
    writeFileSync(path, "first");
    await box.setInputFiles(path);
    await expect(status).toHaveText("sheet.csv");
    await expect(box).toHaveAccessibleDescription("sheet.csv");
    expect(await inTheBox(box)).toEqual(["sheet.csv"]);
    if (browserName === "chromium") expect(await spoken(page, box)).toBe("sheet.csv");
  });
}

test("a file that did not go up is not in the box", async ({ page }, info) => {
  await form(page, [SHEET]);
  await page.route("**/api/v1/files", (route) =>
    route.fulfill({ status: 422, json: { code: "field.required" } }),
  );
  const path = info.outputPath("sheet.csv");
  writeFileSync(path, "first");
  const box = page.getByLabel("Sheet", { exact: true });
  await box.setInputFiles(path);
  await expect(box).toHaveAttribute("aria-invalid", "true");
  expect(await inTheBox(box)).toEqual([]);
  await expect(page.getByText("sheet.csv")).toHaveCount(0);
});

const PLAN = { ...SHEET, field: "plan", label: "Plan" };

/** Uploads that end only when the test says so, by the file's name. */
async function slowUploads(page: Page) {
  const ends = new Map<string, (answer: "arrives" | "refused" | "lost") => void>();
  await page.route("**/api/v1/files", async (route) => {
    const name = decodeURIComponent(route.request().headers()["x-file-name"] ?? "");
    const answer = await new Promise<"arrives" | "refused" | "lost">((end) => ends.set(name, end));
    if (answer === "lost") return route.abort();
    if (answer === "refused") return route.fulfill({ status: 400, json: { code: "files.empty" } });
    return route.fulfill({ headers: { "x-xl-outcome": "done" }, json: { id: `id of ${name}` } });
  });
  return async (name: string, answer: "arrives" | "refused" | "lost") => {
    await expect.poll(() => ends.has(name)).toBe(true);
    ends.get(name)!(answer);
    ends.delete(name);
  };
}

/** A file of that name on this machine, as a person would choose it. */
const chosen = (name: string) => {
  const path = test.info().outputPath(name);
  writeFileSync(path, name);
  return path;
};

for (const [first, second] of [["slow.csv", "fast.csv"], ["fast.csv", "slow.csv"]] as const) {
  test(`a form waits for each of its files, ${first} in the first box`, async ({ page }) => {
    const end = await slowUploads(page);
    const sent = await form(page, [SHEET, PLAN]);
    const waits = (await labels(page))("file.wait_for_it");
    const save = page.getByRole("button", { name: "Save", exact: true });
    await page.getByLabel("Sheet", { exact: true }).setInputFiles(chosen(first));
    await page.getByLabel("Plan", { exact: true }).setInputFiles(chosen(second));
    await end("fast.csv", "arrives");
    await expect(page.getByRole("status").filter({ hasText: "fast.csv" })).toBeVisible();
    await expect(save).toBeDisabled();
    await expect(save).toHaveAccessibleDescription(waits);
    await expect(page.getByText(waits)).toBeVisible();
    // However the form is told to go: a press the button did not take is not the only way.
    await page.locator("form", { has: save }).evaluate((it: HTMLFormElement) => it.requestSubmit());
    await end("slow.csv", "arrives");
    await expect(save).toBeEnabled();
    await expect(page.getByText(waits)).toBeHidden();
    expect(sent).toEqual([]);
    await save.click();
    await expect.poll(() => sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ sheet: `id of ${first}`, plan: `id of ${second}` });
  });
}

for (const how of ["refused", "lost"] as const) {
  test(`one of two files ${how}: its box says so, and the other is still waited for`, async ({ page }) => {
    const end = await slowUploads(page);
    const sent = await form(page, [{ ...SHEET, checks: ["required"] }, PLAN]);
    const say = await labels(page);
    const save = page.getByRole("button", { name: "Save", exact: true });
    const sheet = page.getByLabel("Sheet", { exact: true });
    const plan = page.getByLabel("Plan", { exact: true });
    await sheet.setInputFiles(chosen("one.csv"));
    await plan.setInputFiles(chosen("two.csv"));
    await end("one.csv", how);
    await expect(sheet).toHaveAttribute("aria-invalid", "true");
    await expect(sheet).toHaveAccessibleDescription(say(how === "lost" ? "shell.failed" : "files.empty"));
    await expect(save).toBeDisabled();
    await end("two.csv", "arrives");
    await expect(save).toBeEnabled();
    // The other's arrival is not this one's: the refusal stays where it was.
    await expect(sheet).toHaveAttribute("aria-invalid", "true");
    await expect(plan).not.toHaveAttribute("aria-invalid", "true");
    await save.click();
    await expect(sheet).toHaveAccessibleDescription(say("field.required"));
    expect(sent).toEqual([]);
    await sheet.setInputFiles(chosen("again.csv"));
    await end("again.csv", "arrives");
    await expect(save).toBeEnabled();
    await save.click();
    await expect.poll(() => sent[0]).toMatchObject({ sheet: "id of again.csv", plan: "id of two.csv" });
  });
}

test("a file accepted after a refused one takes the refusal away", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [SHEET]);
  const say = await labels(page);
  const box = page.getByLabel("Sheet", { exact: true });
  const refusal = page.getByRole("alert").filter({ hasText: say("files.empty") });
  await box.setInputFiles(chosen("sheet.csv"));
  await end("sheet.csv", "refused");
  await expect(refusal).toBeVisible();
  await expect(box).toHaveAttribute("aria-invalid", "true");
  await expect(box).toHaveAccessibleDescription(say("files.empty"));
  await box.setInputFiles(chosen("sheet.csv"));
  await end("sheet.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "sheet.csv" })).toBeVisible();
  await expect(refusal).toHaveCount(0);
  await expect(box).not.toHaveAttribute("aria-invalid", "true");
  await expect(box).toHaveAccessibleDescription("sheet.csv");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(() => sent[0]).toMatchObject({ sheet: "id of sheet.csv" });
});

test("both files refused: both boxes say so", async ({ page }) => {
  const end = await slowUploads(page);
  await form(page, [SHEET, PLAN]);
  await page.getByLabel("Sheet", { exact: true }).setInputFiles(chosen("one.csv"));
  await page.getByLabel("Plan", { exact: true }).setInputFiles(chosen("two.csv"));
  await end("one.csv", "refused");
  await end("two.csv", "refused");
  await expect(page.getByLabel("Plan", { exact: true })).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByLabel("Sheet", { exact: true })).toHaveAttribute("aria-invalid", "true");
});

test("a wizard waits for a file on a step already left", async ({ page }) => {
  const end = await slowUploads(page);
  const steps = wizard([[{ ...SHEET, checks: ["required"] }], [PLAN]]);
  const sent = await form(page, [], "tr", steps);
  const say = await labels(page);
  const next = page.getByRole("button", { name: say("action.next"), exact: true });
  const back = page.getByRole("button", { name: say("action.back"), exact: true });
  const save = page.getByRole("button", { name: "Save", exact: true });
  const sheet = page.getByLabel("Sheet", { exact: true });
  await sheet.setInputFiles(chosen("slow.csv"));
  await next.click();
  await page.getByLabel("Plan", { exact: true }).setInputFiles(chosen("fast.csv"));
  await end("fast.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "fast.csv" })).toBeVisible();
  await expect(save).toBeDisabled();
  await expect(page.getByText(say("file.wait_for_it"))).toBeVisible();
  // The step gone back to shows the file it is waiting for, and then holds it.
  await back.click();
  await expect(sheet).toBeDisabled();
  await expect(page.getByText(say("file.on_its_way"))).toBeVisible();
  await end("slow.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "slow.csv" })).toBeVisible();
  expect(await inTheBox(sheet)).toEqual(["slow.csv"]);
  await next.click();
  await save.click();
  await expect.poll(() => sent[0]).toMatchObject({ sheet: "id of slow.csv", plan: "id of fast.csv" });
});

test("a wizard goes back to the step whose file was refused", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", wizard([[SHEET], [PLAN]]));
  const say = await labels(page);
  await page.getByLabel("Sheet", { exact: true }).setInputFiles(chosen("slow.csv"));
  await page.getByRole("button", { name: say("action.next"), exact: true }).click();
  await expect(page.getByLabel("Plan", { exact: true })).toBeVisible();
  await end("slow.csv", "refused");
  const sheet = page.getByLabel("Sheet", { exact: true });
  await expect(sheet).toHaveAccessibleDescription(say("files.empty"));
  expect(await inTheBox(sheet)).toEqual([]);
  expect(sent).toEqual([]);
});

const NOTE = { field: "sheet", label: "Note" };

/** A screen with a form on it, a form in a dialog, and a record whose values
 *  are corrected in place. A box belongs to the first two by its `field`. */
const desk = (form: Box, dialog: Box, rows: Box[] = []) => [
  { id: "root", component: "Card", title: "Desk", children: ["form", "ask", "card"] },
  { id: "form", component: "Form", submit: "lab.save", submitLabel: "Save", children: ["formBox"] },
  { id: "formBox", component: "Field", ...form },
  { id: "ask", component: "Form", dialog: true, title: "Attach", submit: "lab.save", submitLabel: "Send",
    children: ["dialogBox"] },
  { id: "dialogBox", component: "Field", ...dialog },
  { id: "card", component: "Detail", record: "/card", update: "lab.fix",
    rows: rows.map(({ field, label, ...edit }) => ({ field, label, edit })) },
];

/** Neither the box's own words nor the browser's control names a file. */
async function holdsNothing(page: Page, box: Locator) {
  expect(await inTheBox(box)).toEqual([]);
  await expect(box).toHaveAccessibleDescription("");
  await expect(page.getByRole("status").filter({ hasText: ".csv" })).toHaveCount(0);
  if (page.context().browser()?.browserType().name() === "chromium") {
    expect(await spoken(page, box)).not.toContain(".csv");
  }
}

async function openDialog(page: Page) {
  await page.getByRole("button", { name: "Attach", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Attach" });
  return { dialog, box: dialog.locator("input[type=file]"), send: dialog.getByRole("button", { name: "Send" }) };
}

test("a box does not show a file its form no longer sends", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk(NOTE, SHEET));
  const first = await openDialog(page);
  await first.box.setInputFiles(chosen("original.csv"));
  await end("original.csv", "arrives");
  await expect(first.dialog.getByRole("status").filter({ hasText: "original.csv" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByLabel("Note", { exact: true }).fill("");
  await page.getByLabel("Note", { exact: true }).fill("words");
  await page.getByLabel("Note", { exact: true }).fill("");
  const again = await openDialog(page);
  await holdsNothing(page, again.box);
  await again.send.click();
  await expect.poll(() => sent[0]).toMatchObject({ sheet: "" });
});

test("a box on the page empties when its draft is written by another", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [SHEET, NOTE], "tr", [
    { id: "root", component: "Form", submit: "lab.save", submitLabel: "Save", children: ["one", "two"] },
    { id: "one", component: "Field", ...SHEET },
    { id: "two", component: "Field", ...NOTE },
  ]);
  const box = page.getByLabel("Sheet", { exact: true });
  await box.setInputFiles(chosen("sheet.csv"));
  await end("sheet.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "sheet.csv" })).toBeVisible();
  await page.getByLabel("Note", { exact: true }).fill("words");
  await holdsNothing(page, box);
  // The same while a file is on its way: it is no longer waited for, and it
  // does not write over the words when it comes.
  await box.setInputFiles(chosen("late.csv"));
  await expect(box).toBeDisabled();
  await page.getByLabel("Note", { exact: true }).fill("later words");
  await expect(box).toBeEnabled();
  await holdsNothing(page, box);
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeEnabled();
  const arrived = page.waitForResponse("**/api/v1/files");
  await end("late.csv", "arrives");
  await arrived;
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(() => sent[0]).toMatchObject({ sheet: "later words" });
});

test("a form and a dialog over one draft show the same file and send it", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk(SHEET, SHEET));
  await page.getByLabel("Sheet", { exact: true }).setInputFiles(chosen("sheet.csv"));
  await end("sheet.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "sheet.csv" })).toBeVisible();
  const { dialog, box, send } = await openDialog(page);
  expect(await inTheBox(box)).toEqual(["sheet.csv"]);
  await expect(dialog.getByRole("status").filter({ hasText: "sheet.csv" })).toBeVisible();
  // Changed in the dialog, it is changed in the form.
  await box.setInputFiles(chosen("other.csv"));
  await end("other.csv", "arrives");
  await expect(dialog.getByRole("status").filter({ hasText: "other.csv" })).toBeVisible();
  await send.click();
  await expect.poll(() => sent[0]).toMatchObject({ sheet: "id of other.csv" });
  await page.keyboard.press("Escape");
  expect(await inTheBox(page.getByLabel("Sheet", { exact: true }))).toEqual(["other.csv"]);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(() => sent[1]).toMatchObject({ sheet: "id of other.csv" });
});

test("a dialog closed while its file is on its way has it when it is opened again", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk({ field: "name", label: "Name" }, { ...SHEET, checks: ["required"] }));
  const first = await openDialog(page);
  await first.box.setInputFiles(chosen("slow.csv"));
  await expect(first.send).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(first.dialog).toHaveCount(0);
  const again = await openDialog(page);
  await expect(again.box).toBeDisabled();
  await expect(again.send).toBeDisabled();
  await page.keyboard.press("Escape");
  const arrived = page.waitForResponse("**/api/v1/files");
  await end("slow.csv", "arrives");
  await arrived;
  const last = await openDialog(page);
  await expect(last.dialog.getByRole("status").filter({ hasText: "slow.csv" })).toBeVisible();
  expect(await inTheBox(last.box)).toEqual(["slow.csv"]);
  await last.send.click();
  await expect.poll(() => sent[0]).toMatchObject({ sheet: "id of slow.csv" });
});

const ROW = { ...SHEET, checks: ["required"] };
const row = (page: Page, at = 0) => page.locator("dl dd").nth(at);

/** Open the row's box and choose a file in it. */
async function correctRow(page: Page, name: string, at = 0) {
  await row(page, at).getByRole("button").click();
  const box = row(page, at).locator("input[type=file]");
  await expect(box).toBeFocused();
  await box.setInputFiles(chosen(name));
  await expect(box).toBeDisabled();
  return box;
}

for (const key of ["Enter", "Tab"]) {
  test(`a corrected row sends the file its box shows, on ${key}`, async ({ page }) => {
    const end = await slowUploads(page);
    const sent = await form(page, [], "tr", desk(SHEET, SHEET, [ROW]));
    const box = await correctRow(page, "proof.csv");
    // The row's file is the row's: no form beside it waits for it or shows it.
    await expect(page.getByRole("button", { name: "Save", exact: true })).toBeEnabled();
    await end("proof.csv", "arrives");
    await expect(row(page).getByRole("status").filter({ hasText: "proof.csv" })).toBeVisible();
    expect(await inTheBox(box)).toEqual(["proof.csv"]);
    await expect(box).not.toHaveAttribute("aria-invalid", "true");
    expect(await inTheBox(page.locator("form input[type=file]"))).toEqual([]);
    expect(sent).toEqual([]);
    await expect(box).toBeFocused();
    await page.keyboard.press(key);
    await expect.poll(() => sent).toHaveLength(1);
    expect(sent[0]).toEqual({ id: "card1", version: 1, sheet: "id of proof.csv" });
    // Refused, it still holds the file it shows.
    await expect(box).toHaveAttribute("aria-invalid", "true");
    expect(await inTheBox(box)).toEqual(["proof.csv"]);
    const { box: other } = await openDialog(page);
    expect(await inTheBox(other)).toEqual([]);
    expect(sent).toHaveLength(1);
  });
}

test("a form's file is not in a corrected row of the same name", async ({ page }) => {
  const end = await slowUploads(page);
  await form(page, [], "tr", desk(SHEET, SHEET, [SHEET]));
  await page.getByLabel("Sheet", { exact: true }).setInputFiles(chosen("sheet.csv"));
  await end("sheet.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "sheet.csv" })).toBeVisible();
  await row(page).getByRole("button").click();
  expect(await inTheBox(row(page).locator("input[type=file]"))).toEqual([]);
  await expect(row(page).getByRole("status").filter({ hasText: "sheet.csv" })).toHaveCount(0);
});

test("a row left while its file is on its way is saved when it arrives", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk({ field: "name", label: "Name" }, SHEET, [ROW]));
  const box = await correctRow(page, "proof.csv");
  await page.getByLabel("Name", { exact: true }).click();
  await expect(box).not.toHaveAttribute("aria-invalid", "true");
  expect(sent).toEqual([]);
  await end("proof.csv", "arrives");
  await expect.poll(() => sent).toEqual([{ id: "card1", version: 1, sheet: "id of proof.csv" }]);
  await expect(page.getByLabel("Name", { exact: true })).toBeFocused();
});

test("a row put back while its file is on its way forgets the file", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk({ field: "name", label: "Name" }, SHEET, [SHEET]));
  await correctRow(page, "proof.csv");
  await page.keyboard.press("Escape");
  await expect(row(page).locator("input[type=file]")).toHaveCount(0);
  await row(page).getByRole("button").click();
  const box = row(page).locator("input[type=file]");
  await expect(box).toBeEnabled();
  const arrived = page.waitForResponse("**/api/v1/files");
  await end("proof.csv", "arrives");
  await arrived;
  await holdsNothing(page, box);
  await expect(box).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(box).toHaveCount(0);
  expect(sent).toEqual([]);
});

test("a file that did not reach a row leaves the record's own value", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk({ field: "name", label: "Name" }, SHEET, [PLAN]));
  const say = await labels(page);
  const box = await correctRow(page, "plan.csv");
  await end("plan.csv", "refused");
  await expect(box).toHaveAccessibleDescription(say("files.empty"));
  await expect(box).toBeFocused();
  expect(await inTheBox(box)).toEqual([]);
  await page.keyboard.press("Tab");
  await expect(box).toHaveCount(0);
  expect(sent).toEqual([]);
});

test("a row stays open while the window of files is in front of it", async ({ page }) => {
  const end = await slowUploads(page);
  const sent = await form(page, [], "tr", desk({ field: "name", label: "Name" }, SHEET, [SHEET]));
  await row(page).getByRole("button").click();
  const box = row(page).locator("input[type=file]");
  await expect(box).toBeFocused();
  // What a browser says when its own window of files opens: the page has lost
  // the focus, and the box still has it in the page.
  await box.evaluate((input) => input.dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
  await box.setInputFiles(chosen("proof.csv"));
  await end("proof.csv", "arrives");
  await expect(row(page).getByRole("status").filter({ hasText: "proof.csv" })).toBeVisible();
  expect(sent).toEqual([]);
});
