import { expect, test, type Page } from "@playwright/test";
import { writeFileSync } from "node:fs";
import { labels, openEntry, signIn } from "./session";

async function form(page: Page, fields: { field: string; [name: string]: unknown }[]) {
  await signIn(page);
  const text = await labels(page);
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

test("a refused form takes a corrected file from the same path", async ({ page }, info) => {
  const uploads: string[] = [];
  await page.route("**/api/v1/files", async (route) => {
    uploads.push(route.request().postDataBuffer()!.toString());
    await route.fulfill({ headers: { "x-xl-outcome": "done" }, json: { id: "file" + uploads.length } });
  });
  const sent = await form(page, [{ input: "file", field: "sheet", label: "Sheet", retention: "business" }]);
  // Chromium compares paths. In-memory buffers would manufacture a fresh file each time.
  const path = info.outputPath("sheet.csv");
  const box = page.getByLabel("Sheet", { exact: true });
  const save = page.getByRole("button", { name: "Save", exact: true });
  writeFileSync(path, "first");
  await box.setInputFiles(path);
  await expect(page.getByText("sheet.csv", { exact: true })).toBeVisible();
  await save.click();
  await expect(box).toHaveAttribute("aria-invalid", "true");
  expect(sent[0]).toMatchObject({ sheet: "file1" });
  writeFileSync(path, "corrected");
  await box.setInputFiles(path);
  await expect.poll(() => uploads).toEqual(["first", "corrected"]);
  await save.click();
  await expect.poll(() => sent[1]).toMatchObject({ sheet: "file2" });
});
