import { expect, test, type Page } from "@playwright/test";
import type { Report } from "../src/report";

// A report chip is a condition the person changes: removing one runs the same
// report without it. A measure is the one chip whose position in the bar is
// not its position in the measures list, because filters and a period come
// first.

function report(): Report {
  return {
    surface: "report",
    source: "partners",
    title: "report.title.partners",
    view: "table",
    columns: [{ field: "name", label: "partners.field.name" }],
    rows: [{ name: "Acme" }],
    count: 1,
    chips: [
      { kind: "filter", field: "kind", label: "partners.field.kind", op: "eq", value: "customer" },
      { kind: "period", label: "report.period", from: "2026-01-01", to: "2026-01-31" },
      { kind: "measure", field: null, label: "report.measure.count", fn: "count" },
      { kind: "measure", field: "total", label: "partners.field.total", fn: "sum" },
    ],
    input: {
      source: "partners",
      filters: [{ field: "kind", op: "eq", value: "customer" }],
      period: "this_month",
      group_by: [],
      measures: [{ fn: "count" }, { fn: "sum", field: "total" }],
      sort: null,
      limit: 50,
      columns: ["name"],
      view: "table",
    },
  };
}

/** Mount the card, and keep what the next report.run is asked for. */
async function mount(page: Page): Promise<() => Record<string, unknown> | null> {
  const shown = report();
  let sent: Record<string, unknown> | null = null;
  await page.route("**/api/v1/action", async (route) => {
    const body = route.request().postDataJSON() as
      | { action?: string; context?: Record<string, unknown> }
      | null;
    if (body?.action !== "report.run") {
      await route.continue();
      return;
    }
    sent = body.context ?? {};
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ ...shown, rows: [{ name: "Updated" }] }),
    });
  });
  await page.goto("/");
  await page.evaluate(async ({ drawn, modulePath }) => {
    const { mountReport } = await import(/* @vite-ignore */ modulePath);
    const root = document.createElement("div");
    root.id = "report-card-test";
    document.body.append(root);
    mountReport(root, drawn as never);
  }, { drawn: shown, modulePath: "/tests/report-card.tsx" });
  return () => sent;
}

test("removing the first measure keeps the second, after a filter and a period", async ({ page }) => {
  const sent = await mount(page);
  const card = page.locator("#report-card-test");
  const removes = card.getByRole("button", { name: "report.chip.remove" });
  await expect(removes).toHaveCount(4);
  await removes.nth(2).click();
  await expect.poll(() => sent()?.measures).toEqual([{ fn: "sum", field: "total" }]);
  await expect(card).toContainText("Updated");
  // A refreshed report keeps the button under the keyboard when its chip survives.
  await expect(removes.nth(2)).toBeFocused();
});

test("removing the second measure keeps the first, after a filter and a period", async ({ page }) => {
  const sent = await mount(page);
  const card = page.locator("#report-card-test");
  const removes = card.getByRole("button", { name: "report.chip.remove" });
  await expect(removes).toHaveCount(4);
  await removes.nth(3).click();
  await expect.poll(() => sent()?.measures).toEqual([{ fn: "count" }]);
});
