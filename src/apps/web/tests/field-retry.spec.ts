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

async function form(
  page: Page,
  fields: Box[],
  language = "tr",
  drawn?: Record<string, unknown>[],
  card: Record<string, unknown> = {},
) {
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
        card: { id: "card1", version: 1, plan: "the plan it has", amount: "12.345", ...card },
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

test("a wizard keeps supplied figures and checks a pasted amount on its step", async ({ page }) => {
  const sent = await form(page, [], "tr", wizard([
    [
      { field: "price", label: "Price", input: "money", default: "/card/amount", checks: ["required"] },
      { field: "units", label: "Units", input: "decimal", default: "1.500" },
    ],
    [
      { field: "count", label: "Count", input: "number" },
      { field: "cash", label: "Cash", input: "money" },
    ],
  ]));
  const text = await labels(page);
  await expect(page.getByLabel("Price", { exact: true })).toHaveValue("12.345");
  await page.getByRole("button", { name: text("action.next"), exact: true }).click();
  const cash = page.getByLabel("Cash", { exact: true });
  await cash.fill("12,345");
  const count = page.getByLabel("Count", { exact: true });
  await count.evaluate((input: HTMLInputElement) => {
    input.value = "1.500";
    input.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromPaste", data: input.value }));
  });
  const save = page.getByRole("button", { name: "Save", exact: true });
  await save.click();
  await expect(count).toHaveAccessibleDescription(/1500/);
  await expect(count).not.toHaveAccessibleDescription(/1,50/);
  await expect(cash).toHaveAccessibleDescription(/12,3450.*12345/);
  expect(sent).toEqual([]);
  await count.fill("1..2");
  await save.click();
  await expect(count).toHaveAccessibleDescription(/1234(?![.,]\d)/);
  await count.fill("1500");
  await cash.fill("12,3450");
  await save.click();
  await expect.poll(() => sent).toEqual([{ price: "12.345", units: "1.500", count: "1500", cash: "12.345" }]);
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

/** The record behind the rows: it takes what it is sent, at the version it has,
 *  and the screen is read again with it. `drawn` is what the screen is by then. */
async function keeps(page: Page, drawn: () => unknown[]) {
  const card: Record<string, unknown> = { id: "card1", version: 1 };
  const saved: Record<string, unknown>[] = [];
  const surfaceId = "lab.edit";
  await page.route("**/api/v1/action", async (route) => {
    const { action } = route.request().postDataJSON();
    if (action?.name === "lab.fix") {
      if (action.context.version !== card.version) {
        return route.fulfill({ status: 409, json: { code: "crm.stale", field: "version" } });
      }
      saved.push(action.context);
      Object.assign(card, action.context, { version: Number(card.version) + 1 });
      return route.fulfill({
        headers: { "x-xl-outcome": "done" },
        json: { id: card.id, version: card.version },
      });
    }
    if (action?.name === "screen:lab.edit") {
      return route.fulfill({ json: [
        { version: "1.0", createSurface: { surfaceId, catalogId: "tech.yerly.xlarge/v1" } },
        { version: "1.0", updateComponents: { surfaceId, components: drawn() } },
        { version: "1.0", updateDataModel: { surfaceId, path: "/", value: { card } } },
      ] });
    }
    return route.fallback();
  });
  return { card, saved };
}

/** Everything the page complains of. */
function complaints(page: Page): string[] {
  const said: string[] = [];
  // The browser's own line about a refused request is no fault of the page's.
  page.on("console", (line) => {
    if (line.type() === "error" && !line.text().startsWith("Failed to load resource")) said.push(line.text());
  });
  page.on("pageerror", (error) => said.push(String(error)));
  return said;
}

const NAME = { field: "name", label: "Name" };
const TEXT = { input: "text", field: "memo", label: "Memo" };
const elsewhere = (page: Page) => page.getByLabel("Name", { exact: true });

test("an open picker keeps the missing manager's name through a change and redraw", async ({ page }) => {
  const end = await slowUploads(page);
  const screen = desk(NAME, SHEET, [SHEET, PLAN]);
  const rows = screen.find(part => part.id === "card")!.rows!;
  rows.push({
    field: "manager_name", label: "Manager",
    edit: { field: "manager", input: "record", from: "lab.list", value: "id", show: "name" },
  });
  await form(page, [], "tr", screen, { manager: "emp:old", manager_name: "Old Manager" });
  const { card, saved } = await keeps(page, () => screen);
  await correctRow(page, "a.csv");
  await correctRow(page, "b.csv", 1);
  await row(page, 2).getByRole("button").click();
  const picker = row(page, 2).getByRole("combobox");
  await expect(picker).toHaveValue("emp:old");
  await expect(picker.locator("option:checked")).toHaveText("Old Manager");
  // The first save reads the colleague's change. The next redraws the picker.
  Object.assign(card, { manager: "emp:new", manager_name: "New Manager" });
  await end("a.csv", "arrives");
  await expect(row(page).getByRole("button")).toHaveText("id of a.csv");
  rows.push({ field: "memo", label: "Memo", edit: { input: "text" } });
  await end("b.csv", "arrives");
  await expect(row(page, 3)).toBeVisible();
  await expect(picker.locator('option[value="emp:old"]')).toHaveText("Old Manager");
  await expect(picker).toHaveValue("emp:old");
  await expect(picker.locator("option:checked")).toHaveText("Old Manager");
  await picker.press("Escape");
  await expect(row(page, 2).getByRole("button")).toHaveText("New Manager");
  expect(saved).toHaveLength(2);
});

for (const reread of ["the same", "drawn with other rows", "drawn with another button"]) {
  test(`two rows left with a file on its way are both saved, the screen ${reread}`, async ({ page }) => {
    const said = complaints(page);
    const end = await slowUploads(page);
    const rows: Box[] = [SHEET, PLAN, TEXT];
    await form(page, [], "tr", desk(NAME, SHEET, rows));
    const after = desk(NAME, SHEET, reread === "drawn with other rows" ? [...rows, { ...TEXT, field: "more", label: "More" }] : rows);
    if (reread === "drawn with another button") Object.assign(after[1]!, { submitLabel: "Save it" });
    const { card, saved } = await keeps(page, () => after);
    await correctRow(page, "a.csv");
    await correctRow(page, "b.csv", 1);
    // A third row somebody is writing in when the first is saved.
    await row(page, 2).getByRole("button").click();
    const memo = row(page, 2).getByRole("textbox");
    await memo.fill("half a");
    await end("a.csv", "arrives");
    await expect.poll(() => saved).toHaveLength(1);
    if (reread === "drawn with other rows") await expect(row(page, 3)).toBeVisible();
    if (reread === "drawn with another button") await expect(page.getByRole("button", { name: "Save it" })).toBeVisible();
    await expect(row(page).getByRole("button")).toHaveText("id of a.csv");
    await expect(memo).toBeFocused();
    await page.keyboard.type(" sentence");
    await expect(memo).toHaveValue("half a sentence");
    await expect(row(page, 1).locator("input[type=file]")).toBeDisabled();
    await end("b.csv", "arrives");
    await expect.poll(() => card.plan).toBe("id of b.csv");
    await expect(row(page, 1).getByRole("button")).toHaveText("id of b.csv");
    await expect(memo).toBeFocused();
    await memo.press("Enter");
    await expect.poll(() => card.memo).toBe("half a sentence");
    await expect(page.getByRole("alert")).toHaveCount(0);
    expect(said).toEqual([]);
  });
}

test("two files that arrive in one moment are both saved", async ({ page }) => {
  const end = await slowUploads(page);
  const screen = desk(NAME, SHEET, [SHEET, PLAN]);
  await form(page, [], "tr", screen);
  const { card } = await keeps(page, () => screen);
  await correctRow(page, "a.csv");
  await correctRow(page, "b.csv", 1);
  await elsewhere(page).click();
  await Promise.all([end("a.csv", "arrives"), end("b.csv", "arrives")]);
  await expect.poll(() => [card.sheet, card.plan]).toEqual(["id of a.csv", "id of b.csv"]);
  await expect(page.locator("dl input[type=file]")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
});

for (const reread of ["the same", "with another button"]) {
  test(`a dialog keeps its file while a row beside it is saved, the screen ${reread}`, async ({ page }) => {
    const end = await slowUploads(page);
    const screen = desk(NAME, PLAN, [SHEET]);
    await form(page, [], "tr", screen);
    const after = desk(NAME, PLAN, [SHEET]);
    if (reread === "with another button") Object.assign(after[1]!, { submitLabel: "Save it" });
    const { card } = await keeps(page, () => after);
    await correctRow(page, "a.csv");
    const { dialog, box, send } = await openDialog(page);
    await box.setInputFiles(chosen("dialog.csv"));
    await end("dialog.csv", "arrives");
    await expect(dialog.getByRole("status").filter({ hasText: "dialog.csv" })).toBeVisible();
    await end("a.csv", "arrives");
    await expect.poll(() => card.sheet).toBe("id of a.csv");
    await expect(row(page).getByRole("button", { includeHidden: true })).toHaveText("id of a.csv");
    await expect(dialog.getByRole("status").filter({ hasText: "dialog.csv" })).toBeVisible();
    expect(await inTheBox(box)).toEqual(["dialog.csv"]);
    const sent = page.waitForRequest((request) =>
      request.method() === "POST" && request.postData()?.includes('"lab.save"') === true);
    await send.click();
    expect((await sent).postDataJSON().action.context).toMatchObject({ plan: "id of dialog.csv" });
  });
}

/** Another screen of the product, as a person opens one. */
async function openAnother(page: Page) {
  const say = await labels(page);
  await openEntry(page, say("crm.nav.leads"));
  await expect(page.locator("dl input[type=file]")).toHaveCount(0);
  return say;
}

test("rows are saved when their files arrive on another screen", async ({ page }) => {
  const said = complaints(page);
  const end = await slowUploads(page);
  const screen = desk(NAME, SHEET, [SHEET, PLAN]);
  await form(page, [], "tr", screen);
  const { card } = await keeps(page, () => screen);
  await correctRow(page, "a.csv");
  await correctRow(page, "b.csv", 1);
  await openAnother(page);
  await end("a.csv", "arrives");
  await expect.poll(() => card.sheet).toBe("id of a.csv");
  await end("b.csv", "arrives");
  await expect.poll(() => card.plan).toBe("id of b.csv");
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(said).toEqual([]);
});

for (const language of ["tr", "en", "de"]) {
  test(`what could not be saved is said on the screen gone to, in ${language}`, async ({ page }) => {
    const end = await slowUploads(page);
    const screen = desk(NAME, SHEET, [SHEET, PLAN]);
    await form(page, [], language, screen);
    const { card } = await keeps(page, () => screen);
    await correctRow(page, "a.csv");
    await correctRow(page, "b.csv", 1);
    const words: Record<string, string> = await (await page.request.get(`/api/v1/i18n/${language}`)).json();
    await openEntry(page, words["crm.nav.leads"]!, (code) => words[code]!);
    await expect(page.locator("dl input[type=file]")).toHaveCount(0);
    await end("a.csv", "refused");
    const notice = page.getByRole("alert");
    await expect(notice).toContainText("Sheet");
    await expect(notice).toContainText(words["files.empty"]!);
    // The second is saved nowhere either: somebody else changed the record.
    card.version = 9;
    await end("b.csv", "arrives");
    await expect(notice).toContainText("Plan");
    await expect(notice).toContainText(words["crm.stale"]!);
    await expect(notice).toContainText("Sheet");
    expect(card.plan).toBeUndefined();
  });
}

test("a row gone back to still waits for its file", async ({ page }) => {
  const end = await slowUploads(page);
  const screen = desk(NAME, SHEET, [SHEET]);
  await form(page, [], "tr", screen);
  const { card, saved } = await keeps(page, () => screen);
  await correctRow(page, "old.csv");
  await openAnother(page);
  await page.goBack();
  const box = row(page).locator("input[type=file]");
  await expect(box).toBeDisabled();
  // Put back, the first file is forgotten, and does not write over the second.
  await box.evaluate((input) => (input.closest("[tabindex]") as HTMLElement).focus());
  await page.keyboard.press("Escape");
  await expect(box).toHaveCount(0);
  await correctRow(page, "new.csv");
  await elsewhere(page).click();
  await end("new.csv", "arrives");
  await expect.poll(() => card.sheet).toBe("id of new.csv");
  const arrived = page.waitForResponse("**/api/v1/files");
  await end("old.csv", "arrives");
  await arrived;
  await page.waitForTimeout(500);
  expect(saved).toHaveLength(1);
});

test("a row taken off the page complains of nothing", async ({ page }) => {
  const said = complaints(page);
  await form(page, [], "tr", desk(NAME, SHEET, [SHEET, PLAN, TEXT]));
  await row(page).getByRole("button").click();
  await openAnother(page);
  await page.waitForTimeout(500);
  expect(said).toEqual([]);
});

for (const place of ["a file's row", "a button"]) {
  test(`a late refusal of a form's file leaves the cursor on ${place}`, async ({ page }) => {
    const end = await slowUploads(page);
    await form(page, [], "tr", desk(SHEET, NOTE, [PLAN, TEXT]));
    const sheet = page.getByLabel("Sheet", { exact: true });
    await sheet.setInputFiles(chosen("slow.csv"));
    let at = row(page, 1).getByRole("button");
    if (place === "a button") await at.focus();
    else {
      await row(page).getByRole("button").click();
      at = row(page).locator("input[type=file]");
    }
    await expect(at).toBeFocused();
    await end("slow.csv", "refused");
    await expect(sheet).toHaveAttribute("aria-invalid", "true");
    await expect(sheet).toHaveAccessibleDescription((await labels(page))("files.empty"));
    await page.waitForTimeout(300);
    await expect(at).toBeFocused();
  });
}

test("a late refusal takes somebody who stayed to its box", async ({ page }) => {
  const end = await slowUploads(page);
  await form(page, [SHEET, PLAN]);
  const sheet = page.getByLabel("Sheet", { exact: true });
  await sheet.focus();
  await sheet.setInputFiles(chosen("slow.csv"));
  await end("slow.csv", "refused");
  await expect(sheet).toBeFocused();
});

test("a row's file refused after it was left leaves the cursor where the person went", async ({ page }) => {
  const end = await slowUploads(page);
  await form(page, [], "tr", desk(NAME, SHEET, [SHEET, PLAN]));
  const box = await correctRow(page, "slow.csv");
  const next = row(page, 1).getByRole("button");
  await next.focus();
  await end("slow.csv", "refused");
  await expect(box).toHaveAccessibleDescription((await labels(page))("files.empty"));
  await page.waitForTimeout(300);
  await expect(next).toBeFocused();
});

test("a file that arrives is nobody typing: what was pressed goes on", async ({ page }) => {
  const end = await slowUploads(page);
  const screen = [
    ...desk(SHEET, NOTE).map((part) => (part.id === "root" ? { ...part, children: ["form", "ask", "card", "go"] } : part)),
    { id: "go", component: "Button", label: "Go", action: "lab.go", after: "screen:crm.leads" },
  ];
  await form(page, [], "tr", screen);
  await keeps(page, () => screen);
  let answer!: () => void;
  const held = new Promise<void>((resolve) => (answer = resolve));
  await page.route("**/api/v1/action", async (route) => {
    if (route.request().postDataJSON().action?.name !== "lab.go") return route.fallback();
    await held;
    return route.fulfill({ headers: { "x-xl-outcome": "done" }, json: { id: "card1" } });
  });
  await page.getByLabel("Sheet", { exact: true }).setInputFiles(chosen("slow.csv"));
  const pressed = page.waitForRequest((request) => request.postData()?.includes('"lab.go"') === true);
  await page.getByRole("button", { name: "Go", exact: true }).click();
  await pressed;
  await end("slow.csv", "arrives");
  await expect(page.getByRole("status").filter({ hasText: "slow.csv" })).toBeVisible();
  answer();
  await expect(page.getByLabel("Sheet", { exact: true })).toHaveCount(0);
});
