import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn } from "./session";

// A form may take its boxes from a read: each row is `{ name, label, input,
// example, checks }`, the client draws a `Field` for each, and what is typed is
// sent under the row `name`. A formula names its typed inputs at run time,
// while a surface is static.

const SURFACE = "lab.formula";
const READ = "/formula/inputs";
const SUBMIT = "lab.formula.preview";

/** The messages a server sends for a form whose boxes come from a read. */
function boxesScreen(): unknown[] {
  return [
    {
      version: "1.0",
      createSurface: { surfaceId: SURFACE, catalogId: "tech.yerly.xlarge/v1" },
    },
    {
      version: "1.0",
      updateComponents: {
        surfaceId: SURFACE,
        components: [
          {
            id: "root",
            component: "Form",
            submit: SUBMIT,
            submitLabel: "Save",
            boxes: { "@path": READ },
          },
        ],
      },
    },
    {
      version: "1.0",
      updateDataModel: {
        surfaceId: SURFACE,
        path: "/",
        value: {
          formula: {
            inputs: [
              {
                name: "pressure",
                label: "Pressure",
                input: "decimal",
                example: "1.5",
                checks: ["required"],
              },
              { name: "note", label: "Note", input: "text" },
            ],
          },
        },
      },
    },
  ];
}

test("a form draws and sends the boxes a read lists", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  let sent: Record<string, unknown> | null = null;

  await page.route("**/api/v1/action", async (route) => {
    const body = route.request().postDataJSON() as {
      action?: { name?: string; context?: Record<string, unknown> };
    };
    const name = body.action?.name ?? "";
    if (name === "screen:partners.list") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify(boxesScreen()),
      });
      return;
    }
    if (name === SUBMIT) {
      sent = body.action?.context ?? null;
      await route.fulfill({ status: 200, contentType: "application/json", body: "[]" });
      return;
    }
    await route.continue();
  });

  await openEntry(page, text("partners.nav.partners"));

  const pressure = page.getByLabel("Pressure");
  await expect(pressure).toBeVisible();
  await expect(page.getByLabel("Note")).toBeVisible();
  await expect(pressure).toHaveAttribute("placeholder", "1.5");

  // A check on a box the read listed answers like any other: the form is not
  // sent, and the words land under the box.
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("alert")).toContainText(text("field.required"));
  expect(sent).toBeNull();

  await pressure.fill("2.75");
  await page.getByLabel("Note").fill("warm");
  await page.getByRole("button", { name: "Save" }).click();

  await expect.poll(() => sent).not.toBeNull();
  expect(sent).toMatchObject({ pressure: "2.75", note: "warm" });
});
