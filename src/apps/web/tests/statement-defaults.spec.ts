import { expect, test } from "@playwright/test";
import { signIn, labels, openEntry } from "./session";
import { createServer } from "vite";
import type { Component } from "../src/protocol";

test("an untouched start follows an earlier end, an explicit start stays put", async () => {
  const vite = await createServer({ configFile: false, server: { middlewareMode: true, hmr: false } });
  const { defaultOf, withDefaults } = await vite.ssrLoadModule("/src/checks.ts").finally(() => vite.close());
  const properties = { field: "from", default: { yearStartOf: "to", path: "/income/from" } };
  const fields = [{ id: "from", componentType: "Field", properties } as Component];
  const model = { income: { from: "2027-01-01" } };
  const draft = { to: "2026-12-31" };
  expect(defaultOf(properties, model, draft)).toBe("2026-01-01");
  expect(withDefaults(fields, draft, model).from).toBe("2026-01-01");
  expect(withDefaults(fields, { ...draft, from: "2027-01-01" }, model).from).toBe("2027-01-01");
  expect(defaultOf(properties, { income: { from: "2026-07-01" } }, { to: "2026-03-31" })).toBe("2025-07-01");
});

test("a saved filter sends only an edit and binds it to the sheet company", async () => {
  const vite = await createServer({ configFile: false, server: { middlewareMode: true, hmr: false } });
  const { withDefaults } = await vite.ssrLoadModule("/src/checks.ts").finally(() => vite.close());
  const properties = { field: "firstMonth", default: { saved: "/sheet/firstMonth", company: "/sheet/company" } };
  const fields = [{ id: "first_month", componentType: "Field", properties } as Component];
  const model = { sheet: { firstMonth: "07", company: "south" } };
  expect(withDefaults(fields, {}, model)).toEqual({ company: "south" });
  expect(withDefaults(fields, { firstMonth: "07" }, model)).toEqual({ company: "south" });
  expect(withDefaults(fields, { firstMonth: "01" }, model)).toEqual({ company: "south", firstMonth: "01" });
});

test("the income screen keeps the suggested start beside the rows", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("accounting.nav.income_statement"));
  const first = page.getByLabel(text("accounting.field.first_day"), { exact: true });
  const last = page.getByLabel(text("accounting.field.last_day"), { exact: true });
  await expect(first).toHaveValue(/^\d{4}-01-01$/);
  await last.fill("2025-12-31");
  await expect(first).toHaveValue("2025-01-01");
  await first.fill("2025-03-01");
  await last.fill("2024-12-31");
  await expect(first).toHaveValue("2025-03-01");
});

test("Show replaces the named answer fields alone, and more appends only rows", async () => {
  const { listAnswer } = await import("../src/list-answer");
  const first = { rows: [1], differences: ["old"], company: "south" };
  const next = { rows: [2], company: "south", secret: 3, nextCursor: "later" };
  expect(listAnswer(first, next)).toEqual({ rows: [2], differences: null, company: "south" });
  expect(listAnswer(first, next, true)).toEqual({ ...first, rows: [1, 2] });
  expect(listAnswer([1], next, true)).toEqual([1, 2]);
  expect(listAnswer([1], next)).toEqual([2]);
});
