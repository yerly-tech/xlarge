import { expect, test, type Locator, type Page } from "@playwright/test";
import { writeFileSync } from "node:fs";
import { labels, openEntry, pickLanguage, signIn } from "./session";

async function form(page: Page, fields: { field: string; [name: string]: unknown }[], language = "tr") {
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
      const components = [
        { id: "root", component: "Form", submit: "lab.save", submitLabel: "Save",
          children: fields.map((field) => field.field) },
        ...fields.map((field) => ({ id: field.field, component: "Field", ...field })),
      ];
      const value = { chosen: ["b", "c"], "lab.list": ["a", "b", "c"].map((id) => ({ id })) };
      return route.fulfill({ json: [
        { version: "1.0", createSurface: { surfaceId, catalogId: "tech.yerly.xlarge/v1" } },
        { version: "1.0", updateComponents: { surfaceId, components } },
        { version: "1.0", updateDataModel: { surfaceId, path: "/", value } },
      ] });
    }
    if (action?.name === "lab.save") {
      sent.push(action.context);
      return route.fulfill({ status: 422, json: { code: "field.required", field: "sheet" } });
    }
    return route.continue();
  });
  await openEntry(page, text("partners.nav.partners"));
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
